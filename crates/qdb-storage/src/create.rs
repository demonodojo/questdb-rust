//! Creation of native tables and private WAL tables.
//!
//! Supports `PARTITION BY NONE`, `HOUR`, `DAY`, `WEEK`, `MONTH` and `YEAR`. A partitioned
//! table starts with no partition directory or partition record, matching QuestDB.

use fs4::fs_std::FileExt;
use qdb_types::{
    Error, Scalar, PARTITION_BY_DAY, PARTITION_BY_HOUR, PARTITION_BY_MONTH, PARTITION_BY_NONE,
    PARTITION_BY_WEEK, PARTITION_BY_YEAR,
};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const META_SIZE: usize = 4096;
const TXN_SIZE: usize = 4096;
const TXN_RECORD_BASE: usize = 136;
const PARTITION_RECORD_SIZE: usize = 32;
const TXN_BASE_A: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnDefinition {
    pub name: String,
    /// QuestDB `ColumnType` tag. This first DDL slice accepts scalar native types only.
    pub type_tag: i32,
}

/// Creates an empty QuestDB-native table, atomically publishing its directory.
///
/// The table is non-WAL and unpartitioned, matching the currently supported writer.
/// Defaults, nullability, primary keys, and sequences are SQL-layer concerns and are
/// intentionally not encoded here because QuestDB's native table metadata has no such fields.
pub fn create_table(
    data_dir: &Path,
    table_name: &str,
    columns: &[ColumnDefinition],
) -> Result<(), Error> {
    create_table_with_layout(data_dir, table_name, columns, -1, PARTITION_BY_NONE)
}

/// Creates an empty, non-WAL table with an optional designated timestamp.
///
/// A designated timestamp column makes the table time-ordered and is reflected
/// in `_meta`. Partitioned tables start without partitions; unpartitioned tables
/// with a designated timestamp keep a zero-row placeholder partition record.
pub fn create_table_with_layout(
    data_dir: &Path,
    table_name: &str,
    columns: &[ColumnDefinition],
    timestamp_index: i32,
    partition_by: i32,
) -> Result<(), Error> {
    create_table_with_rows(
        data_dir,
        table_name,
        columns,
        timestamp_index,
        partition_by,
        &[],
    )
}

/// Creates and fills a native table before publishing its directory.
pub fn create_table_with_rows(
    data_dir: &Path,
    table_name: &str,
    columns: &[ColumnDefinition],
    timestamp_index: i32,
    partition_by: i32,
    rows: &[Vec<Scalar>],
) -> Result<(), Error> {
    create_with_mode(
        data_dir,
        table_name,
        columns,
        timestamp_index,
        partition_by,
        None,
        rows,
    )
}

/// Creates a partitioned table with this port's private WAL. An empty key list disables deduplication.
pub fn create_wal_table(
    data_dir: &Path,
    table_name: &str,
    columns: &[ColumnDefinition],
    timestamp_index: i32,
    partition_by: i32,
    keys: &[usize],
    rows: &[Vec<Scalar>],
) -> Result<(), Error> {
    create_with_mode(
        data_dir,
        table_name,
        columns,
        timestamp_index,
        partition_by,
        Some(keys),
        rows,
    )
}

