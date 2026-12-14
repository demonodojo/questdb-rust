//! Access to a narrow subset of QuestDB 10.1.0 native table directories.
//!
//! Supported layout, verified against tables written by the 10.1.0 binary
//! (`e11c837f8a169b533540bd6fa57ef3d520b68ad9`):
//! `PARTITION BY NONE` and `PARTITION BY DAY`, WAL disabled, column files
//! without a name-txn suffix. A day directory is `YYYY-MM-DD`, plus `.{nameTxn}`
//! when that field is greater than -1.
//!
//! The reader loads every committed row, in partition order, into memory.
//! The last partition uses `transient_row_count`. It refuses WAL tables, other
//! partition schemes, parquet or composite partitions, deleted columns and
//! column types it cannot decode. The writer appends supported fixed-width,
//! STRING, VARCHAR, and SYMBOL values to non-WAL `PARTITION BY NONE` tables
//! and requires exclusive access.

mod bytes;
mod column;
mod create;
mod meta;
mod table;
mod txn;
mod writer;

pub use create::{
    create_table, create_table_with_layout, create_table_with_rows, ColumnDefinition,
};
pub use meta::{ColumnMeta, TableMeta};
pub use table::{open_table, Table};
pub use txn::TxnHeader;
pub use writer::{
    append_fixed_row, drop_table, replace_table_rows, replace_table_schema, DatabaseLock,
};

/// Resolve directory publications and appends under an exclusive database lock.
pub fn recover_data_directory(data_dir: &std::path::Path) -> Result<(), qdb_types::Error> {
    writer::recover_database_rewrite(data_dir)?;
    writer::recover_native_tables(data_dir)
}
