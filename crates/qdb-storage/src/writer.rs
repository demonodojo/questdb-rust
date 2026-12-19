//! Durable append support for native, non-WAL QuestDB tables.
//!
//! Appends fixed-width, STRING, VARCHAR, and SYMBOL values, including new SYMBOL map entries
//! and bitmap postings, to NONE and ordered timestamp-partitioned tables. Column and map bytes
//! are synced before publishing a new `_txn` record in the inactive slot. A durable intent
//! holds the original blocks and file lengths until the new _txn is durable.

mod undo;
pub mod wal;
use crate::meta::ColumnMeta;
use crate::table::{locate_table, open_table_with};
use crate::txn::PartitionRecord;
use crate::{create_table, open_table, ColumnDefinition, Table};
use fs4::fs_std::FileExt;
use qdb_platform::StdFs;
use qdb_types::{partition_dir_name, partition_start, Error, Scalar, PARTITION_BY_NONE};
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use undo::AppendPlan;

const TX_BASE_OFFSET_VERSION: usize = 0;
const TX_BASE_OFFSET_A: usize = 8;
const TX_BASE_OFFSET_B: usize = 32;
const TX_BASE_OFFSET_SYMBOLS_SIZE_A: usize = 12;
const TX_BASE_OFFSET_PARTITIONS_SIZE_A: usize = 16;
const TX_BASE_OFFSET_SYMBOLS_SIZE_B: usize = 36;
const TX_BASE_OFFSET_PARTITIONS_SIZE_B: usize = 40;
const TX_RECORD_FIXED_SIZE: usize = 136;
const TX_OFFSET_TXN: usize = 0;
const TX_OFFSET_TRANSIENT_ROW_COUNT: usize = 8;
const TX_OFFSET_MAX_TIMESTAMP: usize = 32;
const TX_OFFSET_MAP_WRITER_COUNT: usize = 128;
const APPEND_INTENT_FILE: &str = ".qdb-rust-append.intent";
const APPEND_INTENT_TEMPORARY: &str = ".qdb-rust-append-intent.tmp";
const APPEND_SYMBOL_BACKUP: &str = ".qdb-rust-append-symbol-backup";
const APPEND_TXN_TEMPORARY: &str = ".qdb-rust-txn.tmp";
const INTENT_SUFFIX_ONLY: &[u8; 4] = b"QDBS";
const INTENT_INDEX_BACKUP: &[u8; 4] = b"QDBI";

/// Holds an operating-system lock on the data directory without creating a lock file.
pub struct DatabaseLock {
    _file: std::fs::File,
}

impl DatabaseLock {
    pub fn try_exclusive(data_dir: &Path) -> Result<Option<Self>, Error> {
        fs::create_dir_all(data_dir)
            .map_err(|error| Error::new(format!("cannot create data directory: {error}")))?;
        let file = std::fs::File::open(data_dir)
            .map_err(|error| Error::new(format!("cannot open data directory: {error}")))?;
        match FileExt::try_lock_exclusive(&file) {
            Ok(true) => Ok(Some(Self { _file: file })),
            Ok(false) => Ok(None),
            Err(error) => Err(Error::new(format!("cannot lock data directory: {error}"))),
        }
    }

    pub fn exclusive(data_dir: &Path) -> Result<Self, Error> {
        fs::create_dir_all(data_dir)
            .map_err(|error| Error::new(format!("cannot create data directory: {error}")))?;
        let file = std::fs::File::open(data_dir)
            .map_err(|error| Error::new(format!("cannot open data directory: {error}")))?;
        file.lock_exclusive()
            .map_err(|error| Error::new(format!("cannot lock data directory: {error}")))?;
        Ok(Self { _file: file })
    }

    pub fn shared(data_dir: &Path) -> Result<Self, Error> {
        let file = std::fs::File::open(data_dir)
            .map_err(|error| Error::new(format!("cannot open data directory: {error}")))?;
        loop {
            match FileExt::try_lock_shared(&file) {
                Ok(true) => break,
                Ok(false) => std::thread::sleep(std::time::Duration::from_millis(10)),
                Err(error) => {
                    return Err(Error::new(format!("cannot lock data directory: {error}")))
                }
            }
        }
        Ok(Self { _file: file })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppendStage {
    PartitionPrepared,
    IntentPrepared,
    IntentPublished,
    ColumnData,
    ColumnIndex,
    TransactionRenamed,
    SymbolChars,
    SymbolOffsets,
    SymbolIndexValues,
    SymbolIndexEntry,
    SymbolIndexHeader,
    Columns,
    TransactionPrepared,
    Transaction,
}

/// Appends one fully typed row and durably publishes it to a narrow native-table subset.
/// The caller must ensure QuestDB itself has no writer open for this table.
pub fn append_fixed_row(data_dir: &Path, table_name: &str, values: &[Scalar]) -> Result<(), Error> {
    append_fixed_row_with_hook(data_dir, table_name, values, |_| Ok(()))
}

/// Publishes a replacement event for WAL or rebuilds an unpartitioned non-WAL table.
pub fn replace_table_rows(
    data_dir: &Path,
    table_name: &str,
    rows: &[Vec<Scalar>],
) -> Result<(), Error> {
    let table = open_table(data_dir, table_name)?;
    if table.meta.wal_enabled {
        return wal::replace(data_dir, table_name, rows);
    }
    let definitions = table
        .meta
        .columns
        .iter()
        .map(|column| ColumnDefinition {
            name: column.name.clone(),
            type_tag: column.raw_type,
        })
        .collect::<Vec<_>>();
    replace_table_schema(data_dir, table_name, &definitions, rows)
}

/// Rebuilds a supported native table with a replacement schema and committed rows.
/// The table id and generated-id transaction floor are preserved during publication.
pub fn replace_table_schema(
    data_dir: &Path,
    table_name: &str,
    definitions: &[ColumnDefinition],
    rows: &[Vec<Scalar>],
) -> Result<(), Error> {
    validate_rewrite_name(table_name)?;
    recover_table_rewrite(data_dir, table_name)?;
    let table = open_table(data_dir, table_name)?;
    if table.meta.partition_by != PARTITION_BY_NONE || table.meta.wal_enabled {
        return Err(Error::new(
            "row rewrite currently requires a non-WAL PARTITION BY NONE table",
        ));
    }
    if table.meta.timestamp_index != -1 {
        return Err(Error::new(
            "row rewrite currently requires a table without a designated timestamp",
        ));
    }
    if definitions.is_empty() || rows.iter().any(|row| row.len() != definitions.len()) {
        return Err(Error::new("rewritten row does not match the table schema"));
    }
    let table_dir = locate_table(&StdFs, data_dir, table_name)?;
    let _lock = WriterLock::acquire(&table_dir)?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::new(format!("system clock before Unix epoch: {error}")))?
        .as_nanos();
    let stage_name = "rewrite_stage";
    let stage_root = data_dir.join(format!(".qdb-rust-stage-{}-{nonce}", std::process::id()));
    let staged_result = (|| {
        create_table(&stage_root, stage_name, definitions)?;
        for row in rows {
            append_fixed_row(&stage_root, stage_name, row)?;
        }
        let stage_dir = stage_root.join("db").join(stage_name);
        let staged_table = open_table(&stage_root, stage_name)?;
        let txn_floor =
            table.txn.txn.checked_add(1).ok_or_else(|| {
                Error::new("_txn transaction number overflow during table rewrite")
            })?;
        let txn_floor = rows.iter().fold(txn_floor, |floor, row| {
            table
                .meta
                .columns
                .iter()
                .position(|column| column.name.eq_ignore_ascii_case("id"))
                .and_then(|index| row.get(index))
                .and_then(|value| match value {
                    Scalar::Long(value) => Some(*value),
                    _ => None,
                })
                .map_or(floor, |id| floor.max(id))
        });
        let txn_floor = txn_floor.max(staged_table.txn.txn);
        set_native_txn_version(&stage_dir, staged_table.txn.txn, txn_floor)?;
        let stage_meta = stage_dir.join("_meta");
        let mut meta = fs::read(&stage_meta)
            .map_err(|error| Error::new(format!("cannot read staged _meta: {error}")))?;
        meta[16..20].copy_from_slice(&table.meta.table_id.to_le_bytes());
        fs::write(&stage_meta, meta)
            .and_then(|_| std::fs::File::open(&stage_meta)?.sync_all())
            .map_err(|error| Error::new(format!("cannot persist staged _meta: {error}")))?;
        let mut name = Vec::new();
        let units = table_name.encode_utf16().collect::<Vec<_>>();
        name.extend_from_slice(&(units.len() as i32).to_le_bytes());
        for unit in units {
            name.extend_from_slice(&unit.to_le_bytes());
        }
        name.push(0);
        let name_path = stage_dir.join("_name");
        fs::write(&name_path, name)
            .and_then(|_| std::fs::File::open(&name_path)?.sync_all())
            .map_err(|error| Error::new(format!("cannot persist staged _name: {error}")))?;
        sync_directory(&stage_dir)?;
        Ok::<_, Error>(())
    })();
    if let Err(error) = staged_result {
        let _ = fs::remove_dir_all(&stage_root);
        return Err(error);
    }
    let db_dir = data_dir.join("db");
    let target = db_dir.join(table_name);
    let old = db_dir.join(format!(".{table_name}.qdb-old"));
    let staged = stage_root.join("db").join(stage_name);
    let new = db_dir.join(format!(".{table_name}.qdb-new"));
    fs::rename(&staged, &new).map_err(|error| {
        let _ = fs::remove_dir_all(&stage_root);
        Error::new(format!("cannot stage native table replacement: {error}"))
    })?;
    fs::remove_dir_all(&stage_root)
        .map_err(|error| Error::new(format!("cannot remove native staging root: {error}")))?;
    sync_directory(&db_dir)?;
    fs::rename(&target, &old)
        .map_err(|error| Error::new(format!("cannot preserve previous native table: {error}")))?;
    sync_directory(&db_dir)?;
    if let Err(error) = fs::rename(&new, &target) {
        let _ = fs::rename(&old, &target);
        let _ = sync_directory(&db_dir);
        return Err(Error::new(format!(
            "cannot publish native table replacement: {error}"
        )));
    }
    sync_directory(&db_dir)?;
    fs::remove_dir_all(&old)
        .map_err(|error| Error::new(format!("cannot remove superseded native table: {error}")))?;
    sync_directory(&db_dir)
}

/// Drops a supported native table by atomically hiding its directory before cleanup.
pub fn drop_table(data_dir: &Path, table_name: &str) -> Result<(), Error> {
    validate_rewrite_name(table_name)?;
    recover_database_rewrite(data_dir)?;
    recover_table_rewrite(data_dir, table_name)?;
    let table = open_table(data_dir, table_name)?;
    if table.meta.partition_by != PARTITION_BY_NONE && !table.meta.wal_enabled {
        return Err(Error::new("DROP TABLE currently requires a non-WAL PARTITION BY NONE table or a private WAL table"));
    }
    let table_dir = locate_table(&StdFs, data_dir, table_name)?;
    let parent = table_dir
        .parent()
        .ok_or_else(|| Error::new("native table directory has no parent"))?;
    let _lock = WriterLock::acquire(&table_dir)?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::new(format!("system clock before Unix epoch: {error}")))?
        .as_nanos();
    let hidden = parent.join(format!(".{table_name}.qdb-rust-drop-{nonce}"));
    fs::rename(&table_dir, &hidden)
        .map_err(|error| Error::new(format!("cannot publish native table drop: {error}")))?;
    sync_directory(parent)?;
    fs::remove_dir_all(&hidden).map_err(|error| {
        Error::new(format!("cannot remove dropped native table files: {error}"))
    })?;
    sync_directory(parent)
}

pub(crate) fn recover_table_rewrite(data_dir: &Path, table_name: &str) -> Result<(), Error> {
    validate_rewrite_name(table_name)?;
    let db_dir = data_dir.join("db");
    let target = db_dir.join(table_name);
    let old = db_dir.join(format!(".{table_name}.qdb-old"));
    let new = db_dir.join(format!(".{table_name}.qdb-new"));
    if !old.exists() {
        if target.exists() && new.exists() {
            fs::remove_dir_all(&new).map_err(|error| {
                Error::new(format!(
                    "cannot discard unpublished native table stage: {error}"
                ))
            })?;
            return sync_directory(&db_dir);
        }
        return Ok(());
    }
    if target.exists() {
        sync_directory(&db_dir)?;
        fs::remove_dir_all(&old).map_err(|error| {
            Error::new(format!(
                "cannot finish native table rewrite recovery: {error}"
            ))
        })?;
    } else {
        fs::rename(&old, &target).map_err(|error| {
            Error::new(format!("cannot roll back native table rewrite: {error}"))
        })?;
    }
    if new.exists() {
        fs::remove_dir_all(&new)
            .map_err(|error| Error::new(format!("cannot remove staged native table: {error}")))?;
    }
    sync_directory(&db_dir)
}

/// Completes or rolls back a database-directory publication interrupted between renames.
pub(crate) fn recover_database_rewrite(data_dir: &Path) -> Result<(), Error> {
    let database = data_dir.join("db");
    let old = data_dir.join(".qdb-rust-db-old");
    let new = data_dir.join(".qdb-rust-db-new");
    if old.exists() {
        if database.exists() {
            // Make the winning rename durable before deleting the fallback.
            sync_directory(data_dir)?;
            fs::remove_dir_all(&old).map_err(|error| {
                Error::new(format!("cannot finish database rewrite recovery: {error}"))
            })?;
        } else {
            fs::rename(&old, &database).map_err(|error| {
                Error::new(format!("cannot roll back database rewrite: {error}"))
            })?;
        }
        if new.exists() {
            fs::remove_dir_all(&new)
                .map_err(|error| Error::new(format!("cannot remove staged database: {error}")))?;
        }
        return sync_directory(data_dir);
    }
    if database.exists() && new.exists() {
        fs::remove_dir_all(&new)
            .map_err(|error| Error::new(format!("cannot discard unpublished database: {error}")))?;
        return sync_directory(data_dir);
    }
    Ok(())
}

