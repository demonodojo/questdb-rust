//! Private, versioned WAL for partitioned tables. The sequencer head is the
//! commit point. Only the checkpoint in _txn permits recycling a segment.
use super::*;
use crate::{TableMeta, TxnHeader};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::path::PathBuf;

mod codec;
#[cfg(test)]
mod tests;

pub(crate) const DIR: &str = ".qdb-rust-wal";
const HEAD: &str = "head";

fn io(e: std::io::Error) -> Error {
    Error::new(format!("WAL I/O: {e}"))
}

pub(crate) fn initialize(dir: &Path, nonce: u128, keys: &[usize]) -> Result<(), Error> {
    let mut meta = fs::read(dir.join("_meta")).map_err(io)?;
    let parsed = crate::meta::parse_meta(&meta)?;
    if parsed.partition_by == PARTITION_BY_NONE || parsed.timestamp_index < 0 {
        return Err(Error::new(
            "WAL requires a partitioned table with a designated timestamp",
        ));
    }
    if !keys.is_empty() && !keys.contains(&(parsed.timestamp_index as usize)) {
        return Err(Error::new(
            "deduplicate key list must include dedicated timestamp column",
        ));
    }
    for (i, key) in keys.iter().enumerate() {
        if *key >= parsed.column_count || keys[..i].contains(key) {
            return Err(Error::new("invalid or duplicate WAL deduplication key"));
        }
        meta[128 + key * 32 + 4] |= 8; // TableUtils.META_FLAG_BIT_DEDUP_KEY
    }
    meta[40] = 1;
    meta[64..72].copy_from_slice(b"QRWAL001");
    meta[72..88].copy_from_slice(&nonce.to_le_bytes());
    write_synced(&dir.join("_meta"), &meta)?;
    let id = codec::checksum(&meta);
    let txn = fs::read(dir.join("_txn")).map_err(io)?;
    write_synced(&dir.join("_txn"), &codec::seal(txn))?;
    let wal = dir.join(DIR);
    fs::create_dir(&wal).map_err(io)?;
    write_synced(&wal.join(HEAD), &codec::head(id, 0))?;
    sync_directory(&wal)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalPosition {
    pub generation: u64,
    pub sequencer_txn: i64,
    pub writer_txn: i64,
}

struct Event {
    replace: bool,
    columns: Vec<Vec<Scalar>>,
}

struct State {
    dir: PathBuf,
    meta: TableMeta,
    keys: Vec<usize>,
    pos: WalPosition,
    checkpoint: TxnHeader,
}

impl State {
    fn load(dir: &Path) -> Result<Self, Error> {
        let bytes = fs::read(dir.join("_meta")).map_err(io)?;
        let meta = crate::meta::parse_meta(&bytes)?;
        if !meta.wal_enabled
            || meta.partition_by == PARTITION_BY_NONE
            || meta
                .columns
                .get(meta.timestamp_index as usize)
                .map(|c| c.tag)
                != Some(qdb_types::TAG_TIMESTAMP)
        {
            return Err(Error::new("invalid private WAL table"));
        }
        let generation = codec::checksum(&bytes);
        let keys = (0..meta.column_count)
            .filter(|i| bytes[128 + i * 32 + 4] & 8 != 0)
            .collect();
        let head = fs::read(dir.join(DIR).join(HEAD)).map_err(io)?;
        let sequencer_txn = codec::read_head(&head, generation)?;
        let txn = fs::read(dir.join("_txn")).map_err(io)?;
        let checkpoint = crate::txn::parse_txn(codec::verified(&txn)?)?;
        let writer_txn = checkpoint.txn;
        if writer_txn < 0 || writer_txn > sequencer_txn {
            return Err(Error::new("WAL checkpoint outside sequencer range"));
        }
        Ok(Self {
            dir: dir.into(),
            meta,
            keys,
            pos: WalPosition {
                generation,
                sequencer_txn,
                writer_txn,
            },
            checkpoint,
        })
    }

    fn segment(&self, seq: i64) -> PathBuf {
        self.dir.join(DIR).join(format!("{seq}.wal"))
    }

    fn event(&self, seq: i64) -> Result<Event, Error> {
        let path = self.segment(seq);
        let bytes = fs::read(&path)
            .map_err(|e| Error::new(format!("cannot read {}: {e}", path.display())))?;
        codec::decode(self, seq, &bytes)
    }

    fn logical(&self, root: &Path, name: &str) -> Result<Table, Error> {
        let mut table = crate::table::read_physical(&StdFs, root, name, true)?;
        if self.pos.writer_txn == self.pos.sequencer_txn {
            return Ok(table);
        }
        let mut dirty = HashSet::new();
        for seq in self.pos.writer_txn + 1..=self.pos.sequencer_txn {
            let event = self.event(seq)?;
            dirty.extend(self.event_partitions(&event)?);
            self.replay_event(&mut table, event, None)?;
        }
        self.order_and_partition(&mut table, &dirty)?;
        Ok(table)
    }

    fn event_partitions(&self, event: &Event) -> Result<HashSet<i64>, Error> {
        event.columns[self.meta.timestamp_index as usize]
            .iter()
            .map(|value| {
                let Scalar::Timestamp(time) = value else {
                    return Err(Error::new("WAL requires a non-null designated timestamp"));
                };
                partition_start(self.meta.partition_by, *time)
                    .ok_or_else(|| Error::new("WAL timestamp outside calendar"))
            })
            .collect()
    }

    fn replay_event(
        &self,
        table: &mut Table,
        mut event: Event,
        selected: Option<i64>,
    ) -> Result<(), Error> {
        if let Some(partition) = selected {
            let keep: Vec<_> = event.columns[self.meta.timestamp_index as usize]
                .iter()
                .map(|value| matches!(value, Scalar::Timestamp(time) if partition_start(self.meta.partition_by, *time) == Some(partition)))
                .collect();
            for col in &mut event.columns {
                let mut keep = keep.iter();
                col.retain(|_| *keep.next().unwrap());
            }
        }
        if event.replace {
            table.columns = event.columns;
            return Ok(());
        }
        // QuestDB sorts incoming dedup keys within each timestamp.
        // Existing slots keep their position.
        if self.keys.len() > 1
            && self.keys.iter().all(|&key| {
                key == self.meta.timestamp_index as usize
                    || matches!(
                        self.meta.columns[key].tag,
                        qdb_types::TAG_INT
                            | qdb_types::TAG_LONG
                            | qdb_types::TAG_STRING
                            | qdb_types::TAG_VARCHAR
                    )
            })
        {
            let mut order: Vec<_> = (0..event.columns[0].len()).collect();
            order.sort_by(|&a, &b| {
                self.keys
                    .iter()
                    .filter(|&&key| key != self.meta.timestamp_index as usize)
                    .map(|&key| {
                        codec::compare_dedup_values(
                            self.meta.columns[key].tag,
                            &event.columns[key][a],
                            &event.columns[key][b],
                        )
                    })
                    .find(|ordering| !ordering.is_eq())
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            for col in &mut event.columns {
                *col = order
                    .iter()
                    .map(|&row| std::mem::replace(&mut col[row], Scalar::Null))
                    .collect();
            }
        }
        for (dest, src) in table.columns.iter_mut().zip(event.columns) {
            dest.extend(src);
        }
        Ok(())
    }

    // Index committed segments by partition. A replacement discards the
    // prior state, including earlier pending events. Validate every event
    // before writing any new partition.
    fn checkpoint_plan(&self) -> Result<(bool, BTreeMap<i64, Vec<i64>>), Error> {
        let mut replace = false;
        let mut pending = BTreeMap::<i64, Vec<i64>>::new();
        for seq in self.pos.writer_txn + 1..=self.pos.sequencer_txn {
            let event = self.event(seq)?;
            if event.replace {
                replace = true;
                pending.clear();
            }
            for partition in self.event_partitions(&event)? {
                pending.entry(partition).or_default().push(seq);
            }
        }
        Ok((replace, pending))
    }

    fn checkpoint_partition(
        &self,
        root: &Path,
        name: &str,
        timestamp: i64,
        events: &[i64],
        replace: bool,
    ) -> Result<Table, Error> {
        let mut table = if replace {
            Table {
                name: name.into(),
                meta: self.meta.clone(),
                txn: self.checkpoint.clone(),
                columns: vec![Vec::new(); self.meta.column_count],
                symbol_maps: vec![],
            }
        } else {
            crate::table::read_physical_selected(&StdFs, root, name, true, Some(timestamp))?
        };
        for &seq in events {
            self.replay_event(&mut table, self.event(seq)?, Some(timestamp))?;
        }
        self.order_and_partition(&mut table, &HashSet::from([timestamp]))?;
        Ok(table)
    }

    fn order_and_partition(&self, table: &mut Table, dirty: &HashSet<i64>) -> Result<(), Error> {
        let ts = self.meta.timestamp_index as usize;
        let mut order = Vec::with_capacity(table.row_count());
        for r in 0..table.row_count() {
            let Scalar::Timestamp(time) = table.columns[ts][r] else {
                return Err(Error::new("WAL requires a non-null designated timestamp"));
            };
            order.push((time, r));
        }
        order.sort_by_key(|&(ts, _)| ts);
        if !self.keys.is_empty() {
            // The designated timestamp is part of every dedup key. Keep
            // only the keys for one timestamp in memory.
            let mut seen = HashMap::new();
            let mut previous = None;
            let mut written = 0;
            for index in 0..order.len() {
                let (time, row) = order[index];
                if previous != Some(time) {
                    seen.clear();
                    previous = Some(time);
                }
                let key = codec::dedup_key(self, &table.columns, row)?;
                if let Some(&slot) = seen.get(&key) {
                    order[slot] = (time, row);
                } else {
                    seen.insert(key, written);
                    order[written] = (time, row);
                    written += 1;
                }
            }
            order.truncate(written);
        }
        for col in &mut table.columns {
            *col = order
                .iter()
                .map(|&(_, i)| std::mem::replace(&mut col[i], Scalar::Null))
                .collect();
        }
        let mut parts: Vec<PartitionRecord> = Vec::new();
        let seq = self.pos.sequencer_txn;
        for &(time, _) in &order {
            let start = partition_start(self.meta.partition_by, time)
                .ok_or_else(|| Error::new("WAL timestamp outside calendar"))?;
            if parts.last().is_none_or(|p| p.timestamp != start) {
                parts.push(PartitionRecord {
                    timestamp: start,
                    stored_row_count: 0,
                    name_txn: if dirty.contains(&start) {
                        seq
                    } else {
                        let index = table
                            .txn
                            .partitions
                            .binary_search_by_key(&start, |p| p.timestamp)
                            .map_err(|_| Error::new("missing WAL checkpoint partition"))?;
                        table.txn.partitions[index].name_txn
                    },
                });
            }
            parts.last_mut().unwrap().stored_row_count += 1;
        }
        let transient = parts.last().map_or(0, |p| p.stored_row_count as i64);
        table.txn = TxnHeader {
            txn: seq,
            transient_row_count: transient,
            fixed_row_count: order.len() as i64 - transient,
            min_timestamp: order.first().map_or(i64::MAX, |r| r.0),
            max_timestamp: order.last().map_or(i64::MIN, |r| r.0),
            symbol_counts: vec![],
            partitions: parts,
        };
        Ok(())
    }
}

fn lock(dir: &Path, write: bool) -> Result<File, Error> {
    let file = File::open(dir).map_err(io)?;
    if write {
        FileExt::lock_exclusive(&file)
    } else {
        FileExt::lock_shared(&file)
    }
    .map_err(io)?;
    Ok(file)
}

pub(crate) fn read_table(root: &Path, name: &str, dir: &Path) -> Result<Table, Error> {
    validate_rewrite_name(name)?;
    let _lock = lock(dir, false)?;
    State::load(dir)?.logical(root, name)
}

pub fn wal_position(root: &Path, name: &str) -> Result<WalPosition, Error> {
    validate_rewrite_name(name)?;
    let dir = locate_table(&StdFs, root, name)?;
    let _lock = lock(&dir, false)?;
    Ok(State::load(&dir)?.pos)
}

// The hook brackets each persistence barrier for process-kill tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Segment,
    SegmentDir,
    Head,
    HeadDir,
    Column,
    Partition,
    PartitionsDir,
    Checkpoint,
    CheckpointDir,
    Purge,
}

type Hook<'a> = &'a mut dyn FnMut(Stage, bool);

fn persist(path: &Path, bytes: &[u8], stage: Stage, hook: Hook<'_>) -> Result<(), Error> {
    let mut file = File::create(path).map_err(io)?;
    file.write_all(bytes).map_err(io)?;
    hook(stage, false);
    file.sync_all().map_err(io)?;
    hook(stage, true);
    Ok(())
}

fn barrier(dir: &Path, stage: Stage, hook: Hook<'_>) -> Result<(), Error> {
    hook(stage, false);
    sync_directory(dir)?;
    hook(stage, true);
    Ok(())
}

pub fn append_wal_rows(root: &Path, name: &str, rows: &[Vec<Scalar>]) -> Result<(), Error> {
    append(root, name, rows, false, &mut |_, _| {})
}

pub(super) fn replace(root: &Path, name: &str, rows: &[Vec<Scalar>]) -> Result<(), Error> {
    append(root, name, rows, true, &mut |_, _| {})
}

fn append(
    root: &Path,
    name: &str,
    rows: &[Vec<Scalar>],
    replace: bool,
    hook: Hook<'_>,
) -> Result<(), Error> {
    validate_rewrite_name(name)?;
    let dir = locate_table(&StdFs, root, name)?;
    let _lock = lock(&dir, true)?;
    let state = State::load(&dir)?;
    let seq = state
        .pos
        .sequencer_txn
        .checked_add(1)
        .ok_or_else(|| Error::new("WAL sequence exhausted"))?;
    let bytes = codec::encode(&state, seq, rows, replace)?;
    let wal = dir.join(DIR);
    let tmp = wal.join("segment.tmp");
    persist(&tmp, &bytes, Stage::Segment, hook)?;
    fs::rename(tmp, state.segment(seq)).map_err(io)?;
    barrier(&wal, Stage::SegmentDir, hook)?;
    let tmp = wal.join("head.tmp");
    persist(
        &tmp,
        &codec::head(state.pos.generation, seq),
        Stage::Head,
        hook,
    )?;
    fs::rename(tmp, wal.join(HEAD)).map_err(io)?;
    barrier(&wal, Stage::HeadDir, hook)
}

/// Checkpoint all pending transactions of one table. Serialized against
/// standalone readers and writers as well as other checkpoint workers.
pub fn apply_wal(root: &Path, name: &str) -> Result<i64, Error> {
    apply(root, name, &mut |_, _| {})
}

fn apply(root: &Path, name: &str, hook: Hook<'_>) -> Result<i64, Error> {
    validate_rewrite_name(name)?;
    let dir = locate_table(&StdFs, root, name)?;
    let _lock = lock(&dir, true)?;
    let state = State::load(&dir)?;
    let count = state.pos.sequencer_txn - state.pos.writer_txn;
    let txn = if count > 0 {
        let (replace, pending) = state.checkpoint_plan()?;
        let mut txn = state.checkpoint.clone();
        let mut partitions = BTreeMap::new();
        if replace {
            txn.min_timestamp = i64::MAX;
            txn.max_timestamp = i64::MIN;
        } else {
            partitions.extend(txn.partitions.iter().map(|p| (p.timestamp, p.clone())));
        }
        txn.txn = state.pos.sequencer_txn;
        for (timestamp, events) in pending {
            let table = state.checkpoint_partition(root, name, timestamp, &events, replace)?;
            let [part] = table.txn.partitions.as_slice() else {
                return Err(Error::new("invalid WAL checkpoint partition"));
            };
            // Publish a new partition generation. The old checkpoint must
            // remain readable until the new _txn is durable.
            let path = dir.join(crate::table::partition_dir(&state.meta, part)?);
            fs::create_dir_all(&path).map_err(io)?;
            persist(
                &path.join(".wal-owner"),
                &state.pos.generation.to_le_bytes(),
                Stage::Column,
                hook,
            )?;
            for (meta, values) in state.meta.columns.iter().zip(&table.columns) {
                let (data, aux) = codec::column(meta, values.iter())?;
                persist(
                    &path.join(format!("{}.d", meta.name)),
                    &data,
                    Stage::Column,
                    hook,
                )?;
                if !aux.is_empty() {
                    persist(
                        &path.join(format!("{}.i", meta.name)),
                        &aux,
                        Stage::Column,
                        hook,
                    )?;
                }
            }
            barrier(&path, Stage::Partition, hook)?;
            partitions.insert(timestamp, part.clone());
            txn.min_timestamp = txn.min_timestamp.min(table.txn.min_timestamp);
            txn.max_timestamp = txn.max_timestamp.max(table.txn.max_timestamp);
        }
        txn.partitions = partitions.into_values().collect();
        if txn.partitions.len() > ((i32::MAX as usize) - 200) / 32 {
            return Err(Error::new("too many WAL partitions"));
        }
        let total = txn
            .partitions
            .iter()
            .try_fold(0i64, |total, p| {
                i64::try_from(p.stored_row_count)
                    .ok()
                    .and_then(|rows| total.checked_add(rows))
            })
            .ok_or_else(|| Error::new("WAL row count overflow"))?;
        txn.transient_row_count = txn
            .partitions
            .last()
            .map_or(0, |p| p.stored_row_count as i64);
        txn.fixed_row_count = total - txn.transient_row_count;
        barrier(&dir, Stage::PartitionsDir, hook)?;
        let mut bytes = encode_txn(
            txn.txn,
            txn.transient_row_count,
            txn.fixed_row_count,
            txn.min_timestamp,
            txn.max_timestamp,
            &[],
            &txn.partitions,
        );
        for at in [TX_BASE_OFFSET_A, TX_BASE_OFFSET_B] {
            let base = i32_at(&bytes, at, "WAL record")? as usize;
            crate::txn::write_lag(&mut bytes[base..], txn.txn, txn.txn);
        }
        let tmp = dir.join(".wal-txn.tmp");
        persist(&tmp, &codec::seal(bytes), Stage::Checkpoint, hook)?;
        fs::rename(tmp, dir.join("_txn")).map_err(io)?;
        txn
    } else {
        state.checkpoint.clone()
    };
    // Also sync after a prior process died between rename and fsync.
    barrier(&dir, Stage::CheckpointDir, hook)?;
    purge(&state, &txn, hook)?;
    Ok(count)
}

fn purge(state: &State, txn: &TxnHeader, hook: Hook<'_>) -> Result<(), Error> {
    let live = txn
        .partitions
        .iter()
        .map(|p| crate::table::partition_dir(&state.meta, p))
        .collect::<Result<HashSet<_>, _>>()?;
    for entry in fs::read_dir(&state.dir).map_err(io)? {
        let entry = entry.map_err(io)?;
        if entry.file_type().map_err(io)?.is_dir()
            && !live.contains(entry.file_name().to_string_lossy().as_ref())
            && fs::read(entry.path().join(".wal-owner"))
                .is_ok_and(|b| b == state.pos.generation.to_le_bytes())
        {
            fs::remove_dir_all(entry.path()).map_err(io)?;
        }
    }
    let wal = state.dir.join(DIR);
    for entry in fs::read_dir(&wal).map_err(io)? {
        let entry = entry.map_err(io)?;
        let file = entry.file_name();
        let name = file.to_string_lossy();
        if matches!(&*name, "segment.tmp" | "head.tmp")
            || name
                .strip_suffix(".wal")
                .is_some_and(|s| s.parse::<i64>().is_ok())
        {
            // Under the exclusive table lock every committed event has been
            // applied. Anything above the head was never sequenced.
            fs::remove_file(entry.path()).map_err(io)?;
        }
    }
    barrier(&wal, Stage::Purge, hook)
}

/// Transfer only this transaction's new batches into a fresh private copy
/// of the committed database. The caller publishes or discards the whole copy.
pub fn merge_wal_snapshot(
    source: &Path,
    destination: &Path,
    name: &str,
    base: WalPosition,
) -> Result<WalPosition, Error> {
    validate_rewrite_name(name)?;
    let conflict = || Error::with_sqlstate("40001", "WAL table changed concurrently");
    let dir = locate_table(&StdFs, source, name).map_err(|_| conflict())?;
    let staged = State::load(&dir).map_err(|_| conflict())?;
    let current = wal_position(destination, name).map_err(|_| conflict())?;
    if current.generation != base.generation
        || staged.pos.generation != base.generation
        || current.sequencer_txn < base.sequencer_txn
        || staged.pos.writer_txn > base.sequencer_txn
        || staged.pos.sequencer_txn <= base.sequencer_txn
    {
        return Err(conflict());
    }
    for seq in base.sequencer_txn + 1..=staged.pos.sequencer_txn {
        let event = staged.event(seq)?;
        if event.replace && current.sequencer_txn != base.sequencer_txn {
            return Err(conflict());
        }
        let mut rows = vec![Vec::new(); event.columns[0].len()];
        for col in event.columns {
            for (row, value) in rows.iter_mut().zip(col) {
                row.push(value);
            }
        }
        append(destination, name, &rows, event.replace, &mut |_, _| {})?;
    }
    Ok(current)
}

pub fn wal_table_names(root: &Path) -> Result<Vec<String>, Error> {
    let db = root.join("db");
    let mut names = Vec::new();
    if !db.try_exists().map_err(io)? {
        return Ok(names);
    }
    for entry in fs::read_dir(db).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.')
            && entry.file_type().map_err(io)?.is_dir()
            && entry.path().join(DIR).try_exists().map_err(io)?
        {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// Call under the database publication lock. A broken table never causes
/// another table to lose its opportunity to catch up.
pub fn apply_wal_database(root: &Path) -> Result<i64, Error> {
    let mut total = 0;
    let mut errors = Vec::new();
    for name in wal_table_names(root)? {
        let wal = root.join("db").join(&name).join(DIR);
        let result = (|| {
            // A clean directory contains only the head. Check the positions
            // as well, so that a missing final segment cannot go unnoticed.
            let pos = wal_position(root, &name)?;
            if pos.sequencer_txn == pos.writer_txn && fs::read_dir(wal).map_err(io)?.count() == 1 {
                return Ok(0);
            }
            apply_wal(root, &name)
        })();
        match result {
            Ok(n) => total += n,
            Err(e) => errors.push(format!("{name}: {e}")),
        }
    }
    if errors.is_empty() {
        Ok(total)
    } else {
        Err(Error::new(errors.join(", ")))
    }
}
