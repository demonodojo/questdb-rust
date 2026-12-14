//! Before-images of the native file blocks touched by one append. The intent
//! is private to the Rust writer. Only the atomic replacement of _txn commits.
//! Paths are derived from _meta and the partition calendar, never from disk
//! strings supplied by the intent.
use super::{read_file_at, write_at, AppendStage};
use crate::{meta::parse_meta, txn::parse_txn, TableMeta};
use qdb_types::{partition_dir_name, Error, PARTITION_BY_NONE, TAG_STRING, TAG_VARCHAR};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const BLOCK: usize = 4096;
// Negative as an i64, so even a truncated header cannot be a legacy version.
pub(super) const MAGIC: &[u8; 8] = b"QDBUNDO\x81";

struct Change {
    path: PathBuf,
    offset: usize,
    bytes: Vec<u8>,
    stage: AppendStage,
}

#[derive(Default)]
pub(super) struct AppendPlan(Vec<Change>);

impl AppendPlan {
    pub(super) fn push(&mut self, path: &Path, offset: usize, bytes: &[u8], stage: AppendStage) {
        self.0.push(Change {
            path: path.into(),
            offset,
            bytes: bytes.to_vec(),
            stage,
        });
    }

    pub(super) fn apply(
        self,
        after_stage: &mut impl FnMut(AppendStage) -> Result<(), Error>,
    ) -> Result<(), Error> {
        for change in self.0 {
            write_at(&change.path, change.offset, &change.bytes)?;
            after_stage(change.stage)?;
        }
        Ok(())
    }

    pub(super) fn intent(
        &self,
        dir: &Path,
        meta: &TableMeta,
        timestamp: i64,
        next_txn: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let files = native_files(dir, meta, timestamp)?;
        let mut pages = BTreeMap::<usize, BTreeSet<usize>>::new();
        for change in &self.0 {
            let file = files.binary_search(&change.path).map_err(|_| invalid())?;
            let end = change
                .offset
                .checked_add(change.bytes.len())
                .ok_or_else(invalid)?;
            pages
                .entry(file)
                .or_default()
                .extend(change.offset / BLOCK..end.div_ceil(BLOCK));
        }

        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&timestamp.to_le_bytes());
        bytes.extend_from_slice(&checksum(&read(dir, "_meta")?).to_le_bytes());
        bytes.extend_from_slice(&checksum(&read(dir, "_txn")?).to_le_bytes());
        bytes.extend_from_slice(&checksum(next_txn).to_le_bytes());
        bytes.extend_from_slice(&parse_txn(next_txn)?.txn.to_le_bytes());
        for (index, blocks) in pages {
            let path = &files[index];
            let length = file_length(path)?;
            bytes.extend_from_slice(&(index as u64).to_le_bytes());
            bytes.extend_from_slice(&(length as u64).to_le_bytes());
            // Blocks beyond EOF need only a truncation. For a partial last
            // block save exactly the bytes that existed before this append.
            let blocks = blocks.range(..length.div_ceil(BLOCK));
            bytes.extend_from_slice(&(blocks.clone().count() as u64).to_le_bytes());
            for block in blocks {
                let at = block * BLOCK;
                bytes.extend_from_slice(&(at as u64).to_le_bytes());
                bytes.extend_from_slice(&read_file_at(path, at, BLOCK.min(length - at))?);
            }
        }
        bytes.extend_from_slice(&checksum(&bytes).to_le_bytes());
        Ok(bytes)
    }
}

fn native_files(dir: &Path, meta: &TableMeta, timestamp: i64) -> Result<Vec<PathBuf>, Error> {
    let partition = if meta.partition_by == PARTITION_BY_NONE {
        dir.join("default")
    } else {
        dir.join(partition_dir_name(meta.partition_by, timestamp).ok_or_else(invalid)?)
    };
    if !partition.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(invalid());
    }
    let mut files = Vec::new();
    for column in &meta.columns {
        let name = &column.name;
        if name.contains(['/', '\\']) || matches!(name.as_str(), "." | "..") {
            return Err(invalid());
        }
        files.push(partition.join(format!("{name}.d")));
        if matches!(column.tag, TAG_STRING | TAG_VARCHAR) {
            files.push(partition.join(format!("{name}.i")));
        }
        if column.symbol_index.is_some() {
            for suffix in ["c", "o", "k", "v"] {
                files.push(dir.join(format!("{name}.{suffix}")));
            }
        }
    }
    files.sort();
    if files.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(invalid());
    }
    Ok(files)
}