/// Run under the exclusive database lock, before taking any snapshots.
pub(crate) fn recover_native_tables(data_dir: &Path) -> Result<(), Error> {
    let db = data_dir.join("db");
    let inspect = |e| Error::new(format!("cannot inspect native tables for recovery: {e}"));
    let root = if db.try_exists().map_err(inspect)? {
        db.as_path()
    } else {
        data_dir
    };
    let mut names = std::collections::BTreeSet::new();
    let mut rewrites = std::collections::BTreeSet::new();
    for entry in fs::read_dir(root).map_err(inspect)? {
        let entry = entry.map_err(inspect)?;
        if !entry.file_type().map_err(inspect)?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Some(hidden) = name.strip_prefix('.') {
            if let Some(table) = hidden
                .strip_suffix(".qdb-old")
                .or_else(|| hidden.strip_suffix(".qdb-new"))
            {
                if root == db && validate_rewrite_name(table).is_ok() {
                    rewrites.insert(table.to_owned());
                }
            }
        } else {
            names.insert(name.to_owned());
        }
    }
    // Finish enumeration before renaming entries in the same directory.
    for table in rewrites {
        recover_table_rewrite(data_dir, &table)?;
        names.insert(table);
    }
    for name in names {
        let dir = root.join(&name);
        let temporary = dir.join(APPEND_INTENT_TEMPORARY);
        if dir.join(APPEND_INTENT_FILE).try_exists().map_err(inspect)?
            || temporary.try_exists().map_err(inspect)?
        {
            let _lock = WriterLock::acquire(&dir)?;
            open_locked(data_dir, &name, &dir)?;
            if temporary.try_exists().map_err(inspect)? {
                fs::remove_file(temporary).map_err(inspect)?;
                sync_directory(&dir)?;
            }
        }
    }
    Ok(())
}

fn validate_rewrite_name(table_name: &str) -> Result<(), Error> {
    if table_name.is_empty()
        || !table_name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        || !table_name.as_bytes()[0].is_ascii_lowercase() && !table_name.starts_with('_')
    {
        return Err(Error::new("invalid table name for native row rewrite"));
    }
    Ok(())
}

fn append_fixed_row_with_hook(
    data_dir: &Path,
    table_name: &str,
    values: &[Scalar],
    mut after_stage: impl FnMut(AppendStage) -> Result<(), Error>,
) -> Result<(), Error> {
    recover_database_rewrite(data_dir)?;
    recover_table_rewrite(data_dir, table_name)?;
    let table_dir = locate_table(&StdFs, data_dir, table_name)?;
    let _lock = WriterLock::acquire(&table_dir)?;
    let table = open_locked(data_dir, table_name, &table_dir)?;
    validate_table(&table, values)?;
    let timestamp = if table.meta.timestamp_index >= 0 {
        let timestamp_index = usize::try_from(table.meta.timestamp_index)
            .map_err(|_| Error::new("invalid designated timestamp column"))?;
        let timestamp = match values.get(timestamp_index) {
            Some(Scalar::Timestamp(value)) => *value,
            _ => return Err(Error::new("append requires a non-null TIMESTAMP value")),
        };
        if timestamp < table.txn.max_timestamp {
            return Err(Error::new(
                if table.meta.partition_by == PARTITION_BY_NONE {
                    "cannot insert rows out of order to non-partitioned table"
                } else {
                    "cannot insert rows out of order into an earlier partition; O3 is not implemented"
                },
            ));
        }
        Some(timestamp)
    } else {
        None
    };
    let (partition_dir, row, partitions, fixed_row_count, mut transient_row_count) =
        plan_partition(&table, timestamp)?;
    ensure_partition_dir(
        &table_dir,
        &partition_dir,
        &table.meta.columns,
        &mut after_stage,
    )?;

    let encoded = table
        .meta
        .columns
        .iter()
        .zip(values)
        .map(|(column, value)| encode_fixed_value(&table.symbol_maps, column, value))
        .collect::<Result<Vec<_>, _>>()?;

    let mut plan = AppendPlan::default();
    let mut symbol_counts = table.txn.symbol_counts.clone();
    for (column, value) in table.meta.columns.iter().zip(values) {
        let (Some(symbol_index), Scalar::Text(symbol)) = (column.symbol_index, value) else {
            continue;
        };
        let map = table
            .symbol_maps
            .get(symbol_index)
            .ok_or_else(|| Error::new("SYMBOL column map is missing"))?;
        if map.iter().any(|existing| existing == symbol) {
            continue;
        }
        let symbol_count = symbol_counts
            .get_mut(symbol_index)
            .ok_or_else(|| Error::new("SYMBOL index is outside the _txn symbol sections"))?;
        append_symbol_map_entry(
            &table_dir,
            column,
            symbol_index,
            map.len(),
            *symbol_count,
            symbol,
            &mut plan,
        )?;
        *symbol_count = symbol_count
            .checked_add(1)
            .ok_or_else(|| Error::new("SYMBOL count overflow"))?;
    }
    // Data reaches stable storage before the transaction record makes the new row visible.
    for ((column, value), bytes) in table.meta.columns.iter().zip(values).zip(&encoded) {
        append_column_file(
            &table_dir,
            &partition_dir,
            column,
            row,
            value,
            bytes,
            &mut plan,
        )?;
    }

    let txn_bytes = if table.meta.partition_by == PARTITION_BY_NONE {
        let txn_path = table_dir.join("_txn");
        let txn_bytes = fs::read(&txn_path)
            .map_err(|error| Error::new(format!("cannot read {}: {error}", txn_path.display())))?;
        updated_unpartitioned_txn(
            txn_bytes,
            &table,
            timestamp.unwrap_or(table.txn.max_timestamp),
            &symbol_counts,
        )?
    } else {
        transient_row_count = transient_row_count
            .checked_add(1)
            .ok_or_else(|| Error::new("_txn transient row count overflow"))?;
        updated_partitioned_txn(
            &table,
            timestamp.ok_or_else(|| Error::new("partitioned append requires a timestamp"))?,
            fixed_row_count,
            transient_row_count,
            &partitions,
            &symbol_counts,
        )?
    };
    let intent = plan.intent(&table_dir, &table.meta, timestamp.unwrap_or(0), &txn_bytes)?;
    create_append_intent(&table_dir, &intent, &mut after_stage)?;
    plan.apply(&mut after_stage)?;
    after_stage(AppendStage::Columns)?;
    let temporary = table_dir.join(APPEND_TXN_TEMPORARY);
    write_synced(&temporary, &txn_bytes)?;
    after_stage(AppendStage::TransactionPrepared)?;
    fs::rename(&temporary, table_dir.join("_txn"))
        .map_err(|error| Error::new(format!("cannot publish _txn: {error}")))?;
    after_stage(AppendStage::TransactionRenamed)?;
    sync_directory(&table_dir)?;
    after_stage(AppendStage::Transaction)?;
    // The durable rename is the point of no return. A cleanup error must
    // not invite a second insert of a row that was already committed.
    if let Err(error) = finish_append(&table_dir) {
        eprintln!("append committed for {table_name}, cleanup pending: {error}");
    }
    Ok(())
}

/// Chooses the partition directory and partition-local row index for the next row.
///
/// Out-of-order rows are rejected upstream. A row that starts a new partition closes the
/// previous partition (its transient count becomes its stored count) and starts an empty one.
fn plan_partition(
    table: &Table,
    timestamp: Option<i64>,
) -> Result<(String, usize, Vec<PartitionRecord>, i64, i64), Error> {
    let mut partitions = table.txn.partitions.clone();
    let mut fixed_row_count = table.txn.fixed_row_count;
    let mut transient_row_count = table.txn.transient_row_count;
    if table.meta.partition_by == PARTITION_BY_NONE {
        let row = usize::try_from(transient_row_count)
            .map_err(|_| Error::new("_txn: transient row count does not fit usize"))?;
        return Ok((
            "default".to_string(),
            row,
            partitions,
            fixed_row_count,
            transient_row_count,
        ));
    }
    let timestamp = timestamp
        .ok_or_else(|| Error::new("partitioned append requires a designated timestamp"))?;
    let start = partition_start(table.meta.partition_by, timestamp)
        .ok_or_else(|| Error::new("designated timestamp is outside the partition calendar"))?;
    let dir = partition_dir_name(table.meta.partition_by, timestamp)
        .ok_or_else(|| Error::new("designated timestamp is outside the partition calendar"))?;
    match partitions.last() {
        None => {
            partitions.push(PartitionRecord {
                timestamp: start,
                stored_row_count: 0,
                name_txn: -1,
            });
            Ok((dir, 0, partitions, fixed_row_count, transient_row_count))
        }
        Some(last) if last.timestamp == start => {
            let row = usize::try_from(transient_row_count)
                .map_err(|_| Error::new("_txn: transient row count does not fit usize"))?;
            Ok((dir, row, partitions, fixed_row_count, transient_row_count))
        }
        Some(last) if start > last.timestamp => {
            let stored = u64::try_from(transient_row_count)
                .map_err(|_| Error::new("_txn: negative transient row count"))?;
            partitions
                .last_mut()
                .ok_or_else(|| Error::new("_txn: partition list disappeared"))?
                .stored_row_count = stored;
            fixed_row_count = fixed_row_count
                .checked_add(transient_row_count)
                .ok_or_else(|| Error::new("_txn fixed row count overflow"))?;
            transient_row_count = 0;
            partitions.push(PartitionRecord {
                timestamp: start,
                stored_row_count: 0,
                name_txn: -1,
            });
            Ok((dir, 0, partitions, fixed_row_count, transient_row_count))
        }
        Some(_) => Err(Error::new(
            "cannot insert rows out of order into an earlier partition; O3 is not implemented",
        )),
    }
}

/// Creates a new partition directory with empty column files, matching `TableUtils`.
fn ensure_partition_dir(
    table_dir: &Path,
    partition_dir: &str,
    columns: &[ColumnMeta],
    after_stage: &mut impl FnMut(AppendStage) -> Result<(), Error>,
) -> Result<(), Error> {
    let dir = table_dir.join(partition_dir);
    if dir.is_dir() {
        return Ok(());
    }
    // A previous attempt may have left this workspace incomplete. No committed
    // partition refers to it, and each required file is initialized from scratch.
    let staging = table_dir.join(".qdb-rust-partition-stage");
    fs::create_dir_all(&staging)
        .map_err(|error| Error::new(format!("cannot stage partition {partition_dir}: {error}")))?;
    for column in columns {
        write_synced(&staging.join(format!("{}.d", column.name)), &[])?;
        if column.tag == qdb_types::TAG_STRING {
            write_synced(&staging.join(format!("{}.i", column.name)), &[0; 8])?;
        } else if column.tag == qdb_types::TAG_VARCHAR {
            write_synced(&staging.join(format!("{}.i", column.name)), &[])?;
        }
    }
    sync_directory(&staging)?;
    after_stage(AppendStage::PartitionPrepared)?;
    fs::rename(&staging, &dir).map_err(|error| {
        Error::new(format!("cannot publish partition {partition_dir}: {error}"))
    })?;
    sync_directory(table_dir)
}

fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .map_err(|error| Error::new(format!("cannot create {}: {error}", path.display())))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|error| Error::new(format!("cannot persist {}: {error}", path.display())))
}

fn create_append_intent(
    table_dir: &Path,
    bytes: &[u8],
    after_stage: &mut impl FnMut(AppendStage) -> Result<(), Error>,
) -> Result<(), Error> {
    let temporary = table_dir.join(APPEND_INTENT_TEMPORARY);
    write_synced(&temporary, bytes)?;
    after_stage(AppendStage::IntentPrepared)?;
    fs::rename(&temporary, table_dir.join(APPEND_INTENT_FILE))
        .map_err(|error| Error::new(format!("cannot publish append intent: {error}")))?;
    sync_directory(table_dir)?;
    after_stage(AppendStage::IntentPublished)
}

fn symbol_index_file_names(table: &Table) -> Result<Vec<String>, Error> {
    let mut names = Vec::new();
    for column in &table.meta.columns {
        if column.symbol_index.is_none() {
            continue;
        }
        if column.name.contains(['/', '\\']) || matches!(column.name.as_str(), "." | "..") {
            return Err(Error::new("invalid SYMBOL column name in metadata"));
        }
        names.push(format!("{}.k", column.name));
        names.push(format!("{}.v", column.name));
    }
    Ok(names)
}

fn copy_synced(from: &Path, to: &Path) -> Result<(), Error> {
    fs::copy(from, to)
        .and_then(|_| std::fs::File::open(to)?.sync_all())
        .map_err(|error| {
            Error::new(format!(
                "cannot copy {} to {}: {error}",
                from.display(),
                to.display()
            ))
        })
}

// Only needed to recover an intent left by a previous version of the writer.
fn restore_symbol_indexes(table_dir: &Path, table: &Table) -> Result<(), Error> {
    let backup = table_dir.join(APPEND_SYMBOL_BACKUP);
    let names = symbol_index_file_names(table)?;
    if names.is_empty() || names.iter().any(|name| !backup.join(name).is_file()) {
        return Err(Error::new(
            "append recovery required: SYMBOL index backup is incomplete",
        ));
    }
    for name in names {
        copy_synced(&backup.join(&name), &table_dir.join(name))?;
    }
    sync_directory(table_dir)
}

pub(crate) fn recover_pending_append(
    data_dir: &Path,
    table_name: &str,
    table_dir: &Path,
) -> Result<Option<Table>, Error> {
    let pending = table_dir
        .join(APPEND_INTENT_FILE)
        .try_exists()
        .map_err(|error| Error::new(format!("cannot inspect append intent: {error}")))?;
    if !pending {
        return Ok(None);
    }
    let _lock = WriterLock::acquire(table_dir)?;
    open_locked(data_dir, table_name, table_dir).map(Some)
}