fn create_with_mode(
    data_dir: &Path,
    table_name: &str,
    columns: &[ColumnDefinition],
    timestamp_index: i32,
    partition_by: i32,
    wal: Option<&[usize]>,
    rows: &[Vec<Scalar>],
) -> Result<(), Error> {
    validate_name(table_name, "table")?;
    validate_columns(columns)?;
    let db_dir = data_dir.join("db");
    fs::create_dir_all(&db_dir)
        .map_err(|error| Error::new(format!("cannot create {}: {error}", db_dir.display())))?;
    sync_directory(data_dir)?;
    let _lock = CreateLock::acquire(&db_dir)?;
    let destination = db_dir.join(table_name);
    if destination.exists() {
        return Err(Error::new(format!("table `{table_name}` already exists")));
    }
    if partition_by != PARTITION_BY_NONE && timestamp_index < 0 {
        return Err(Error::new(
            "partitioning is possible only on tables with designated timestamps",
        ));
    }
    if !matches!(
        partition_by,
        PARTITION_BY_NONE
            | PARTITION_BY_DAY
            | PARTITION_BY_MONTH
            | PARTITION_BY_YEAR
            | PARTITION_BY_HOUR
            | PARTITION_BY_WEEK
    ) {
        return Err(Error::new(format!(
            "unsupported PARTITION BY unit {partition_by}"
        )));
    }
    if timestamp_index != -1 {
        let index = usize::try_from(timestamp_index)
            .map_err(|_| Error::new("invalid designated timestamp index"))?;
        let Some(column) = columns.get(index) else {
            return Err(Error::new("designated timestamp column does not exist"));
        };
        if column.type_tag != qdb_types::TAG_TIMESTAMP {
            return Err(Error::new("designated timestamp column must be TIMESTAMP"));
        }
    }
    let table_id = next_table_id(&db_dir)?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::new(format!("system clock before Unix epoch: {error}")))?
        .as_nanos();
    let temporary = db_dir.join(format!(".qdb-rust-create-{}-{nonce}", std::process::id()));
    let staged_table = temporary.join(table_name);
    fs::create_dir_all(&staged_table)
        .map_err(|error| Error::new(format!("cannot stage table directory: {error}")))?;
    let result = write_table_files(
        &staged_table,
        table_name,
        table_id,
        columns,
        timestamp_index,
        partition_by,
    )
    .and_then(|()| {
        if let Some(keys) = wal {
            crate::writer::wal::initialize(&staged_table, nonce, keys)?;
            if !rows.is_empty() {
                crate::writer::wal::append_wal_rows(&temporary, table_name, rows)?;
            }
        } else {
            for row in rows {
                crate::writer::append_fixed_row(&temporary, table_name, row)?;
            }
        }
        sync_directory(&staged_table)
    })
    .and_then(|()| {
        fs::rename(&staged_table, &destination)
            .map_err(|error| Error::new(format!("cannot publish table `{table_name}`: {error}")))
    })
    .and_then(|()| sync_directory(&db_dir));
    let _ = fs::remove_dir_all(&temporary);
    result
}

fn validate_name(name: &str, what: &str) -> Result<(), Error> {
    let mut bytes = name.bytes();
    if !bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte == b'_')
        || !bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        || name.len() > 255
    {
        return Err(Error::new(format!("invalid {what} name `{name}`")));
    }
    Ok(())
}

fn validate_columns(columns: &[ColumnDefinition]) -> Result<(), Error> {
    if columns.is_empty() {
        return Err(Error::new("CREATE TABLE requires at least one column"));
    }
    let mut names = Vec::with_capacity(columns.len());
    for column in columns {
        validate_name(&column.name, "column")?;
        if names
            .iter()
            .any(|name: &String| name.eq_ignore_ascii_case(&column.name))
        {
            return Err(Error::new(format!("duplicate column `{}`", column.name)));
        }
        if !matches!(
            column.type_tag,
            qdb_types::TAG_BOOLEAN
                | qdb_types::TAG_BYTE
                | qdb_types::TAG_SHORT
                | qdb_types::TAG_CHAR
                | qdb_types::TAG_INT
                | qdb_types::TAG_LONG
                | qdb_types::TAG_DATE
                | qdb_types::TAG_TIMESTAMP
                | qdb_types::TAG_FLOAT
                | qdb_types::TAG_DOUBLE
                | qdb_types::TAG_STRING
                | qdb_types::TAG_LONG256
                | qdb_types::TAG_VARCHAR
        ) {
            return Err(Error::new(format!(
                "unsupported native column type {} for `{}`",
                qdb_types::type_name(column.type_tag),
                column.name
            )));
        }
        names.push(column.name.clone());
    }
    Ok(())
}

fn next_table_id(db_dir: &Path) -> Result<i32, Error> {
    let mut maximum = -1_i32;
    for entry in fs::read_dir(db_dir)
        .map_err(|error| Error::new(format!("cannot scan {}: {error}", db_dir.display())))?
    {
        let path = entry
            .map_err(|error| Error::new(format!("cannot scan {}: {error}", db_dir.display())))?
            .path();
        if !path.is_dir() {
            continue;
        }
        let bytes = match fs::read(path.join("_meta")) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(Error::new(format!("cannot read table metadata: {error}"))),
        };
        if bytes.len() < 20 {
            continue;
        }
        let table_id = i32::from_le_bytes(bytes[16..20].try_into().unwrap());
        maximum = maximum.max(table_id);
    }
    maximum
        .checked_add(1)
        .ok_or_else(|| Error::new("QuestDB table id overflow"))
}