fn file_length(path: &Path) -> Result<usize, Error> {
    let metadata = path
        .symlink_metadata()
        .map_err(|e| Error::new(format!("cannot inspect {}: {e}", path.display())))?;
    if !metadata.is_file() {
        return Err(invalid());
    }
    usize::try_from(metadata.len()).map_err(|_| invalid())
}

fn read(dir: &Path, name: &str) -> Result<Vec<u8>, Error> {
    fs::read(dir.join(name))
        .map_err(|e| Error::new(format!("cannot read {name} for append recovery: {e}")))
}

// Stable FNV-1a checksum for accidental corruption, not authentication.
fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    })
}

fn invalid() -> Error {
    Error::new("append recovery required: invalid or mismatched append intent")
}

fn word(bytes: &mut &[u8]) -> Result<u64, Error> {
    let (value, rest) = bytes.split_first_chunk().ok_or_else(invalid)?;
    *bytes = rest;
    Ok(u64::from_le_bytes(*value))
}

fn size(bytes: &mut &[u8]) -> Result<usize, Error> {
    usize::try_from(word(bytes)?).map_err(|_| invalid())
}

pub(super) fn recover(dir: &Path, bytes: &[u8]) -> Result<(), Error> {
    let (mut body, sum) = bytes.split_last_chunk().ok_or_else(invalid)?;
    if checksum(body) != u64::from_le_bytes(*sum) || word(&mut body)? != u64::from_le_bytes(*MAGIC)
    {
        return Err(invalid());
    }
    let timestamp = word(&mut body)? as i64;
    let meta = read(dir, "_meta")?;
    if checksum(&meta) != word(&mut body)? {
        return Err(invalid());
    }
    let old = word(&mut body)?;
    let new = word(&mut body)?;
    let target = word(&mut body)? as i64;
    let txn = read(dir, "_txn")?;
    let version = parse_txn(&txn)?.txn;
    if version == target && checksum(&txn) == new {
        return Ok(());
    }
    if version.checked_add(1) != Some(target) || checksum(&txn) != old || body.is_empty() {
        return Err(invalid());
    }

    // Validate the entire record before changing a single file. Replaying a
    // partially completed restore is safe while the intent is still durable.
    let files = native_files(dir, &parse_meta(&meta)?, timestamp)?;
    let mut restores = Vec::new();
    let mut previous = None;
    while !body.is_empty() {
        let index = size(&mut body)?;
        let path = files.get(index).ok_or_else(invalid)?;
        let length = size(&mut body)?;
        if previous.is_some_and(|last| index <= last) || length > file_length(path)? {
            return Err(invalid());
        }
        previous = Some(index);
        let mut pages = Vec::new();
        for _ in 0..size(&mut body)? {
            let offset = size(&mut body)?;
            if offset >= length || offset % BLOCK != 0 {
                return Err(invalid());
            }
            let (page, rest) = body
                .split_at_checked(BLOCK.min(length - offset))
                .ok_or_else(invalid)?;
            pages.push((offset, page));
            body = rest;
        }
        restores.push((path, length, pages));
    }
    for (path, length, pages) in restores {
        let restore = || -> std::io::Result<()> {
            let mut file = OpenOptions::new().write(true).open(path)?;
            for (offset, page) in pages {
                file.seek(SeekFrom::Start(offset as u64))?;
                file.write_all(page)?;
            }
            file.set_len(length as u64)?;
            file.sync_all()
        };
        restore().map_err(|e| Error::new(format!("cannot restore {}: {e}", path.display())))?;
    }
    Ok(())
}