fn open_locked(data_dir: &Path, table_name: &str, table_dir: &Path) -> Result<Table, Error> {
    let path = table_dir.join(APPEND_INTENT_FILE);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return open_table_with(&StdFs, data_dir, table_name)
        }
        Err(error) => return Err(Error::new(format!("cannot read append intent: {error}"))),
    };
    let table = if bytes.starts_with(undo::MAGIC) {
        undo::recover(table_dir, &bytes)?;
        open_table_with(&StdFs, data_dir, table_name)?
    } else {
        let table = open_table_with(&StdFs, data_dir, table_name)?;
        recover_legacy_append(table_dir, &table, &bytes)?;
        table
    };
    // A previous process may have died between rename and the directory sync.
    sync_directory(table_dir)?;
    finish_append(table_dir)?;
    Ok(table)
}

fn recover_legacy_append(table_dir: &Path, table: &Table, bytes: &[u8]) -> Result<(), Error> {
    let (base, kind) =
        match bytes.split_first_chunk::<8>() {
            Some((base, kind @ ([] | b"QDBS" | b"QDBI"))) => (base, kind),
            _ => return Err(Error::new(
                "append recovery required: append intent is malformed; table writes are disabled",
            )),
        };
    let base_version = i64::from_le_bytes(*base);
    if base_version < 0 {
        return Err(Error::new("invalid append intent version"));
    }
    if table.txn.txn == base_version {
        if kind == INTENT_INDEX_BACKUP {
            restore_symbol_indexes(table_dir, table)?;
        } else if kind != INTENT_SUFFIX_ONLY && !table.txn.symbol_counts.is_empty() {
            return Err(Error::new(
                "append recovery required: an append was interrupted before _txn publication; table writes are disabled",
            ));
        }
        // The committed row count bounds each column read. The next append
        // writes from that same boundary, including the variable-width offsets.
    } else if base_version.checked_add(1) != Some(table.txn.txn) {
        return Err(Error::new(
            "append recovery required: _txn does not match the pending append intent; table writes are disabled",
        ));
    }
    Ok(())
}

fn finish_append(table_dir: &Path) -> Result<(), Error> {
    match fs::remove_file(table_dir.join(APPEND_TXN_TEMPORARY)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(Error::new(format!("cannot remove staged _txn: {error}"))),
    }
    let path = table_dir.join(APPEND_INTENT_FILE);
    match fs::remove_file(&path) {
        Ok(()) => sync_directory(table_dir)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(Error::new(format!("cannot remove append intent: {error}"))),
    }
    match fs::remove_dir_all(table_dir.join(APPEND_SYMBOL_BACKUP)) {
        Ok(()) => sync_directory(table_dir),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::new(format!(
            "cannot remove SYMBOL index backup: {error}"
        ))),
    }
}

fn sync_directory(path: &Path) -> Result<(), Error> {
    std::fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| Error::new(format!("cannot sync {}: {error}", path.display())))
}

fn validate_table(table: &Table, values: &[Scalar]) -> Result<(), Error> {
    if table.meta.wal_enabled {
        return Err(Error::new("append currently requires a non-WAL table"));
    }
    if table.meta.partition_by == PARTITION_BY_NONE {
        let valid_partition_layout = if table.meta.timestamp_index >= 0 {
            matches!(
                table.txn.partitions.as_slice(),
                [partition] if partition.timestamp == 0
                    && partition.stored_row_count == 0
                    && partition.name_txn == -1
            )
        } else {
            table.txn.partitions.is_empty()
        };
        if table.txn.fixed_row_count != 0 || !valid_partition_layout {
            return Err(Error::new(
                "append currently requires a supported empty partition layout on a PARTITION BY NONE table",
            ));
        }
    } else {
        if table.meta.timestamp_index < 0 {
            return Err(Error::new(
                "partitioned append requires a designated timestamp",
            ));
        }
        if table.txn.fixed_row_count < 0 || table.txn.transient_row_count < 0 {
            return Err(Error::new(
                "_txn: negative row count on a partitioned table",
            ));
        }
        let mut previous = None;
        for partition in &table.txn.partitions {
            if partition.name_txn != -1 {
                return Err(Error::new(
                    "append does not support renamed partition directories",
                ));
            }
            if previous.is_some_and(|timestamp| partition.timestamp <= timestamp) {
                return Err(Error::new("_txn: partition timestamps are not sorted"));
            }
            previous = Some(partition.timestamp);
        }
    }
    if values.len() != table.meta.columns.len() {
        return Err(Error::new(format!(
            "append row has {} values but table has {} columns",
            values.len(),
            table.meta.columns.len()
        )));
    }
    for column in &table.meta.columns {
        if column.name.contains(['/', '\\']) || matches!(column.name.as_str(), "." | "..") {
            return Err(Error::new("invalid column name in metadata"));
        }
        if !matches!(
            column.tag,
            qdb_types::TAG_BOOLEAN
                | qdb_types::TAG_BYTE
                | qdb_types::TAG_SHORT
                | qdb_types::TAG_CHAR
                | qdb_types::TAG_INT
                | qdb_types::TAG_LONG
                | qdb_types::TAG_DATE
                | qdb_types::TAG_TIMESTAMP
                | qdb_types::TAG_SYMBOL
                | qdb_types::TAG_STRING
                | qdb_types::TAG_LONG256
                | qdb_types::TAG_VARCHAR
                | qdb_types::TAG_FLOAT
                | qdb_types::TAG_DOUBLE
        ) {
            return Err(Error::new(format!(
                "append does not yet support {} column `{}`",
                qdb_types::type_name(column.tag),
                column.name
            )));
        }
    }
    Ok(())
}

fn append_column_file(
    table_dir: &Path,
    partition_dir: &str,
    column: &ColumnMeta,
    row: usize,
    value: &Scalar,
    bytes: &[u8],
    plan: &mut AppendPlan,
) -> Result<(), Error> {
    let path = table_dir
        .join(partition_dir)
        .join(format!("{}.d", column.name));
    if column.tag == qdb_types::TAG_STRING {
        return append_string_column(table_dir, partition_dir, column, row, bytes, &path, plan);
    }
    if column.tag == qdb_types::TAG_VARCHAR {
        return append_varchar_column(table_dir, partition_dir, column, row, value, &path, plan);
    }
    let offset = row
        .checked_mul(bytes.len())
        .ok_or_else(|| Error::new("column append offset overflow"))?;
    plan.push(&path, offset, bytes, AppendStage::ColumnData);
    Ok(())
}

fn append_varchar_column(
    table_dir: &Path,
    partition_dir: &str,
    column: &ColumnMeta,
    row: usize,
    value: &Scalar,
    data_path: &Path,
    plan: &mut AppendPlan,
) -> Result<(), Error> {
    const AUX_WIDTH: usize = 16;
    const FLAG_INLINED: u32 = 1;
    const FLAG_NULL: u32 = 4;
    let index_path = table_dir
        .join(partition_dir)
        .join(format!("{}.i", column.name));
    let mut index = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&index_path)
        .map_err(|error| Error::new(format!("cannot open {}: {error}", index_path.display())))?;
    let data_offset = if row == 0 {
        0
    } else {
        let previous_at = row
            .checked_sub(1)
            .and_then(|value| value.checked_mul(AUX_WIDTH))
            .ok_or_else(|| Error::new("VARCHAR previous row offset overflow"))?;
        let mut previous = [0; AUX_WIDTH];
        index
            .seek(SeekFrom::Start(previous_at as u64))
            .and_then(|_| index.read_exact(&mut previous))
            .map_err(|error| {
                Error::new(format!("cannot read {}: {error}", index_path.display()))
            })?;
        let header = u32::from_le_bytes(previous[..4].try_into().unwrap());
        if header == 0 {
            return Err(Error::new(format!(
                "{}: previous VARCHAR auxiliary row is uninitialized",
                column.name
            )));
        }
        let offset_word = u64::from_le_bytes(previous[8..16].try_into().unwrap());
        let previous_offset = usize::try_from(offset_word >> 16)
            .map_err(|_| Error::new("VARCHAR data offset does not fit usize"))?;
        let previous_size = if header & (FLAG_NULL | FLAG_INLINED) != 0 {
            0
        } else {
            ((header >> 4) & 0x0FFF_FFFF) as usize
        };
        previous_offset
            .checked_add(previous_size)
            .ok_or_else(|| Error::new("VARCHAR previous data end overflow"))?
    };
    let (aux, payload) = encode_varchar(column, value, data_offset)?;
    if !payload.is_empty() {
        plan.push(data_path, data_offset, &payload, AppendStage::ColumnData);
    }

    let row_at = row
        .checked_mul(AUX_WIDTH)
        .ok_or_else(|| Error::new("VARCHAR auxiliary row position overflow"))?;
    plan.push(&index_path, row_at, &aux, AppendStage::ColumnIndex);
    Ok(())
}

fn encode_varchar(
    column: &ColumnMeta,
    value: &Scalar,
    data_offset: usize,
) -> Result<([u8; 16], Vec<u8>), Error> {
    const AUX_WIDTH: usize = 16;
    const FLAG_ASCII: u32 = 2;
    const FLAG_INLINED: u32 = 1;
    const FLAG_NULL: u32 = 4;
    const MAX_INLINE: usize = 9;
    const MAX_LENGTH: usize = 1 << 28;
    const MAX_DATA_OFFSET: usize = 1 << 48;

    if data_offset >= MAX_DATA_OFFSET {
        return Err(Error::new(
            "VARCHAR data column exceeds the 48-bit offset limit",
        ));
    }

    let mut aux = [0; AUX_WIDTH];
    let mut payload = Vec::new();
    match value {
        Scalar::Null => aux[..4].copy_from_slice(&FLAG_NULL.to_le_bytes()),
        Scalar::Text(text) => {
            let utf8 = text.as_bytes();
            if utf8.len() >= MAX_LENGTH {
                return Err(Error::new(
                    "VARCHAR value exceeds QuestDB's 28-bit byte length limit",
                ));
            }
            let mut flags = if text.is_ascii() { FLAG_ASCII } else { 0 };
            if utf8.len() <= MAX_INLINE {
                flags |= FLAG_INLINED;
                let header = ((utf8.len() as u32) << 4) | flags;
                aux[..4].copy_from_slice(&header.to_le_bytes());
                aux[1..1 + utf8.len()].copy_from_slice(utf8);
            } else {
                let header = ((utf8.len() as u32) << 4) | flags;
                aux[..4].copy_from_slice(&header.to_le_bytes());
                aux[4..10].copy_from_slice(&utf8[..6]);
                payload.extend_from_slice(utf8);
            }
        }
        _ => {
            return Err(Error::new(format!(
                "append value does not match VARCHAR column `{}`",
                column.name
            )))
        }
    }
    let end = data_offset
        .checked_add(payload.len())
        .ok_or_else(|| Error::new("VARCHAR data append size overflow"))?;
    if end > MAX_DATA_OFFSET {
        return Err(Error::new(
            "VARCHAR data column exceeds the 48-bit offset limit",
        ));
    }
    let offset = u64::try_from(data_offset)
        .map_err(|_| Error::new("VARCHAR data offset does not fit u64"))?;
    aux[10..16].copy_from_slice(&offset.to_le_bytes()[..6]);
    Ok((aux, payload))
}

fn append_string_column(
    table_dir: &Path,
    partition_dir: &str,
    column: &ColumnMeta,
    row: usize,
    bytes: &[u8],
    data_path: &Path,
    plan: &mut AppendPlan,
) -> Result<(), Error> {
    let index_path = table_dir
        .join(partition_dir)
        .join(format!("{}.i", column.name));
    let mut index = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&index_path)
        .map_err(|error| Error::new(format!("cannot open {}: {error}", index_path.display())))?;
    let row_offset = row
        .checked_mul(8)
        .ok_or_else(|| Error::new("STRING offset index position overflow"))?;
    let mut offset_bytes = [0; 8];
    index
        .seek(SeekFrom::Start(row_offset as u64))
        .and_then(|_| index.read_exact(&mut offset_bytes))
        .map_err(|error| Error::new(format!("cannot read {}: {error}", index_path.display())))?;
    let start = i64::from_le_bytes(offset_bytes);
    let start = usize::try_from(start)
        .map_err(|_| Error::new(format!("{}: invalid STRING append offset", column.name)))?;
    let data_len = usize::try_from(
        fs::metadata(data_path)
            .map_err(|error| Error::new(format!("cannot stat {}: {error}", data_path.display())))?
            .len(),
    )
    .map_err(|_| Error::new("STRING data file length does not fit usize"))?;
    if start > data_len {
        return Err(Error::new(format!(
            "{}: STRING append offset {start} exceeds data file length {data_len}",
            column.name
        )));
    }
    let end = start
        .checked_add(bytes.len())
        .ok_or_else(|| Error::new("STRING data append size overflow"))?;
    plan.push(data_path, start, bytes, AppendStage::ColumnData);

    let next_slot = row
        .checked_add(1)
        .and_then(|value| value.checked_mul(8))
        .ok_or_else(|| Error::new("STRING next offset position overflow"))?;
    let next_offset =
        i64::try_from(end).map_err(|_| Error::new("STRING data offset does not fit i64"))?;
    plan.push(
        &index_path,
        next_slot,
        &next_offset.to_le_bytes(),
        AppendStage::ColumnIndex,
    );
    Ok(())
}

fn write_at(path: &Path, offset: usize, bytes: &[u8]) -> Result<(), Error> {
    let end = offset
        .checked_add(bytes.len())
        .ok_or_else(|| Error::new("column append size overflow"))?;
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| Error::new(format!("cannot open {}: {error}", path.display())))?;
    ensure_len(&mut file, end, path)?;
    file.seek(SeekFrom::Start(offset as u64))
        .and_then(|_| file.write_all(bytes))
        .and_then(|_| file.sync_all())
        .map_err(|error| Error::new(format!("cannot append {}: {error}", path.display())))
}