fn write_table_files(
    dir: &Path,
    table_name: &str,
    table_id: i32,
    columns: &[ColumnDefinition],
    timestamp_index: i32,
    partition_by: i32,
) -> Result<(), Error> {
    write_synced(
        &dir.join("_meta"),
        &metadata(table_id, columns, timestamp_index, partition_by),
    )?;
    let placeholder_partition = timestamp_index >= 0 && partition_by == PARTITION_BY_NONE;
    write_synced(&dir.join("_txn"), &transaction(0, placeholder_partition))?;
    write_synced(&dir.join("_cv"), &vec![0; META_SIZE])?;
    write_synced(&dir.join("_todo_"), &[0; 40])?;
    let mut name = Vec::with_capacity(table_name.len() * 2 + 6);
    let utf16: Vec<u16> = table_name.encode_utf16().collect();
    name.extend_from_slice(&(utf16.len() as i32).to_le_bytes());
    for unit in utf16 {
        name.extend_from_slice(&unit.to_le_bytes());
    }
    name.push(0); // QuestDB terminates the UTF-16 table name with one zero byte.
    write_synced(&dir.join("_name"), &name)?;
    if partition_by == PARTITION_BY_NONE {
        let partition = dir.join("default");
        fs::create_dir(&partition)
            .map_err(|error| Error::new(format!("cannot create default partition: {error}")))?;
        for column in columns {
            write_synced(&partition.join(format!("{}.d", column.name)), &[])?;
            if column.type_tag == qdb_types::TAG_STRING {
                write_synced(&partition.join(format!("{}.i", column.name)), &[0; 8])?;
            } else if column.type_tag == qdb_types::TAG_VARCHAR {
                write_synced(&partition.join(format!("{}.i", column.name)), &[])?;
            }
        }
        sync_directory(&partition)?;
    }
    Ok(())
}

fn metadata(
    table_id: i32,
    columns: &[ColumnDefinition],
    timestamp_index: i32,
    partition_by: i32,
) -> Vec<u8> {
    let mut bytes = vec![0; META_SIZE];
    put_i32(&mut bytes, 0, columns.len() as i32);
    put_i32(&mut bytes, 4, partition_by);
    put_i32(&mut bytes, 8, timestamp_index);
    put_i32(&mut bytes, 12, qdb_types::METADATA_VERSION_10_1_0);
    put_i32(&mut bytes, 16, table_id);
    put_i32(&mut bytes, 20, 500_000); // QuestDB 10.1.0 default max uncommitted rows.
    put_i64(&mut bytes, 24, 600_000_000); // QuestDB 10.1.0 default O3 max lag.
    put_i64(&mut bytes, 32, 0); // Metadata version.
    bytes[40] = 0; // WAL disabled.
    let checksum = 37_i32.wrapping_mul(columns.len() as i32) as u16;
    let minor_version = (2_u32 << 16) | u32::from(checksum);
    put_i32(&mut bytes, 41, minor_version as i32);
    let mut names_offset = 128 + columns.len() * 32;
    for (index, column) in columns.iter().enumerate() {
        let record = 128 + index * 32;
        put_i32(&mut bytes, record, column.type_tag);
        put_i64(&mut bytes, record + 4, 0); // No index/cache/dedup flags.
        put_i32(&mut bytes, record + 12, 0);
        put_i32(&mut bytes, record + 16, 0);
        put_i32(&mut bytes, record + 20, 0);
        let utf16: Vec<u16> = column.name.encode_utf16().collect();
        put_i32(&mut bytes, names_offset, utf16.len() as i32);
        names_offset += 4;
        for unit in utf16 {
            bytes[names_offset..names_offset + 2].copy_from_slice(&unit.to_le_bytes());
            names_offset += 2;
        }
    }
    bytes
}

fn transaction(symbol_columns: usize, designated_timestamp: bool) -> Vec<u8> {
    let mut bytes = vec![0; TXN_SIZE];
    let symbols_size = (symbol_columns * 8) as i32;
    let partitions_size = if designated_timestamp {
        PARTITION_RECORD_SIZE as i32
    } else {
        0
    };
    let record_size = TXN_RECORD_BASE + symbol_columns * 8 + partitions_size as usize;
    let base_b = TXN_BASE_A + record_size;
    put_i64(&mut bytes, 0, 0); // Active version A.
    put_i32(&mut bytes, 8, TXN_BASE_A as i32);
    put_i32(&mut bytes, 12, symbols_size);
    put_i32(&mut bytes, 16, partitions_size);
    put_i32(&mut bytes, 32, base_b as i32);
    put_i32(&mut bytes, 36, symbols_size);
    put_i32(&mut bytes, 40, partitions_size);
    write_txn_record(&mut bytes, TXN_BASE_A, symbol_columns, partitions_size);
    write_txn_record(&mut bytes, base_b, symbol_columns, partitions_size);
    bytes
}

