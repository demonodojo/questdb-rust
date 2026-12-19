//! Native column storage, ordered non-WAL append, and the port's private WAL.
//! The table reader loads committed rows into memory, including sequenced
//! events not yet applied to column files. Foreign WAL tables are rejected.

mod bytes;
mod column;
mod create;
mod meta;
mod table;
mod txn;
mod writer;

pub use create::{
    create_table, create_table_with_layout, create_table_with_rows, create_wal_table,
    ColumnDefinition,
};
pub use meta::{ColumnMeta, TableMeta};
pub use table::{open_table, Table};
pub use txn::TxnHeader;
pub use writer::wal::*;
pub use writer::{
    append_fixed_row, drop_table, replace_table_rows, replace_table_schema, DatabaseLock,
};

/// Resolve directory publications and appends under an exclusive database lock.
pub fn recover_data_directory(data_dir: &std::path::Path) -> Result<(), qdb_types::Error> {
    recover_publications(data_dir)?;
    apply_wal_database(data_dir)?;
    Ok(())
}

/// Recover immediate publications without draining WAL on each server operation.
pub fn recover_publications(data_dir: &std::path::Path) -> Result<(), qdb_types::Error> {
    writer::recover_database_rewrite(data_dir)?;
    writer::recover_native_tables(data_dir)
}