fn ensure_len(file: &mut std::fs::File, required: usize, path: &Path) -> Result<(), Error> {
    let current = usize::try_from(
        file.metadata()
            .map_err(|error| Error::new(format!("cannot stat {}: {error}", path.display())))?
            .len(),
    )
    .map_err(|_| Error::new("column file length does not fit usize"))?;
    if required > current {
        let grown = required
            .checked_add(4095)
            .map(|size| size & !4095)
            .ok_or_else(|| Error::new("column file growth overflow"))?;
        file.set_len(grown as u64)
            .map_err(|error| Error::new(format!("cannot grow {}: {error}", path.display())))?;
    }
    Ok(())
}

fn append_symbol_map_entry(
    table_dir: &Path,
    column: &ColumnMeta,
    symbol_index: usize,
    current_count: usize,
    current_txn_count: i32,
    value: &str,
    plan: &mut AppendPlan,
) -> Result<(), Error> {
    if column.symbol_index != Some(symbol_index) {
        return Err(Error::new(
            "SYMBOL metadata index does not match the map index",
        ));
    }
    let current_txn_count = usize::try_from(current_txn_count)
        .map_err(|_| Error::new("negative SYMBOL count in _txn"))?;
    if current_count != current_txn_count {
        return Err(Error::new("SYMBOL map count does not match _txn"));
    }
    let root = table_dir.join(format!("{}.", column.name));
    let chars_path = root.with_extension("c");
    let offsets_path = root.with_extension("o");
    let key_path = root.with_extension("k");
    let values_path = root.with_extension("v");

    let capacity_bytes = read_file_at(&offsets_path, 0, 4)?;
    let capacity = u32::try_from(i32::from_le_bytes(capacity_bytes.try_into().unwrap()))
        .map_err(|_| Error::new("SYMBOL map capacity is negative"))?;
    if capacity < 2 || !capacity.is_power_of_two() {
        return Err(Error::new("SYMBOL map has an invalid capacity"));
    }
    let old_end_slot = 64_usize
        .checked_add(
            current_count
                .checked_mul(8)
                .ok_or_else(|| Error::new("SYMBOL offset index overflow"))?,
        )
        .ok_or_else(|| Error::new("SYMBOL offset index overflow"))?;
    let old_char_end = i64::from_le_bytes(
        read_file_at(&offsets_path, old_end_slot, 8)?
            .try_into()
            .unwrap(),
    );
    let old_char_end = usize::try_from(old_char_end)
        .map_err(|_| Error::new("SYMBOL character offset is negative or too large"))?;
    let chars_len = usize::try_from(
        fs::metadata(&chars_path)
            .map_err(|error| Error::new(format!("cannot stat {}: {error}", chars_path.display())))?
            .len(),
    )
    .map_err(|_| Error::new("SYMBOL character file length does not fit usize"))?;
    if old_char_end > chars_len {
        return Err(Error::new("SYMBOL character offset exceeds its data file"));
    }
    let encoded = encode_string(value)?;
    let new_char_end = old_char_end
        .checked_add(encoded.len())
        .ok_or_else(|| Error::new("SYMBOL character data size overflow"))?;
    let symbol_offset =
        i64::try_from(old_end_slot).map_err(|_| Error::new("SYMBOL offset does not fit i64"))?;

    // `.c` and `.o` are durable before the hash index can point at this symbol.
    plan.push(
        &chars_path,
        old_char_end,
        &encoded,
        AppendStage::SymbolChars,
    );
    let next_end_slot = old_end_slot
        .checked_add(8)
        .ok_or_else(|| Error::new("SYMBOL next offset slot overflow"))?;
    plan.push(
        &offsets_path,
        next_end_slot,
        &i64::try_from(new_char_end)
            .map_err(|_| Error::new("SYMBOL character end does not fit i64"))?
            .to_le_bytes(),
        AppendStage::SymbolOffsets,
    );

    let max_hash = (capacity / 2)
        .checked_next_power_of_two()
        .unwrap_or(i32::MAX as u32)
        .saturating_sub(1)
        .max(1);
    let mut hash = 0_u32;
    for unit in value.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(u32::from(unit));
    }
    let hash = ((hash & 0x0fff_ffff) & max_hash) as i32;
    append_symbol_hash_posting(&key_path, &values_path, hash, symbol_offset, plan)?;
    Ok(())
}

fn append_symbol_hash_posting(
    key_path: &Path,
    values_path: &Path,
    hash: i32,
    value: i64,
    plan: &mut AppendPlan,
) -> Result<(), Error> {
    const KEY_HEADER: usize = 64;
    const KEY_ENTRY_SIZE: usize = 32;
    const VALUE_RESERVED: usize = 16;
    const KEY_SIGNATURE: u8 = 0xfa;
    const HEADER_SEQUENCE: usize = 1;
    const HEADER_VALUE_SIZE: usize = 9;
    const HEADER_BLOCK_COUNT: usize = 17;
    const HEADER_KEY_COUNT: usize = 21;
    const HEADER_SEQUENCE_CHECK: usize = 29;
    const HEADER_MAX_VALUE: usize = 37;

    if hash < 0 {
        return Err(Error::new("SYMBOL hash bucket cannot be negative"));
    }
    let header = read_file_at(key_path, 0, KEY_HEADER)?;
    if header[0] != KEY_SIGNATURE {
        return Err(Error::new("SYMBOL bitmap index has an invalid signature"));
    }
    let sequence = i64_at(&header, HEADER_SEQUENCE, "SYMBOL index sequence")?;
    if sequence
        != i64_at(
            &header,
            HEADER_SEQUENCE_CHECK,
            "SYMBOL index sequence check",
        )?
    {
        return Err(Error::new("SYMBOL bitmap index sequence is inconsistent"));
    }
    let mut value_mem_size = usize::try_from(i64_at(
        &header,
        HEADER_VALUE_SIZE,
        "SYMBOL index values size",
    )?)
    .map_err(|_| Error::new("SYMBOL index values size is negative"))?;
    let block_values = i32_at(&header, HEADER_BLOCK_COUNT, "SYMBOL index block size")?;
    if block_values <= 0 || !(block_values as u32).is_power_of_two() {
        return Err(Error::new("SYMBOL bitmap index has an invalid block size"));
    }
    let block_capacity = usize::try_from(block_values)
        .ok()
        .and_then(|count| count.checked_mul(8))
        .and_then(|size| size.checked_add(VALUE_RESERVED))
        .ok_or_else(|| Error::new("SYMBOL index value block size overflow"))?;
    if value_mem_size % block_capacity != 0 {
        return Err(Error::new("SYMBOL bitmap index values size is misaligned"));
    }
    let mut key_count = i32_at(&header, HEADER_KEY_COUNT, "SYMBOL index key count")?;
    if key_count < 0 {
        return Err(Error::new("SYMBOL bitmap index key count is negative"));
    }
    let value_len = usize::try_from(
        fs::metadata(values_path)
            .map_err(|error| Error::new(format!("cannot stat {}: {error}", values_path.display())))?
            .len(),
    )
    .map_err(|_| Error::new("SYMBOL index values file length does not fit usize"))?;
    if value_mem_size > value_len {
        return Err(Error::new(
            "SYMBOL bitmap index values size exceeds its file",
        ));
    }

    let key = usize::try_from(hash).unwrap();
    let key_offset = KEY_HEADER
        .checked_add(
            key.checked_mul(KEY_ENTRY_SIZE)
                .ok_or_else(|| Error::new("SYMBOL index key offset overflow"))?,
        )
        .ok_or_else(|| Error::new("SYMBOL index key offset overflow"))?;
    let mut entry = if hash < key_count {
        read_file_at(key_path, key_offset, KEY_ENTRY_SIZE)?
    } else {
        vec![0; KEY_ENTRY_SIZE]
    };
    let count = i64_at(&entry, 0, "SYMBOL index posting count")?;
    if count < 0 || i64_at(&entry, 24, "SYMBOL index posting count check")? != count {
        return Err(Error::new("SYMBOL bitmap index key entry is inconsistent"));
    }
    let new_count = count
        .checked_add(1)
        .ok_or_else(|| Error::new("SYMBOL index posting count overflow"))?;
    let mut first_block = i64_at(&entry, 8, "SYMBOL index first block")?;
    let mut last_block = i64_at(&entry, 16, "SYMBOL index last block")?;

    let new_value_mem_size;
    if count == 0 || count % i64::from(block_values) == 0 {
        let block_at = value_mem_size;
        let block_end = block_at
            .checked_add(block_capacity)
            .ok_or_else(|| Error::new("SYMBOL index values size overflow"))?;
        let mut block = vec![0; block_capacity];
        block[..8].copy_from_slice(&value.to_le_bytes());
        let previous_block;
        if count > 0 {
            let previous = usize::try_from(last_block)
                .map_err(|_| Error::new("SYMBOL index last block is negative"))?;
            if previous
                .checked_add(block_capacity)
                .is_none_or(|previous_end| previous_end > value_mem_size)
            {
                return Err(Error::new(
                    "SYMBOL index last block exceeds its values area",
                ));
            }
            block[VALUE_RESERVED..VALUE_RESERVED + 8]
                .copy_from_slice(&(previous as i64).to_le_bytes());
            previous_block = Some(previous);
            last_block = block_at as i64;
        } else {
            previous_block = None;
            first_block = block_at as i64;
            last_block = block_at as i64;
        }
        plan.push(
            values_path,
            block_at,
            &block,
            AppendStage::SymbolIndexValues,
        );
        if let Some(previous) = previous_block {
            plan.push(
                values_path,
                previous + block_capacity - 8,
                &(block_at as i64).to_le_bytes(),
                AppendStage::SymbolIndexValues,
            );
        }
        value_mem_size = block_end;
        new_value_mem_size = block_end;
    } else {
        let last = usize::try_from(last_block)
            .map_err(|_| Error::new("SYMBOL index last block is negative"))?;
        let cell = usize::try_from(count % i64::from(block_values)).unwrap();
        let cell_at = last
            .checked_add(cell * 8)
            .ok_or_else(|| Error::new("SYMBOL index posting offset overflow"))?;
        if last
            .checked_add(block_capacity)
            .is_none_or(|last_end| last_end > value_mem_size)
        {
            return Err(Error::new(
                "SYMBOL index last block exceeds its values area",
            ));
        }
        plan.push(
            values_path,
            cell_at,
            &value.to_le_bytes(),
            AppendStage::SymbolIndexValues,
        );
        new_value_mem_size = value_mem_size;
    }

    let max_value = i64_at(&header, HEADER_MAX_VALUE, "SYMBOL index max value")?;
    if value > max_value {
        plan.push(
            key_path,
            HEADER_MAX_VALUE,
            &value.to_le_bytes(),
            AppendStage::SymbolIndexHeader,
        );
    }
    if new_value_mem_size
        != usize::try_from(i64_at(
            &header,
            HEADER_VALUE_SIZE,
            "SYMBOL index values size",
        )?)
        .map_err(|_| Error::new("SYMBOL index values size is negative"))?
    {
        write_bitmap_header(key_path, sequence, new_value_mem_size, None, plan)?;
    }

    entry[0..8].copy_from_slice(&new_count.to_le_bytes());
    entry[8..16].copy_from_slice(&first_block.to_le_bytes());
    entry[16..24].copy_from_slice(&last_block.to_le_bytes());
    entry[24..32].copy_from_slice(&new_count.to_le_bytes());
    plan.push(key_path, key_offset, &entry, AppendStage::SymbolIndexEntry);
    if hash >= key_count {
        key_count = hash + 1;
        write_bitmap_header(
            key_path,
            sequence
                .checked_add(1)
                .ok_or_else(|| Error::new("SYMBOL index sequence overflow"))?,
            value_mem_size,
            Some(key_count),
            plan,
        )?;
    }
    Ok(())
}

fn write_bitmap_header(
    key_path: &Path,
    sequence: i64,
    value_size: usize,
    key_count: Option<i32>,
    plan: &mut AppendPlan,
) -> Result<(), Error> {
    let next_sequence = sequence
        .checked_add(1)
        .ok_or_else(|| Error::new("SYMBOL index sequence overflow"))?;
    plan.push(
        key_path,
        1,
        &next_sequence.to_le_bytes(),
        AppendStage::SymbolIndexHeader,
    );
    plan.push(
        key_path,
        9,
        &i64::try_from(value_size)
            .map_err(|_| Error::new("SYMBOL index value size does not fit i64"))?
            .to_le_bytes(),
        AppendStage::SymbolIndexHeader,
    );
    if let Some(key_count) = key_count {
        plan.push(
            key_path,
            21,
            &key_count.to_le_bytes(),
            AppendStage::SymbolIndexHeader,
        );
    }
    plan.push(
        key_path,
        29,
        &next_sequence.to_le_bytes(),
        AppendStage::SymbolIndexHeader,
    );
    Ok(())
}

fn read_file_at(path: &Path, offset: usize, len: usize) -> Result<Vec<u8>, Error> {
    let mut file = OpenOptions::new()
        .read(true)
        .open(path)
        .map_err(|error| Error::new(format!("cannot open {}: {error}", path.display())))?;
    let mut bytes = vec![0; len];
    file.seek(SeekFrom::Start(offset as u64))
        .and_then(|_| file.read_exact(&mut bytes))
        .map_err(|error| Error::new(format!("cannot read {}: {error}", path.display())))?;
    Ok(bytes)
}