fn write_txn_record(bytes: &mut [u8], base: usize, symbol_columns: usize, partitions_size: i32) {
    put_i64(bytes, base, 0);
    put_i64(bytes, base + 8, 0);
    put_i64(bytes, base + 16, 0);
    put_i64(bytes, base + 24, i64::MAX);
    put_i64(bytes, base + 32, i64::MIN);
    put_i64(bytes, base + 40, 0); // Structure version.
    put_i64(bytes, base + 48, 0); // Data version.
    put_i64(bytes, base + 56, 0); // Partition table version.
    put_i32(bytes, base + 128, symbol_columns as i32);
    for index in 0..symbol_columns {
        put_i32(bytes, base + 132 + index * 8, 0);
        put_i32(bytes, base + 136 + index * 8, 0);
    }
    put_i32(bytes, base + 132 + symbol_columns * 8, partitions_size); // Partition table size.
    crate::txn::write_non_wal_lag(&mut bytes[base..], 0);
    if partitions_size > 0 {
        let at = base + 136 + symbol_columns * 8;
        put_i64(bytes, at, 0); // Empty default partition timestamp.
        put_i64(bytes, at + 8, 0); // Zero stored rows.
        put_i64(bytes, at + 16, -1); // No name transaction.
        put_i64(bytes, at + 24, 0); // Partition version.
    }
}

fn put_i32(bytes: &mut [u8], offset: usize, value: i32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_i64(bytes: &mut [u8], offset: usize, value: i64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let mut file = File::create(path)
        .map_err(|error| Error::new(format!("cannot create {}: {error}", path.display())))?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|error| Error::new(format!("cannot persist {}: {error}", path.display())))
}

fn sync_directory(path: &Path) -> Result<(), Error> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| Error::new(format!("cannot sync {}: {error}", path.display())))
}

struct CreateLock(File);

impl CreateLock {
    fn acquire(db_dir: &Path) -> Result<Self, Error> {
        let file = File::open(db_dir)
            .map_err(|error| Error::new(format!("cannot open table catalog: {error}")))?;
        file.lock_exclusive()
            .map_err(|error| Error::new(format!("cannot lock table catalog: {error}")))?;
        Ok(Self(file))
    }
}