fn set_native_txn_version(
    table_dir: &Path,
    current_version: i64,
    target_version: i64,
) -> Result<(), Error> {
    if target_version < current_version {
        return Err(Error::new("cannot decrease native _txn transaction number"));
    }
    if target_version == current_version {
        return Ok(());
    }
    let path = table_dir.join("_txn");
    let bytes = fs::read(&path)
        .map_err(|error| Error::new(format!("cannot read {}: {error}", path.display())))?;
    let version = i64_at(&bytes, TX_BASE_OFFSET_VERSION, "_txn version")?;
    if version != current_version {
        return Err(Error::new("staged _txn version changed before rewrite"));
    }
    let (source_base_at, source_symbols_at, source_partitions_at) = if version & 1 == 0 {
        (
            TX_BASE_OFFSET_A,
            TX_BASE_OFFSET_SYMBOLS_SIZE_A,
            TX_BASE_OFFSET_PARTITIONS_SIZE_A,
        )
    } else {
        (
            TX_BASE_OFFSET_B,
            TX_BASE_OFFSET_SYMBOLS_SIZE_B,
            TX_BASE_OFFSET_PARTITIONS_SIZE_B,
        )
    };
    let (target_base_at, target_symbols_at, target_partitions_at) = if target_version & 1 == 0 {
        (
            TX_BASE_OFFSET_A,
            TX_BASE_OFFSET_SYMBOLS_SIZE_A,
            TX_BASE_OFFSET_PARTITIONS_SIZE_A,
        )
    } else {
        (
            TX_BASE_OFFSET_B,
            TX_BASE_OFFSET_SYMBOLS_SIZE_B,
            TX_BASE_OFFSET_PARTITIONS_SIZE_B,
        )
    };
    let source_base = usize::try_from(i32_at(&bytes, source_base_at, "_txn source base")?)
        .map_err(|_| Error::new("_txn: negative source record offset"))?;
    let target_base = usize::try_from(i32_at(&bytes, target_base_at, "_txn target base")?)
        .map_err(|_| Error::new("_txn: negative target record offset"))?;
    let symbol_size = i32_at(&bytes, source_symbols_at, "_txn symbol section size")?;
    let partition_size = i32_at(&bytes, source_partitions_at, "_txn partition section size")?;
    if symbol_size < 0 || partition_size < 0 {
        return Err(Error::new("_txn: negative section size during rewrite"));
    }
    if i32_at(&bytes, target_symbols_at, "_txn target symbol section size")? != symbol_size
        || i32_at(
            &bytes,
            target_partitions_at,
            "_txn target partition section size",
        )? != partition_size
    {
        return Err(Error::new("_txn A/B section sizes disagree during rewrite"));
    }
    let record_size = TX_RECORD_FIXED_SIZE
        .checked_add(symbol_size as usize)
        .and_then(|size| size.checked_add(partition_size as usize))
        .ok_or_else(|| Error::new("_txn transaction record size overflow"))?;
    let source_end = source_base
        .checked_add(record_size)
        .ok_or_else(|| Error::new("_txn source record end overflow"))?;
    let target_end = target_base
        .checked_add(record_size)
        .ok_or_else(|| Error::new("_txn target record end overflow"))?;
    if source_end > bytes.len() || target_end > bytes.len() {
        return Err(Error::new(
            "_txn transaction record is truncated during rewrite",
        ));
    }
    let mut record = bytes[source_base..source_end].to_vec();
    write_i64(&mut record, TX_OFFSET_TXN, target_version)?;
    crate::txn::write_non_wal_lag(&mut record, target_version);

    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|error| Error::new(format!("cannot open {}: {error}", path.display())))?;
    file.seek(SeekFrom::Start(target_base as u64))
        .and_then(|_| file.write_all(&record))
        .and_then(|_| file.sync_all())
        .map_err(|error| {
            Error::new(format!(
                "cannot stage {} transaction: {error}",
                path.display()
            ))
        })?;
    file.seek(SeekFrom::Start(TX_BASE_OFFSET_VERSION as u64))
        .and_then(|_| file.write_all(&target_version.to_le_bytes()))
        .and_then(|_| file.sync_all())
        .map_err(|error| {
            Error::new(format!(
                "cannot publish {} transaction: {error}",
                path.display()
            ))
        })
}

fn updated_unpartitioned_txn(
    mut bytes: Vec<u8>,
    table: &Table,
    timestamp: i64,
    symbol_counts: &[i32],
) -> Result<Vec<u8>, Error> {
    let version = i64_at(&bytes, TX_BASE_OFFSET_VERSION, "_txn version")?;
    if version != table.txn.txn {
        return Err(Error::new("_txn changed while preparing append"));
    }
    let active_a = version & 1 == 0;
    let (
        active_base_at,
        active_symbols_at,
        active_partitions_at,
        inactive_base_at,
        inactive_symbols_at,
        inactive_partitions_at,
    ) = if active_a {
        (
            TX_BASE_OFFSET_A,
            TX_BASE_OFFSET_SYMBOLS_SIZE_A,
            TX_BASE_OFFSET_PARTITIONS_SIZE_A,
            TX_BASE_OFFSET_B,
            TX_BASE_OFFSET_SYMBOLS_SIZE_B,
            TX_BASE_OFFSET_PARTITIONS_SIZE_B,
        )
    } else {
        (
            TX_BASE_OFFSET_B,
            TX_BASE_OFFSET_SYMBOLS_SIZE_B,
            TX_BASE_OFFSET_PARTITIONS_SIZE_B,
            TX_BASE_OFFSET_A,
            TX_BASE_OFFSET_SYMBOLS_SIZE_A,
            TX_BASE_OFFSET_PARTITIONS_SIZE_A,
        )
    };
    let active_base = usize::try_from(i32_at(&bytes, active_base_at, "_txn active base")?)
        .map_err(|_| Error::new("_txn: negative active record offset"))?;
    let inactive_base = usize::try_from(i32_at(&bytes, inactive_base_at, "_txn inactive base")?)
        .map_err(|_| Error::new("_txn: negative inactive record offset"))?;
    let symbol_size = i32_at(&bytes, active_symbols_at, "_txn symbol section size")?;
    let partition_size = i32_at(&bytes, active_partitions_at, "_txn partition section size")?;
    let expected_symbol_count = i32::try_from(table.txn.symbol_counts.len())
        .map_err(|_| Error::new("_txn symbol column count does not fit i32"))?;
    if symbol_counts.len() != table.txn.symbol_counts.len() {
        return Err(Error::new("append changed the number of SYMBOL columns"));
    }
    let expected_symbol_size = table
        .txn
        .symbol_counts
        .len()
        .checked_mul(8)
        .ok_or_else(|| Error::new("_txn symbol section size overflow"))?;
    if symbol_size < 0
        || symbol_size as usize != expected_symbol_size
        || (partition_size != 0 && partition_size != 32)
    {
        return Err(Error::new(
            "append requires a valid symbol section and NONE-table partition section in _txn",
        ));
    }
    let record_size = TX_RECORD_FIXED_SIZE
        .checked_add(expected_symbol_size)
        .and_then(|size| size.checked_add(partition_size as usize))
        .ok_or_else(|| Error::new("_txn record size overflow"))?;
    let active_end = active_base
        .checked_add(record_size)
        .ok_or_else(|| Error::new("_txn active record size overflow"))?;
    let inactive_end = inactive_base
        .checked_add(record_size)
        .ok_or_else(|| Error::new("_txn inactive record size overflow"))?;
    if active_end > bytes.len() || inactive_end > bytes.len() {
        return Err(Error::new("_txn transaction record is truncated"));
    }

    let target_version = version
        .checked_add(1)
        .ok_or_else(|| Error::new("_txn transaction number overflow"))?;
    let mut record = bytes[active_base..active_end].to_vec();
    write_i64(&mut record, TX_OFFSET_TXN, target_version)?;
    crate::txn::write_non_wal_lag(&mut record, target_version);
    write_i64(
        &mut record,
        TX_OFFSET_TRANSIENT_ROW_COUNT,
        table
            .txn
            .transient_row_count
            .checked_add(1)
            .ok_or_else(|| Error::new("_txn transient row count overflow"))?,
    )?;
    write_i64(&mut record, TX_OFFSET_MAX_TIMESTAMP, timestamp)?;
    let partition_size_offset = TX_OFFSET_MAP_WRITER_COUNT + 4 + expected_symbol_size;
    if i32_at(&record, TX_OFFSET_MAP_WRITER_COUNT, "_txn map writer count")?
        != expected_symbol_count
        || i32_at(&record, partition_size_offset, "_txn partition size")? != partition_size
    {
        return Err(Error::new("append found an unexpected _txn record layout"));
    }
    for (index, count) in symbol_counts.iter().copied().enumerate() {
        if count < table.txn.symbol_counts[index] {
            return Err(Error::new("append cannot decrease a SYMBOL count"));
        }
        write_i32(
            &mut record,
            TX_OFFSET_MAP_WRITER_COUNT + 4 + index * 8,
            count,
        )?;
    }

    bytes[inactive_base..inactive_end].copy_from_slice(&record);
    write_i32(&mut bytes, inactive_symbols_at, symbol_size)?;
    write_i32(&mut bytes, inactive_partitions_at, partition_size)?;
    write_i64(&mut bytes, TX_BASE_OFFSET_VERSION, target_version)?;
    Ok(bytes)
}

/// Builds the partitioned `_txn` with both A/B records back to back.
fn updated_partitioned_txn(
    table: &Table,
    timestamp: i64,
    fixed_row_count: i64,
    transient_row_count: i64,
    partitions: &[PartitionRecord],
    symbol_counts: &[i32],
) -> Result<Vec<u8>, Error> {
    let version = table
        .txn
        .txn
        .checked_add(1)
        .ok_or_else(|| Error::new("_txn transaction number overflow"))?;
    let empty = table.txn.fixed_row_count == 0 && table.txn.transient_row_count == 0;
    let min_timestamp = if empty {
        timestamp
    } else {
        table.txn.min_timestamp
    };
    Ok(encode_txn(
        version,
        transient_row_count,
        fixed_row_count,
        min_timestamp,
        timestamp,
        symbol_counts,
        partitions,
    ))
}

/// Encodes a complete `_txn` file whose A and B records carry the same committed state.
fn encode_txn(
    version: i64,
    transient_row_count: i64,
    fixed_row_count: i64,
    min_timestamp: i64,
    max_timestamp: i64,
    symbol_counts: &[i32],
    partitions: &[PartitionRecord],
) -> Vec<u8> {
    let symbol_size = symbol_counts.len() * 8;
    let partition_size = partitions.len() * 32;
    let record_size = TX_RECORD_FIXED_SIZE + symbol_size + partition_size;
    let mut bytes = vec![0; (64 + 2 * record_size).max(4096)];
    let record_a = 64;
    let record_b = record_a + record_size;
    bytes[0..8].copy_from_slice(&version.to_le_bytes());
    bytes[8..12].copy_from_slice(&(record_a as i32).to_le_bytes());
    bytes[12..16].copy_from_slice(&(symbol_size as i32).to_le_bytes());
    bytes[16..20].copy_from_slice(&(partition_size as i32).to_le_bytes());
    bytes[32..36].copy_from_slice(&(record_b as i32).to_le_bytes());
    bytes[36..40].copy_from_slice(&(symbol_size as i32).to_le_bytes());
    bytes[40..44].copy_from_slice(&(partition_size as i32).to_le_bytes());
    for base in [record_a, record_b] {
        put_i64(&mut bytes, base, version);
        put_i64(&mut bytes, base + 8, transient_row_count);
        put_i64(&mut bytes, base + 16, fixed_row_count);
        put_i64(&mut bytes, base + 24, min_timestamp);
        put_i64(&mut bytes, base + 32, max_timestamp);
        crate::txn::write_non_wal_lag(&mut bytes[base..], version);
        put_i32(
            &mut bytes,
            base + TX_OFFSET_MAP_WRITER_COUNT,
            symbol_counts.len() as i32,
        );
        for (index, count) in symbol_counts.iter().copied().enumerate() {
            put_i32(
                &mut bytes,
                base + TX_OFFSET_MAP_WRITER_COUNT + 4 + index * 8,
                count,
            );
        }
        let partition_size_at = base + TX_OFFSET_MAP_WRITER_COUNT + 4 + symbol_size;
        put_i32(&mut bytes, partition_size_at, partition_size as i32);
        for (index, partition) in partitions.iter().enumerate() {
            let at = partition_size_at + 4 + index * 32;
            put_i64(&mut bytes, at, partition.timestamp);
            put_i64(&mut bytes, at + 8, partition.stored_row_count as i64);
            put_i64(&mut bytes, at + 16, partition.name_txn);
            put_i64(&mut bytes, at + 24, 0);
        }
    }
    bytes
}