impl Drop for CreateLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{append_fixed_row, open_table};

    fn test_root() -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-create-test-{nonce}"))
    }

    #[test]
    fn creates_empty_native_table_with_no_timestamp() {
        let root = test_root();
        let columns = vec![
            ColumnDefinition {
                name: "id".into(),
                type_tag: qdb_types::TAG_LONG,
            },
            ColumnDefinition {
                name: "title".into(),
                type_tag: qdb_types::TAG_STRING,
            },
            ColumnDefinition {
                name: "created_at".into(),
                type_tag: qdb_types::TAG_TIMESTAMP,
            },
        ];
        create_table(&root, "posts", &columns).unwrap();
        let table = open_table(&root, "posts").unwrap();
        assert_eq!(table.meta.partition_by, PARTITION_BY_NONE);
        assert_eq!(table.meta.timestamp_index, -1);
        assert_eq!(table.meta.columns.len(), 3);
        assert_eq!(table.txn.txn, 0);
        assert_eq!(table.row_count(), 0);
        assert_eq!(fs::metadata(root.join("db/posts/_name")).unwrap().len(), 15);
        assert!(create_table(&root, "posts", &columns).is_err());
        append_fixed_row(
            &root,
            "posts",
            &[
                qdb_types::Scalar::Long(1),
                qdb_types::Scalar::Text("hello".into()),
                qdb_types::Scalar::Timestamp(1_700_000_000_000_000),
            ],
        )
        .unwrap();
        let written = open_table(&root, "posts").unwrap();
        assert_eq!(written.txn.txn, 1);
        assert_eq!(written.row_count(), 1);
        assert_eq!(written.columns[0], vec![qdb_types::Scalar::Long(1)]);
        assert_eq!(
            written.columns[1],
            vec![qdb_types::Scalar::Text("hello".into())]
        );
        assert_eq!(
            written.columns[2],
            vec![qdb_types::Scalar::Timestamp(1_700_000_000_000_000)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn creates_and_appends_day_partitioned_timestamps() {
        let root = test_root();
        let columns = vec![
            ColumnDefinition {
                name: "id".into(),
                type_tag: qdb_types::TAG_INT,
            },
            ColumnDefinition {
                name: "ts".into(),
                type_tag: qdb_types::TAG_TIMESTAMP,
            },
        ];
        create_table_with_layout(&root, "ticks", &columns, 1, PARTITION_BY_DAY).unwrap();
        let empty = open_table(&root, "ticks").unwrap();
        assert_eq!(empty.meta.partition_by, PARTITION_BY_DAY);
        assert!(empty.txn.partitions.is_empty());
        assert_eq!(empty.row_count(), 0);

        let first_day = 1_577_934_245_000_000; // 2020-01-02T03:04:05Z
        append_fixed_row(
            &root,
            "ticks",
            &[
                qdb_types::Scalar::Int(1),
                qdb_types::Scalar::Timestamp(first_day),
            ],
        )
        .unwrap();
        append_fixed_row(
            &root,
            "ticks",
            &[
                qdb_types::Scalar::Int(2),
                qdb_types::Scalar::Timestamp(first_day + 1_000_000),
            ],
        )
        .unwrap();
        let second_day = 1_577_923_200_000_000 + 86_400_000_000; // 2020-01-03T00:00:00Z
        append_fixed_row(
            &root,
            "ticks",
            &[
                qdb_types::Scalar::Int(3),
                qdb_types::Scalar::Timestamp(second_day),
            ],
        )
        .unwrap();

        let table = open_table(&root, "ticks").unwrap();
        assert_eq!(table.txn.partitions.len(), 2);
        assert_eq!(table.txn.fixed_row_count, 2);
        assert_eq!(table.txn.transient_row_count, 1);
        assert_eq!(table.row_count(), 3);
        assert_eq!(
            table.columns[0],
            vec![
                qdb_types::Scalar::Int(1),
                qdb_types::Scalar::Int(2),
                qdb_types::Scalar::Int(3)
            ]
        );
        assert!(root.join("db/ticks/2020-01-02/ts.d").is_file());
        assert!(root.join("db/ticks/2020-01-03/ts.d").is_file());

        let out_of_order = append_fixed_row(
            &root,
            "ticks",
            &[
                qdb_types::Scalar::Int(4),
                qdb_types::Scalar::Timestamp(first_day),
            ],
        );
        assert!(out_of_order.is_err());
        assert_eq!(open_table(&root, "ticks").unwrap().row_count(), 3);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn creates_and_appends_long256_columns() {
        let root = test_root();
        let columns = vec![ColumnDefinition {
            name: "hash".into(),
            type_tag: qdb_types::TAG_LONG256,
        }];
        create_table(&root, "hashes", &columns).unwrap();
        let words = [0x0102_0304_0506_0708_i64, -2, 3, i64::MAX];
        append_fixed_row(&root, "hashes", &[qdb_types::Scalar::Long256(words)]).unwrap();
        append_fixed_row(&root, "hashes", &[qdb_types::Scalar::Null]).unwrap();
        let table = open_table(&root, "hashes").unwrap();
        assert_eq!(table.row_count(), 2);
        assert_eq!(
            table.columns[0],
            vec![qdb_types::Scalar::Long256(words), qdb_types::Scalar::Null]
        );
        let data = fs::read(root.join("db/hashes/default/hash.d")).unwrap();
        assert!(data.len() >= 64);
        assert_eq!(
            &data[32..64],
            &[i64::MIN; 4]
                .into_iter()
                .flat_map(i64::to_le_bytes)
                .collect::<Vec<_>>()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn creates_and_appends_iso_week_partitions_across_year_boundary() {
        let root = test_root();
        let columns = vec![
            ColumnDefinition {
                name: "id".into(),
                type_tag: qdb_types::TAG_INT,
            },
            ColumnDefinition {
                name: "ts".into(),
                type_tag: qdb_types::TAG_TIMESTAMP,
            },
        ];
        create_table_with_layout(&root, "weekly", &columns, 1, PARTITION_BY_WEEK).unwrap();
        let dec_31_2020 = 1_609_372_800_000_000; // Thursday, ISO week 2020-W53.
        let jan_4_2021 = 1_609_718_400_000_000; // Monday, ISO week 2021-W01.
        for (id, timestamp) in [
            (1, dec_31_2020),
            (2, dec_31_2020 + 86_400_000_000),
            (3, jan_4_2021),
        ] {
            append_fixed_row(
                &root,
                "weekly",
                &[
                    qdb_types::Scalar::Int(id),
                    qdb_types::Scalar::Timestamp(timestamp),
                ],
            )
            .unwrap();
        }

        let table = open_table(&root, "weekly").unwrap();
        assert_eq!(table.meta.partition_by, PARTITION_BY_WEEK);
        assert_eq!(table.txn.partitions.len(), 2);
        assert_eq!(table.txn.fixed_row_count, 2);
        assert_eq!(table.txn.transient_row_count, 1);
        assert_eq!(table.row_count(), 3);
        assert!(root.join("db/weekly/2020-W53/ts.d").is_file());
        assert!(root.join("db/weekly/2021-W01/ts.d").is_file());
        fs::remove_dir_all(root).unwrap();
    }
}