fn put_i32(bytes: &mut [u8], offset: usize, value: i32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_i64(bytes: &mut [u8], offset: usize, value: i64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn encode_fixed_value(
    symbol_maps: &[Vec<String>],
    column: &ColumnMeta,
    value: &Scalar,
) -> Result<Vec<u8>, Error> {
    use qdb_types::*;
    let invalid = || {
        Error::new(format!(
            "append value does not match {} column `{}`",
            type_name(column.tag),
            column.name
        ))
    };
    let bytes = match (column.tag, value) {
        (TAG_BOOLEAN, Scalar::Boolean(value)) => vec![u8::from(*value)],
        (TAG_BOOLEAN, Scalar::Null) => vec![0],
        (TAG_BYTE, Scalar::Byte(value)) => value.to_le_bytes().to_vec(),
        (TAG_BYTE, Scalar::Null) => vec![0],
        (TAG_SHORT, Scalar::Short(value)) => value.to_le_bytes().to_vec(),
        (TAG_SHORT, Scalar::Null) => vec![0; 2],
        (TAG_CHAR, Scalar::Char(value)) => value.to_le_bytes().to_vec(),
        (TAG_CHAR, Scalar::Null) => vec![0; 2],
        (TAG_INT, Scalar::Int(value)) => value.to_le_bytes().to_vec(),
        (TAG_LONG, Scalar::Long(value)) => value.to_le_bytes().to_vec(),
        (TAG_SYMBOL, Scalar::Text(value)) => {
            let symbol_index = column
                .symbol_index
                .ok_or_else(|| Error::new("SYMBOL column has no map index"))?;
            let map = symbol_maps
                .get(symbol_index)
                .ok_or_else(|| Error::new("SYMBOL column map is missing"))?;
            let key = map
                .iter()
                .position(|symbol| symbol == value)
                .unwrap_or(map.len());
            i32::try_from(key)
                .map_err(|_| Error::new("SYMBOL key does not fit a signed 32-bit integer"))?
                .to_le_bytes()
                .to_vec()
        }
        (TAG_STRING, Scalar::Text(value)) => encode_string(value)?,
        (TAG_STRING, Scalar::Null) => (-1_i32).to_le_bytes().to_vec(),
        (TAG_LONG256, Scalar::Long256(words)) => {
            let mut bytes = Vec::with_capacity(32);
            for word in words {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
            bytes
        }
        (TAG_LONG256, Scalar::Null) => [LONG_NULL; 4]
            .into_iter()
            .flat_map(i64::to_le_bytes)
            .collect(),
        (TAG_VARCHAR, Scalar::Text(_) | Scalar::Null) => Vec::new(),
        (TAG_DATE, Scalar::Date(value)) => value.to_le_bytes().to_vec(),
        (TAG_TIMESTAMP, Scalar::Timestamp(value)) => value.to_le_bytes().to_vec(),
        (TAG_FLOAT, Scalar::Float(value)) => value.to_le_bytes().to_vec(),
        (TAG_DOUBLE, Scalar::Double(value)) => value.to_le_bytes().to_vec(),
        (TAG_INT, Scalar::Null) => INT_NULL.to_le_bytes().to_vec(),
        (TAG_SYMBOL, Scalar::Null) => INT_NULL.to_le_bytes().to_vec(),
        (TAG_LONG | TAG_DATE | TAG_TIMESTAMP, Scalar::Null) => LONG_NULL.to_le_bytes().to_vec(),
        (TAG_FLOAT, Scalar::Null) => f32::NAN.to_le_bytes().to_vec(),
        (TAG_DOUBLE, Scalar::Null) => f64::NAN.to_le_bytes().to_vec(),
        _ => return Err(invalid()),
    };
    Ok(bytes)
}

fn encode_string(value: &str) -> Result<Vec<u8>, Error> {
    let units = value.encode_utf16().collect::<Vec<_>>();
    let length = i32::try_from(units.len())
        .map_err(|_| Error::new("STRING value exceeds QuestDB's signed 32-bit character limit"))?;
    let capacity = units
        .len()
        .checked_mul(2)
        .and_then(|bytes| bytes.checked_add(4))
        .ok_or_else(|| Error::new("STRING encoded size overflow"))?;
    let mut bytes = Vec::with_capacity(capacity);
    bytes.extend_from_slice(&length.to_le_bytes());
    for unit in units {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    Ok(bytes)
}

fn i32_at(bytes: &[u8], offset: usize, label: &str) -> Result<i32, Error> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| Error::new(format!("{label}: offset overflow")))?;
    let value = bytes
        .get(offset..end)
        .ok_or_else(|| Error::new(format!("{label}: truncated _txn")))?;
    Ok(i32::from_le_bytes(value.try_into().unwrap()))
}

fn i64_at(bytes: &[u8], offset: usize, label: &str) -> Result<i64, Error> {
    let end = offset
        .checked_add(8)
        .ok_or_else(|| Error::new(format!("{label}: offset overflow")))?;
    let value = bytes
        .get(offset..end)
        .ok_or_else(|| Error::new(format!("{label}: truncated _txn")))?;
    Ok(i64::from_le_bytes(value.try_into().unwrap()))
}

fn write_i64(bytes: &mut [u8], offset: usize, value: i64) -> Result<(), Error> {
    let end = offset
        .checked_add(8)
        .ok_or_else(|| Error::new("_txn field offset overflow"))?;
    let target = bytes
        .get_mut(offset..end)
        .ok_or_else(|| Error::new("_txn transaction record is truncated"))?;
    target.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

fn write_i32(bytes: &mut [u8], offset: usize, value: i32) -> Result<(), Error> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| Error::new("_txn field offset overflow"))?;
    let target = bytes
        .get_mut(offset..end)
        .ok_or_else(|| Error::new("_txn transaction record is truncated"))?;
    target.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

struct WriterLock {
    _file: std::fs::File,
}

impl WriterLock {
    fn acquire(table_dir: &Path) -> Result<Self, Error> {
        let file = std::fs::File::open(table_dir)
            .map_err(|error| Error::new(format!("cannot open native table directory: {error}")))?;
        match file.try_lock_exclusive() {
            Ok(true) => {}
            Ok(false) => return Err(Error::new("cannot acquire Rust writer lock: table is busy")),
            Err(error) => {
                return Err(Error::new(format!(
                    "cannot acquire Rust writer lock: {error}"
                )))
            }
        }
        Ok(Self { _file: file })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/h1_write")
    }

    #[test]
    fn writer_lock_is_exclusive_and_released_when_handle_drops() {
        let root = scratch_copy("append_probe");
        let table_dir = root.join("db/append_probe");
        let first = WriterLock::acquire(&table_dir).unwrap();
        assert!(WriterLock::acquire(&table_dir).is_err());
        drop(first);
        WriterLock::acquire(&table_dir).unwrap();
        cleanup_or_keep(root);
    }

    #[test]
    fn database_lock_serializes_handles_without_creating_a_lock_file() {
        use std::sync::mpsc;
        use std::time::Duration;

        let root = scratch_copy("append_probe");
        let missing = root.join("missing");
        assert!(DatabaseLock::shared(&missing).is_err());
        assert!(!missing.exists());
        let shared = DatabaseLock::shared(&root).unwrap();
        assert!(DatabaseLock::try_exclusive(&root).unwrap().is_none());
        drop(shared);
        let lock = DatabaseLock::exclusive(&root).unwrap();
        assert!(!root.join(".qdb-rust-database.lock").exists());

        let other_root = root.clone();
        let (started_tx, started_rx) = mpsc::channel();
        let (acquired_tx, acquired_rx) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let _lock = DatabaseLock::exclusive(&other_root).unwrap();
            acquired_tx.send(()).unwrap();
        });
        started_rx.recv().unwrap();
        assert!(acquired_rx
            .recv_timeout(Duration::from_millis(100))
            .is_err());
        drop(lock);
        acquired_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        waiter.join().unwrap();
        assert!(!root.join(".qdb-rust-database.lock").exists());
        cleanup_or_keep(root);
    }

    #[test]
    fn native_commit_writes_lag_fields_at_questdb_offsets() {
        let root = scratch_copy("append_probe");
        let check = |name: &str, version: i64, checksum: i32| {
            let bytes = fs::read(root.join("db").join(name).join("_txn")).unwrap();
            let base =
                i32_at(&bytes, if version & 1 == 0 { 8 } else { 32 }, "base").unwrap() as usize;
            let record = &bytes[base..];
            assert_eq!(i64_at(record, 0, "txn").unwrap(), version);
            assert_eq!(i64_at(record, 80, "seqTxn").unwrap(), 0);
            assert_eq!(i32_at(record, 88, "lag checksum").unwrap(), checksum);
            assert_eq!(i64_at(record, 92, "lag counts").unwrap(), 0);
            assert_eq!(i64_at(record, 100, "lag min").unwrap(), i64::MAX);
            assert_eq!(i64_at(record, 108, "lag max").unwrap(), i64::MIN);
        };
        check("append_probe", 1, 28_599_359);
        append_fixed_row(
            &root,
            "append_probe",
            &[Scalar::Timestamp(1_577_836_802_000_000), Scalar::Long(30)],
        )
        .unwrap();
        check("append_probe", 2, 28_569_568);
        crate::create_table_with_layout(
            &root,
            "days",
            &[ColumnDefinition {
                name: "ts".into(),
                type_tag: qdb_types::TAG_TIMESTAMP,
            }],
            0,
            qdb_types::PARTITION_BY_DAY,
        )
        .unwrap();
        check("days", 0, 28_629_150);
        append_fixed_row(&root, "days", &[Scalar::Timestamp(1_577_836_802_000_000)]).unwrap();
        check("days", 1, 28_599_359);
        create_table(
            &root,
            "ids",
            &[ColumnDefinition {
                name: "id".into(),
                type_tag: qdb_types::TAG_LONG,
            }],
        )
        .unwrap();
        replace_table_rows(&root, "ids", &[vec![Scalar::Long(7)]]).unwrap();
        check("ids", 7, 28_420_613);
        cleanup_or_keep(root);
    }

    #[test]
    fn native_schema_rewrite_adds_a_column_and_preserves_table_identity() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-schema-rewrite-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        create_table(
            &root,
            "posts",
            &[
                ColumnDefinition {
                    name: "id".into(),
                    type_tag: qdb_types::TAG_LONG,
                },
                ColumnDefinition {
                    name: "title".into(),
                    type_tag: qdb_types::TAG_STRING,
                },
            ],
        )
        .unwrap();
        append_fixed_row(
            &root,
            "posts",
            &[Scalar::Long(7), Scalar::Text("native".into())],
        )
        .unwrap();
        let before = open_table(&root, "posts").unwrap();
        let definitions = vec![
            ColumnDefinition {
                name: "id".into(),
                type_tag: qdb_types::TAG_LONG,
            },
            ColumnDefinition {
                name: "title".into(),
                type_tag: qdb_types::TAG_STRING,
            },
            ColumnDefinition {
                name: "enabled".into(),
                type_tag: qdb_types::TAG_BOOLEAN,
            },
        ];
        replace_table_schema(
            &root,
            "posts",
            &definitions,
            &[vec![
                Scalar::Long(7),
                Scalar::Text("native".into()),
                Scalar::Boolean(false),
            ]],
        )
        .unwrap();

        let after = open_table(&root, "posts").unwrap();
        assert_eq!(after.meta.table_id, before.meta.table_id);
        assert!(after.txn.txn > before.txn.txn);
        assert_eq!(
            after.columns,
            vec![
                vec![Scalar::Long(7)],
                vec![Scalar::Text("native".into())],
                vec![Scalar::Boolean(false)],
            ]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn native_rewrite_recovery_rolls_back_or_finishes_directory_publish() {
        let root = scratch_copy("append_probe");
        let db = root.join("db");
        let target = db.join("append_probe");
        let old = db.join(".append_probe.qdb-old");
        let new = db.join(".append_probe.qdb-new");

        fs::rename(&target, &old).unwrap();
        fs::create_dir(&new).unwrap();
        let rolled_back = open_table(&root, "append_probe").unwrap();
        assert_eq!(rolled_back.row_count(), 2);
        assert!(!old.exists());
        assert!(!new.exists());

        fs::create_dir(&old).unwrap();
        let committed = open_table(&root, "append_probe").unwrap();
        assert_eq!(committed.row_count(), 2);
        assert!(!old.exists());
        cleanup_or_keep(root);
    }

    #[test]
    fn database_publish_recovery_restores_old_or_finishes_commit() {
        let stage_new_database = |root: &Path| {
            let temporary = root.join("staged-test-root");
            let new = root.join(".qdb-rust-db-new");
            fs::create_dir(&temporary).unwrap();
            fs::create_dir(temporary.join("db")).unwrap();
            copy_tree(&root.join("db"), &temporary.join("db"));
            append_fixed_row(
                &temporary,
                "append_probe",
                &[Scalar::Timestamp(1_577_836_805_000_000), Scalar::Long(50)],
            )
            .unwrap();
            fs::rename(temporary.join("db"), &new).unwrap();
            fs::remove_dir(temporary).unwrap();
            new
        };

        // A staged replacement without the old directory rename is discarded.
        let root = scratch_copy("append_probe");
        let new = stage_new_database(&root);
        recover_database_rewrite(&root).unwrap();
        let table = open_table(&root, "append_probe").unwrap();
        assert_eq!(table.row_count(), 2);
        assert!(!new.exists());
        cleanup_or_keep(root);

        // A crash after preserving the old database but before publishing the new one rolls back.
        let root = scratch_copy("append_probe");
        let database = root.join("db");
        let old = root.join(".qdb-rust-db-old");
        let new = stage_new_database(&root);
        fs::rename(&database, &old).unwrap();
        recover_database_rewrite(&root).unwrap();
        let table = open_table(&root, "append_probe").unwrap();
        assert_eq!(table.row_count(), 2);
        assert!(!old.exists());
        assert!(!new.exists());
        cleanup_or_keep(root);

        // A crash after publishing the new database but before deleting old finishes commit.
        let root = scratch_copy("append_probe");
        let database = root.join("db");
        let old = root.join(".qdb-rust-db-old");
        let new = stage_new_database(&root);
        fs::rename(&database, &old).unwrap();
        fs::rename(&new, &database).unwrap();
        recover_database_rewrite(&root).unwrap();
        let table = open_table(&root, "append_probe").unwrap();
        assert_eq!(table.row_count(), 3);
        assert_eq!(table.columns[1][2], Scalar::Long(50));
        assert!(!old.exists());
        cleanup_or_keep(root);
    }

    fn scratch_copy(table_name: &str) -> PathBuf {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let target = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-append-{id}"));
        fs::create_dir_all(&target).unwrap();
        fs::create_dir_all(target.join("db")).unwrap();
        let target_table = target.join("db").join(table_name);
        fs::create_dir_all(&target_table).unwrap();
        copy_tree(&fixture_root().join("db").join(table_name), &target_table);
        target
    }

    fn copy_tree(source: &Path, target: &Path) {
        for entry in fs::read_dir(source).unwrap() {
            let entry = entry.unwrap();
            let destination = target.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                fs::create_dir_all(&destination).unwrap();
                copy_tree(&entry.path(), &destination);
            } else {
                fs::copy(entry.path(), destination).unwrap();
            }
        }
    }

    #[test]
    fn appends_fixed_width_row_and_reopens_the_committed_transaction() {
        let root = scratch_copy("append_probe");
        for second in [2_i64, 3] {
            append_fixed_row(
                &root,
                "append_probe",
                &[
                    Scalar::Timestamp(1_577_836_800_000_000 + second * 1_000_000),
                    Scalar::Long(10 + second * 10),
                ],
            )
            .unwrap();
        }
        let table = open_table(&root, "append_probe").unwrap();
        assert_eq!(table.txn.txn, 3);
        assert_eq!(table.row_count(), 4);
        assert_eq!(
            table.columns[1],
            vec![
                Scalar::Long(10),
                Scalar::Long(20),
                Scalar::Long(30),
                Scalar::Long(40)
            ]
        );
        cleanup_or_keep(root);
    }

    #[test]
    fn appends_native_null_sentinels_for_supported_fixed_width_types() {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-null-sentinels-{id}"));
        let columns = [
            ("flag", qdb_types::TAG_BOOLEAN),
            ("tiny", qdb_types::TAG_BYTE),
            ("small", qdb_types::TAG_SHORT),
            ("letter", qdb_types::TAG_CHAR),
            ("number", qdb_types::TAG_INT),
            ("wide", qdb_types::TAG_LONG),
            ("day", qdb_types::TAG_DATE),
            ("instant", qdb_types::TAG_TIMESTAMP),
            ("ratio", qdb_types::TAG_FLOAT),
            ("amount", qdb_types::TAG_DOUBLE),
        ]
        .into_iter()
        .map(|(name, type_tag)| ColumnDefinition {
            name: name.into(),
            type_tag,
        })
        .collect::<Vec<_>>();
        create_table(&root, "nulls", &columns).unwrap();
        append_fixed_row(&root, "nulls", &vec![Scalar::Null; columns.len()]).unwrap();
        let table = open_table(&root, "nulls").unwrap();
        assert_eq!(
            table.columns,
            vec![
                vec![Scalar::Boolean(false)],
                vec![Scalar::Byte(0)],
                vec![Scalar::Short(0)],
                vec![Scalar::Char(0)],
                vec![Scalar::Null],
                vec![Scalar::Null],
                vec![Scalar::Null],
                vec![Scalar::Null],
                vec![Scalar::Null],
                vec![Scalar::Null],
            ]
        );
        cleanup_or_keep(root);
    }

    #[test]
    fn rejects_out_of_order_rows_without_publishing_a_transaction() {
        let root = scratch_copy("append_probe");
        let before = fs::read(root.join("db/append_probe/_txn")).unwrap();
        let error = append_fixed_row(
            &root,
            "append_probe",
            &[Scalar::Timestamp(1_577_836_800_000_000), Scalar::Long(30)],
        )
        .unwrap_err();
        assert!(error.message.contains("out of order"));
        assert_eq!(fs::read(root.join("db/append_probe/_txn")).unwrap(), before);
        cleanup_or_keep(root);
    }

    #[test]
    fn interrupted_append_restores_torn_committed_pages_before_decoding() {
        for name in ["append_probe", "string_probe", "varchar_probe", "tag_probe"] {
            let root = scratch_copy(name);
            let dir = root.join("db").join(name);
            let before = open_table(&root, name).unwrap();
            let mut row = vec![Scalar::Timestamp(1_577_836_802_000_000)];
            let files: &[&str] = match name {
                "append_probe" => {
                    row.push(Scalar::Long(30));
                    &["default/ts.d", "default/value.d"]
                }
                "tag_probe" => {
                    row.extend([Scalar::Text("alpha".into()), Scalar::Long(30)]);
                    &["site.o", "site.c", "site.k", "site.v", "default/site.d"]
                }
                _ => {
                    row.push(Scalar::Text("payload outside the inline area".into()));
                    &["default/text.i", "default/text.d"]
                }
            };
            let original = files
                .iter()
                .map(|file| fs::read(dir.join(file)).unwrap())
                .collect::<Vec<_>>();
            let error = append_fixed_row_with_hook(&root, name, &row, |stage| {
                if stage == AppendStage::TransactionPrepared {
                    return Err(Error::new("cut"));
                }
                Ok(())
            })
            .unwrap_err();
            assert_eq!(error.message, "cut");
            // Model a torn shared block, including bytes belonging to earlier rows.
            for file in files {
                write_at(&dir.join(file), 0, &[0xff; 64]).unwrap();
            }
            for _ in 0..2 {
                let recovered = open_table(&root, name).unwrap();
                assert_eq!(recovered.txn, before.txn);
                assert_eq!(recovered.columns, before.columns);
                assert_eq!(recovered.symbol_maps, before.symbol_maps);
            }
            for (file, bytes) in files.iter().zip(original) {
                assert_eq!(fs::read(dir.join(file)).unwrap(), bytes, "{file}");
            }
            append_fixed_row(&root, name, &row).unwrap();
            let retried = open_table(&root, name).unwrap();
            assert_eq!(retried.txn.txn, before.txn.txn + 1);
            assert_eq!(retried.row_count(), before.row_count() + 1);
            for (column, expected) in retried.columns.iter().zip(&row) {
                assert_eq!(column.last(), Some(expected));
            }
            cleanup_or_keep(root);
        }
    }

    #[test]
    fn append_recovery_survives_process_kill_at_persistence_boundaries() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        const ROOT: &str = "QDB_TEST_APPEND_ROOT";
        const POINT: &str = "QDB_TEST_APPEND_POINT";
        let row = [
            Scalar::Timestamp(1_577_836_802_000_000),
            Scalar::Text("alpha".into()),
            Scalar::Long(30),
        ];
        if let Some(root) = std::env::var_os(ROOT) {
            let point = std::env::var(POINT).unwrap();
            append_fixed_row_with_hook(Path::new(&root), "tag_probe", &row, |stage| {
                if format!("{stage:?}") == point {
                    println!("\nREADY");
                    std::io::stdout().flush().unwrap();
                    std::thread::sleep(std::time::Duration::from_secs(10));
                    panic!("parent did not kill writer");
                }
                Ok(())
            })
            .unwrap();
            panic!("unreached stage {point}");
        }

        use AppendStage::*;
        for (stage, published) in [
            (IntentPrepared, false),
            (IntentPublished, false),
            (SymbolChars, false),
            (SymbolOffsets, false),
            (SymbolIndexValues, false),
            (SymbolIndexHeader, false),
            (SymbolIndexEntry, false),
            (ColumnData, false),
            (Columns, false),
            (TransactionPrepared, false),
            (TransactionRenamed, false),
            (TransactionRenamed, true),
            (Transaction, true),
        ] {
            let root = scratch_copy("tag_probe");
            let dir = root.join("db/tag_probe");
            let txn = fs::read(dir.join("_txn")).unwrap();
            let before = open_table(&root, "tag_probe").unwrap();
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "writer::tests::append_recovery_survives_process_kill_at_persistence_boundaries", "--nocapture"])
                .env(ROOT, &root)
                .env(POINT, format!("{stage:?}"))
                .stdout(Stdio::piped())
                .spawn().unwrap();
            let ready = BufReader::new(child.stdout.take().unwrap())
                .lines()
                .any(|line| line.unwrap() == "READY");
            if ready {
                child.kill().unwrap();
            }
            let status = child.wait().unwrap();
            assert!(ready && !status.success(), "{stage:?}: {status}");
            if stage == TransactionRenamed && !published {
                // A power loss before fsync(dir) can lose the last rename.
                write_synced(&dir.join("_txn"), &txn).unwrap();
            }
            for _ in 0..2 {
                crate::recover_data_directory(&root).unwrap();
                assert!(!dir.join(APPEND_INTENT_FILE).exists(), "{stage:?}");
                assert!(!dir.join(APPEND_TXN_TEMPORARY).exists());
                assert!(!dir.join(".qdb-rust-append-intent.tmp").exists());
                let table = open_table(&root, "tag_probe").unwrap();
                assert_eq!(
                    table.row_count(),
                    before.row_count() + usize::from(published)
                );
                if !published {
                    assert_eq!(table.columns, before.columns);
                    assert_eq!(table.symbol_maps, before.symbol_maps);
                }
            }
            if !published {
                append_fixed_row(&root, "tag_probe", &row).unwrap();
            }
            let table = open_table(&root, "tag_probe").unwrap();
            assert_eq!(table.txn.txn, before.txn.txn + 1);
            assert_eq!(table.txn.symbol_counts, [3]);
            assert_eq!(table.columns[1].last(), Some(&row[1]));
            assert_eq!(table.columns[2].last(), Some(&row[2]));
            cleanup_or_keep(root);
        }
    }

    #[test]
    fn corrupt_or_stale_undo_never_overwrites_a_table() {
        let root = scratch_copy("append_probe");
        let dir = root.join("db/append_probe");
        let row = [Scalar::Timestamp(1_577_836_802_000_000), Scalar::Long(30)];
        append_fixed_row_with_hook(&root, "append_probe", &row, |stage| {
            if stage == AppendStage::Columns {
                return Err(Error::new("cut"));
            }
            Ok(())
        })
        .unwrap_err();
        let intent = dir.join(APPEND_INTENT_FILE);
        let valid = fs::read(&intent).unwrap();
        let data = dir.join("default/value.d");
        let pending = fs::read(&data).unwrap();
        let mut corrupt = valid.clone();
        corrupt[50] ^= 1;
        for invalid in [&corrupt[..], &valid[..8], &valid[..valid.len() - 1]] {
            fs::write(&intent, invalid).unwrap();
            assert!(open_table(&root, "append_probe").is_err());
            assert!(append_fixed_row(&root, "append_probe", &row).is_err());
            assert_eq!(fs::read(&data).unwrap(), pending);
            assert_eq!(fs::read(&intent).unwrap(), invalid);
        }
        fs::write(&intent, &valid).unwrap();
        append_fixed_row(&root, "append_probe", &row).unwrap();
        append_fixed_row(&root, "append_probe", &row).unwrap();
        let committed = fs::read(&data).unwrap();
        fs::write(&intent, valid).unwrap();
        assert!(open_table(&root, "append_probe").is_err());
        assert_eq!(fs::read(&data).unwrap(), committed);
        cleanup_or_keep(root);
    }

    #[test]
    fn restores_symbol_indexes_after_interrupted_append() {
        for stage_to_fail in [
            AppendStage::SymbolChars,
            AppendStage::SymbolOffsets,
            AppendStage::SymbolIndexValues,
            AppendStage::SymbolIndexEntry,
            AppendStage::SymbolIndexHeader,
        ] {
            let root = scratch_copy("tag_probe");
            let table_dir = root.join("db/tag_probe");
            let before = open_table(&root, "tag_probe").unwrap();
            let before_txn = fs::read(table_dir.join("_txn")).unwrap();
            let index_files = ["site.k", "site.v"].map(|file| table_dir.join(file));
            let before_indexes = index_files.each_ref().map(|path| fs::read(path).unwrap());
            let error = append_fixed_row_with_hook(
                &root,
                "tag_probe",
                &[
                    Scalar::Timestamp(1_577_836_802_000_000),
                    Scalar::Text("alpha".into()),
                    Scalar::Long(30),
                ],
                |stage| {
                    if stage == stage_to_fail {
                        Err(Error::new("injected interruption"))
                    } else {
                        Ok(())
                    }
                },
            )
            .unwrap_err();
            assert!(error.message.contains("injected interruption"));

            assert_eq!(
                fs::read(root.join("db/tag_probe/_txn")).unwrap(),
                before_txn
            );
            assert!(table_dir.join(APPEND_INTENT_FILE).exists());
            let recovered = open_table(&root, "tag_probe").unwrap();
            assert_eq!(recovered.columns, before.columns);
            assert_eq!(recovered.symbol_maps, before.symbol_maps);
            assert_eq!(
                index_files.each_ref().map(|path| fs::read(path).unwrap()),
                before_indexes
            );
            assert!(!table_dir.join(APPEND_INTENT_FILE).exists());

            append_fixed_row(
                &root,
                "tag_probe",
                &[
                    Scalar::Timestamp(1_577_836_802_000_000),
                    Scalar::Text("beta".into()),
                    Scalar::Long(40),
                ],
            )
            .unwrap();
            let retried = open_table(&root, "tag_probe").unwrap();
            assert_eq!(retried.symbol_maps[0].last(), Some(&"beta".to_string()));
            assert_eq!(retried.row_count(), before.row_count() + 1);
            cleanup_or_keep(root);
        }
    }

    #[test]
    fn legacy_symbol_intent_without_an_index_backup_stays_blocked() {
        let root = scratch_copy("tag_probe");
        let before = open_table(&root, "tag_probe").unwrap();
        let table_dir = root.join("db/tag_probe");
        fs::write(
            table_dir.join(APPEND_INTENT_FILE),
            before.txn.txn.to_le_bytes(),
        )
        .unwrap();

        assert!(open_table(&root, "tag_probe")
            .unwrap_err()
            .message
            .contains("interrupted before _txn publication"));
        assert!(table_dir.join(APPEND_INTENT_FILE).exists());
        cleanup_or_keep(root);
    }

    #[test]
    fn committed_append_is_not_reported_as_failed_when_cleanup_must_retry() {
        let root = scratch_copy("append_probe");
        let dir = root.join("db/append_probe");
        let temporary = dir.join(APPEND_TXN_TEMPORARY);
        let row = [Scalar::Timestamp(1_577_836_802_000_000), Scalar::Long(30)];
        append_fixed_row_with_hook(&root, "append_probe", &row, |stage| {
            if stage == AppendStage::Transaction {
                // Force the first unlink to fail after durable publication.
                fs::create_dir(&temporary).unwrap();
            }
            Ok(())
        })
        .unwrap();
        assert!(dir.join(APPEND_INTENT_FILE).exists());
        fs::remove_dir(&temporary).unwrap();
        for _ in 0..2 {
            let table = open_table(&root, "append_probe").unwrap();
            assert_eq!(table.row_count(), 3);
            assert_eq!(table.columns[1][2], row[1]);
            assert!(!dir.join(APPEND_INTENT_FILE).exists());
        }
        cleanup_or_keep(root);
    }

    #[test]
    fn repeated_recovery_restores_multi_block_payload_and_offsets_in_a_partition() {
        let root = scratch_copy("append_probe");
        let name = "messages";
        let ts = Scalar::Timestamp(1_577_836_802_000_000);
        crate::create_table_with_rows(
            &root,
            name,
            &[
                ColumnDefinition {
                    name: "ts".into(),
                    type_tag: qdb_types::TAG_TIMESTAMP,
                },
                ColumnDefinition {
                    name: "message".into(),
                    type_tag: qdb_types::TAG_STRING,
                },
            ],
            0,
            qdb_types::PARTITION_BY_DAY,
            &[vec![ts.clone(), Scalar::Text("x".repeat(3000))]],
        )
        .unwrap();
        let dir = root.join("db/messages");
        let partition = dir.join("2020-01-01");
        let payload = partition.join("message.d");
        let offsets = partition.join("message.i");
        let before = open_table(&root, name).unwrap();
        let original = fs::read(&payload).unwrap();
        let index = fs::read(&offsets).unwrap();
        let row = [ts, Scalar::Text("🛰".repeat(5000))];
        let error = append_fixed_row_with_hook(&root, name, &row, |stage| {
            if stage == AppendStage::ColumnIndex {
                return Err(Error::new("cut"));
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error.message, "cut");
        assert!(fs::metadata(&payload).unwrap().len() > original.len() as u64);
        let intent = fs::read(dir.join(APPEND_INTENT_FILE)).unwrap();
        // A second interruption after restoring one file and only part of the next.
        write_synced(&payload, &original).unwrap();
        write_at(&offsets, 8, &[0xff; 4]).unwrap();
        undo::recover(&dir, &intent).unwrap();
        assert!(dir.join(APPEND_INTENT_FILE).exists());
        assert_eq!(open_table(&root, name).unwrap().columns, before.columns);
        assert_eq!(fs::read(payload).unwrap(), original);
        assert_eq!(fs::read(offsets).unwrap(), index);
        append_fixed_row(&root, name, &row).unwrap();
        let table = open_table(&root, name).unwrap();
        assert_eq!(
            table.columns[1],
            [before.columns[1][0].clone(), row[1].clone()]
        );
        cleanup_or_keep(root);
    }

    #[test]
    fn clears_intent_after_published_append_when_cleanup_was_interrupted() {
        let root = scratch_copy("append_probe");
        let error = append_fixed_row_with_hook(
            &root,
            "append_probe",
            &[Scalar::Timestamp(1_577_836_802_000_000), Scalar::Long(30)],
            |stage| match stage {
                AppendStage::Transaction => Err(Error::new("injected interruption")),
                _ => Ok(()),
            },
        )
        .unwrap_err();
        assert!(error.message.contains("injected interruption"));
        assert_eq!(open_table(&root, "append_probe").unwrap().row_count(), 3);

        append_fixed_row(
            &root,
            "append_probe",
            &[Scalar::Timestamp(1_577_836_803_000_000), Scalar::Long(40)],
        )
        .unwrap();
        let table = open_table(&root, "append_probe").unwrap();
        assert_eq!(table.row_count(), 4);
        assert!(!root
            .join("db/append_probe")
            .join(APPEND_INTENT_FILE)
            .exists());
        cleanup_or_keep(root);
    }

    #[test]
    fn retries_unpartitioned_append_after_interruption_before_txn() {
        for boundary in [AppendStage::Columns, AppendStage::TransactionPrepared] {
            let root = scratch_copy("append_probe");
            let table_dir = root.join("db/append_probe");
            let before_txn = fs::read(table_dir.join("_txn")).unwrap();
            let error = append_fixed_row_with_hook(
                &root,
                "append_probe",
                &[Scalar::Timestamp(1_577_836_802_000_000), Scalar::Long(30)],
                |stage| {
                    if stage == boundary {
                        Err(Error::new("injected interruption"))
                    } else {
                        Ok(())
                    }
                },
            )
            .unwrap_err();
            assert!(error.message.contains("injected interruption"));
            assert_eq!(fs::read(table_dir.join("_txn")).unwrap(), before_txn);
            assert!(table_dir.join(APPEND_INTENT_FILE).exists());
            assert_eq!(
                table_dir.join(APPEND_TXN_TEMPORARY).exists(),
                boundary == AppendStage::TransactionPrepared
            );
            let committed = open_table(&root, "append_probe").unwrap();
            assert_eq!(committed.row_count(), 2);
            assert!(!table_dir.join(APPEND_INTENT_FILE).exists());
            assert!(!table_dir.join(APPEND_TXN_TEMPORARY).exists());
            append_fixed_row(
                &root,
                "append_probe",
                &[Scalar::Timestamp(1_577_836_803_000_000), Scalar::Long(40)],
            )
            .unwrap();
            let retried = open_table(&root, "append_probe").unwrap();
            assert_eq!(retried.txn.txn, committed.txn.txn + 1);
            assert_eq!(retried.row_count(), 3);
            assert_eq!(&retried.columns[1][..2], &committed.columns[1]);
            assert_eq!(retried.columns[1][2], Scalar::Long(40));
            cleanup_or_keep(root);
        }
    }

    #[test]
    fn retries_text_append_from_committed_offsets_without_racing_active_writer() {
        for name in ["string_probe", "varchar_probe"] {
            let root = scratch_copy(name);
            let table_dir = root.join("db").join(name);
            let ts = 1_577_836_801_000_000;
            let error = append_fixed_row_with_hook(
                &root,
                name,
                &[
                    Scalar::Timestamp(ts),
                    Scalar::Text("payload from abandoned row 🛰️".into()),
                ],
                |stage| {
                    if let AppendStage::Columns = stage {
                        assert!(open_table(&root, name)
                            .unwrap_err()
                            .message
                            .contains("table is busy"));
                        assert!(table_dir.join(APPEND_INTENT_FILE).exists());
                        return Err(Error::new("injected interruption"));
                    }
                    Ok(())
                },
            )
            .unwrap_err();
            assert!(error.message.contains("injected interruption"));

            append_fixed_row(
                &root,
                name,
                &[Scalar::Timestamp(ts), Scalar::Text("é".into())],
            )
            .unwrap();
            append_fixed_row(
                &root,
                name,
                &[
                    Scalar::Timestamp(ts + 1),
                    Scalar::Text("new long payload".into()),
                ],
            )
            .unwrap();
            let recovered = open_table(&root, name).unwrap();
            assert_eq!(
                recovered.columns[1],
                [
                    Scalar::Text("seed".into()),
                    Scalar::Text("é".into()),
                    Scalar::Text("new long payload".into()),
                ],
            );
            assert!(!table_dir.join(APPEND_INTENT_FILE).exists());
            cleanup_or_keep(root);
        }
    }

    #[test]
    fn retries_append_across_a_partition_boundary() {
        let root = scratch_copy("append_probe");
        let days = "days";
        crate::create_table_with_layout(
            &root,
            days,
            &[
                ColumnDefinition {
                    name: "ts".into(),
                    type_tag: qdb_types::TAG_TIMESTAMP,
                },
                ColumnDefinition {
                    name: "note".into(),
                    type_tag: qdb_types::TAG_STRING,
                },
            ],
            0,
            qdb_types::PARTITION_BY_DAY,
        )
        .unwrap();
        let day_one = 1_577_836_800_000_000;
        let day_two = day_one + 86_400_000_000;
        append_fixed_row(
            &root,
            days,
            &[Scalar::Timestamp(day_one), Scalar::Text("one".into())],
        )
        .unwrap();
        let failure = append_fixed_row_with_hook(
            &root,
            days,
            &[
                Scalar::Timestamp(day_two),
                Scalar::Text("prepared partition".into()),
            ],
            |stage| match stage {
                AppendStage::PartitionPrepared => {
                    Err(Error::new("injected partition interruption"))
                }
                _ => Ok(()),
            },
        )
        .unwrap_err();
        assert!(failure.message.contains("injected partition interruption"));
        let table_dir = root.join("db").join(days);
        assert!(!table_dir.join("2020-01-02").exists());
        assert_eq!(open_table(&root, days).unwrap().txn.partitions.len(), 1);
        // Model a stopped process before all staged column files were created.
        fs::remove_file(table_dir.join(".qdb-rust-partition-stage/note.i")).unwrap();
        let failure = append_fixed_row_with_hook(
            &root,
            days,
            &[
                Scalar::Timestamp(day_two),
                Scalar::Text("abandoned payload".into()),
            ],
            |stage| match stage {
                AppendStage::Columns => Err(Error::new("injected interruption")),
                _ => Ok(()),
            },
        )
        .unwrap_err();
        assert!(failure.message.contains("injected interruption"));
        let committed = open_table(&root, days).unwrap();
        assert_eq!(committed.txn.partitions.len(), 1);
        assert_eq!(committed.columns[1], [Scalar::Text("one".into())]);
        append_fixed_row(
            &root,
            days,
            &[Scalar::Timestamp(day_two), Scalar::Text("two".into())],
        )
        .unwrap();
        let finished = open_table(&root, days).unwrap();
        assert_eq!(finished.txn.partitions.len(), 2);
        assert_eq!(finished.txn.txn, committed.txn.txn + 1);
        assert_eq!(
            finished.columns[1],
            [Scalar::Text("one".into()), Scalar::Text("two".into())]
        );
        cleanup_or_keep(root);
    }

    fn cleanup_or_keep(root: PathBuf) {
        if std::env::var_os("QDB_APPEND_KEEP").is_some() {
            eprintln!("kept append fixture at {}", root.display());
        } else {
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn appends_new_symbol_keys_to_map_hash_index_and_txn() {
        let root = scratch_copy("tag_probe");
        append_fixed_row(
            &root,
            "tag_probe",
            &[
                Scalar::Timestamp(1_577_836_802_000_000),
                Scalar::Text("north".into()),
                Scalar::Long(30),
            ],
        )
        .unwrap();
        append_fixed_row(
            &root,
            "tag_probe",
            &[
                Scalar::Timestamp(1_577_836_803_000_000),
                Scalar::Text("west".into()),
                Scalar::Long(40),
            ],
        )
        .unwrap();
        append_fixed_row(
            &root,
            "tag_probe",
            &[
                Scalar::Timestamp(1_577_836_804_000_000),
                Scalar::Text("west bay".into()),
                Scalar::Long(50),
            ],
        )
        .unwrap();
        // These values share the same bounded hash bucket as `north` and exercise
        // both a second posting in one block and the next linked value block.
        for (second, symbol) in [(5_i64, "s217"), (6, "s338"), (7, "alpha")] {
            append_fixed_row(
                &root,
                "tag_probe",
                &[
                    Scalar::Timestamp(1_577_836_800_000_000 + second * 1_000_000),
                    Scalar::Text(symbol.into()),
                    Scalar::Long(second * 10),
                ],
            )
            .unwrap();
        }
        let table = open_table(&root, "tag_probe").unwrap();
        assert_eq!(table.row_count(), 8);
        assert_eq!(table.txn.symbol_counts, vec![7]);
        assert_eq!(
            table.columns[1],
            vec![
                Scalar::Text("north".into()),
                Scalar::Text("south".into()),
                Scalar::Text("north".into()),
                Scalar::Text("west".into()),
                Scalar::Text("west bay".into()),
                Scalar::Text("s217".into()),
                Scalar::Text("s338".into()),
                Scalar::Text("alpha".into())
            ]
        );
        cleanup_or_keep(root);
    }

    #[test]
    fn appends_string_payloads_and_offsets_before_publishing_rows() {
        let root = scratch_copy("string_probe");
        for (second, text) in [
            (1_i64, Scalar::Text("café 🛰️".into())),
            (2, Scalar::Text(String::new())),
            (3, Scalar::Null),
        ] {
            append_fixed_row(
                &root,
                "string_probe",
                &[
                    Scalar::Timestamp(1_577_836_800_000_000 + second * 1_000_000),
                    text,
                ],
            )
            .unwrap();
        }
        let table = open_table(&root, "string_probe").unwrap();
        assert_eq!(table.row_count(), 4);
        assert_eq!(
            table.columns[1],
            vec![
                Scalar::Text("seed".into()),
                Scalar::Text("café 🛰️".into()),
                Scalar::Text(String::new()),
                Scalar::Null,
            ]
        );
        cleanup_or_keep(root);
    }

    #[test]
    fn appends_varchar_inline_and_data_rows_with_null_and_unicode() {
        let root = scratch_copy("varchar_probe");
        for (second, text) in [
            (1_i64, Scalar::Text("123456789".into())),
            (2, Scalar::Text("1234567890".into())),
            (3, Scalar::Text("café 🛰️".into())),
            (4, Scalar::Text(String::new())),
            (5, Scalar::Null),
        ] {
            append_fixed_row(
                &root,
                "varchar_probe",
                &[
                    Scalar::Timestamp(1_577_836_800_000_000 + second * 1_000_000),
                    text,
                ],
            )
            .unwrap();
        }
        let table = open_table(&root, "varchar_probe").unwrap();
        assert_eq!(table.row_count(), 6);
        assert_eq!(
            table.columns[1],
            vec![
                Scalar::Text("seed".into()),
                Scalar::Text("123456789".into()),
                Scalar::Text("1234567890".into()),
                Scalar::Text("café 🛰️".into()),
                Scalar::Text(String::new()),
                Scalar::Null,
            ]
        );
        cleanup_or_keep(root);
    }
}
