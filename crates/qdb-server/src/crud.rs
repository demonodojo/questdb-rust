//! Initial PostgreSQL DDL/INSERT path over QuestDB-native table files.

use qdb_sql::{execute as execute_sql, parse_query, CmpOp, ConcatArg, Filter, QueryResult};
use qdb_storage::{
    append_fixed_row, create_table, drop_table, open_table, replace_table_rows,
    replace_table_schema, ColumnDefinition, ColumnMeta, Table,
};
use qdb_types::{
    Error, Scalar, TAG_BYTE, TAG_CHAR, TAG_DATE, TAG_DOUBLE, TAG_FLOAT, TAG_INT, TAG_LONG,
    TAG_SHORT, TAG_STRING, TAG_SYMBOL, TAG_TIMESTAMP, TAG_VARCHAR,
};
use std::collections::{hash_map::DefaultHasher, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static TABLE_LOCK: RwLock<()> = RwLock::new(());
static ACTIVE_TRANSACTIONS: Mutex<ActiveTransactionState> = Mutex::new(ActiveTransactionState {
    counts: Vec::new(),
    safe_snapshots: Vec::new(),
});
static ACTIVE_TRANSACTIONS_CHANGED: Condvar = Condvar::new();
type RowWriteLockKey = (PathBuf, String, SerializableRowKey);
struct RowWriteLockState {
    owners: HashMap<RowWriteLockKey, PathBuf>,
    waits_for: HashMap<PathBuf, HashSet<PathBuf>>,
    waiting_on: HashMap<PathBuf, RowWriteLockKey>,
}
static ROW_WRITE_LOCKS: LazyLock<Mutex<RowWriteLockState>> = LazyLock::new(|| {
    Mutex::new(RowWriteLockState {
        owners: HashMap::new(),
        waits_for: HashMap::new(),
        waiting_on: HashMap::new(),
    })
});
static ROW_WRITE_LOCKS_CHANGED: Condvar = Condvar::new();
struct RowIdentityVersion {
    rows: Vec<Vec<Scalar>>,
    ids: Vec<u64>,
    estimated_bytes: usize,
}
type RowIdentityVersionKey = (PathBuf, String, u64);
struct RowIdentityVersionCache {
    versions: HashMap<RowIdentityVersionKey, RowIdentityVersion>,
    insertion_order: VecDeque<RowIdentityVersionKey>,
    retained_ids: usize,
    retained_bytes: usize,
}
const MAX_CACHED_TRANSACTION_ROW_IDS: usize = 1_000_000;
const MAX_CACHED_TRANSACTION_ROW_VERSIONS: usize = 8192;
const MAX_CACHED_TRANSACTION_ROW_BYTES: usize = 64 * 1024 * 1024;
static ROW_IDENTITY_VERSIONS: LazyLock<Mutex<RowIdentityVersionCache>> = LazyLock::new(|| {
    Mutex::new(RowIdentityVersionCache {
        versions: HashMap::new(),
        insertion_order: VecDeque::new(),
        retained_ids: 0,
        retained_bytes: 0,
    })
});
static NEXT_TRANSACTION_ROW_ID: AtomicU64 = AtomicU64::new(1);
const SCHEMA_DEFAULTS_TABLE: &str = "_qdb_rust_defaults";

fn row_lock_wait_reaches(
    current: &Path,
    target: &Path,
    waits_for: &HashMap<PathBuf, HashSet<PathBuf>>,
    visited: &mut HashSet<PathBuf>,
) -> bool {
    if current == target {
        return true;
    }
    if !visited.insert(current.to_path_buf()) {
        return false;
    }
    waits_for.get(current).is_some_and(|blockers| {
        blockers
            .iter()
            .any(|blocker| row_lock_wait_reaches(blocker, target, waits_for, visited))
    })
}

fn acquire_row_write_locks(
    owner: &Path,
    keys: &HashSet<RowWriteLockKey>,
    timeout: Duration,
) -> Result<bool, Error> {
    if keys.is_empty() {
        return Ok(false);
    }
    let owner = owner.to_path_buf();
    let mut keys = keys.iter().cloned().collect::<Vec<_>>();
    keys.sort();
    let mut waited = false;
    let mut locks = ROW_WRITE_LOCKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for key in keys {
        // PostgreSQL applies lock_timeout independently to each lock acquisition.
        // Acquiring this set sequentially gives each row the same bounded wait.
        let deadline = (!timeout.is_zero())
            .then(|| Instant::now().checked_add(timeout))
            .flatten();
        loop {
            let blocker = locks
                .owners
                .get(&key)
                .filter(|current| *current != &owner)
                .cloned();
            let Some(blocker) = blocker else {
                locks.owners.insert(key.clone(), owner.clone());
                locks.waits_for.remove(&owner);
                locks.waiting_on.remove(&owner);
                break;
            };
            waited = true;
            let blockers = HashSet::from([blocker]);
            locks.waits_for.insert(owner.clone(), blockers.clone());
            locks.waiting_on.insert(owner.clone(), key.clone());
            if blockers.iter().any(|blocker| {
                row_lock_wait_reaches(blocker, &owner, &locks.waits_for, &mut HashSet::new())
            }) {
                locks.waits_for.remove(&owner);
                locks.waiting_on.remove(&owner);
                return Err(Error::with_sqlstate(
                    "40P01",
                    "deadlock detected while waiting for a row update",
                ));
            }
            if let Some(deadline) = deadline {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    locks.waits_for.remove(&owner);
                    locks.waiting_on.remove(&owner);
                    return Err(Error::with_sqlstate(
                        "55P03",
                        "canceling statement due to lock timeout",
                    ));
                }
                let (next_locks, timed_out) = ROW_WRITE_LOCKS_CHANGED
                    .wait_timeout(locks, remaining)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                locks = next_locks;
                if timed_out.timed_out()
                    && locks
                        .owners
                        .get(&key)
                        .is_some_and(|current| current != &owner)
                {
                    locks.waits_for.remove(&owner);
                    locks.waiting_on.remove(&owner);
                    return Err(Error::with_sqlstate(
                        "55P03",
                        "canceling statement due to lock timeout",
                    ));
                }
            } else {
                locks = ROW_WRITE_LOCKS_CHANGED
                    .wait(locks)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            locks.waits_for.remove(&owner);
            locks.waiting_on.remove(&owner);
        }
    }
    locks.waits_for.remove(&owner);
    locks.waiting_on.remove(&owner);
    Ok(waited)
}

fn restore_row_write_locks(owner: &Path, keep: &HashSet<RowWriteLockKey>) {
    let mut locks = ROW_WRITE_LOCKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let released_keys = locks
        .owners
        .iter()
        .filter_map(|(key, current)| {
            (current == owner && !keep.contains(key)).then_some(key.clone())
        })
        .collect::<Vec<_>>();
    for key in released_keys {
        locks.owners.remove(&key);
        let mut waiters = locks
            .waiting_on
            .iter()
            .filter_map(|(waiter, waiting_key)| {
                (waiter != owner && waiting_key == &key).then_some(waiter.clone())
            })
            .collect::<Vec<_>>();
        waiters.sort();
        if let Some(waiter) = waiters.first() {
            // Transfer to an existing waiter before waking new contenders. This
            // keeps a released key from being reused ahead of a row waiter.
            locks.owners.insert(key.clone(), waiter.clone());
            for other in waiters.iter().skip(1) {
                locks
                    .waits_for
                    .insert(other.clone(), HashSet::from([waiter.clone()]));
            }
        }
    }
    locks.waits_for.remove(owner);
    locks.waiting_on.remove(owner);
    ROW_WRITE_LOCKS_CHANGED.notify_all();
}

fn release_row_write_locks(owner: &Path) {
    restore_row_write_locks(owner, &HashSet::new());
}

struct ActiveTransactionState {
    counts: Vec<(PathBuf, usize)>,
    safe_snapshots: Vec<PathBuf>,
}

fn transaction_database_key(data_dir: &Path) -> PathBuf {
    fs::canonicalize(data_dir).unwrap_or_else(|_| {
        if data_dir.is_absolute() {
            data_dir.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default().join(data_dir)
        }
    })
}

fn active_transaction_count(state: &ActiveTransactionState, database: &Path) -> usize {
    state
        .counts
        .iter()
        .find(|(path, _)| path == database)
        .map_or(0, |(_, count)| *count)
}

fn register_active_transaction(state: &mut ActiveTransactionState, database: PathBuf) {
    if let Some((_, count)) = state.counts.iter_mut().find(|(path, _)| *path == database) {
        *count += 1;
    } else {
        state.counts.push((database, 1));
    }
}

fn unregister_active_transaction(state: &mut ActiveTransactionState, database: &Path) {
    if let Some(index) = state.counts.iter().position(|(path, _)| path == database) {
        if state.counts[index].1 > 1 {
            state.counts[index].1 -= 1;
        } else {
            state.counts.swap_remove(index);
        }
    }
}

fn safe_snapshot_is_reserved(state: &ActiveTransactionState, database: &Path) -> bool {
    state.safe_snapshots.iter().any(|path| path == database)
}

fn reserve_safe_snapshot(state: &mut ActiveTransactionState, database: PathBuf) {
    state.safe_snapshots.push(database);
}

fn release_safe_snapshot(state: &mut ActiveTransactionState, database: &Path) {
    if let Some(index) = state
        .safe_snapshots
        .iter()
        .position(|path| path == database)
    {
        state.safe_snapshots.swap_remove(index);
    }
}

struct SerializableState {
    clock: u64,
    next_id: u64,
    transactions: Vec<SerializableTransaction>,
}

type SerializableRowKey = Vec<CascadeValueKey>;
type SerializableRowSets = HashMap<OsString, HashSet<SerializableRowKey>>;
type SerializableRowState = HashMap<SerializableRowKey, Vec<Scalar>>;
type PredicateIntegerBounds = (String, Option<(i128, bool)>, Option<(i128, bool)>);
type PredicateTextRangeBounds = (Option<(String, bool)>, Option<(String, bool)>);
type RealRangeBounds = (Option<(f64, bool)>, Option<(f64, bool)>);

#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum PredicateColumnRange {
    Integer(Option<(i128, bool)>, Option<(i128, bool)>),
    Real(Option<(u64, bool)>, Option<(u64, bool)>),
    Text(PredicateTextRangeBounds),
}

struct SerializableTransaction {
    id: u64,
    database: PathBuf,
    started: u64,
    finished: Option<u64>,
    reads: HashSet<OsString>,
    read_rows: SerializableRowSets,
    reads_all: bool,
    writes: HashSet<OsString>,
    write_rows: SerializableRowSets,
    edges: HashSet<u64>,
}

static SERIALIZABLE_STATE: Mutex<SerializableState> = Mutex::new(SerializableState {
    clock: 0,
    next_id: 1,
    transactions: Vec::new(),
});

fn serializable_begin(database: PathBuf) -> u64 {
    let mut state = SERIALIZABLE_STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.clock += 1;
    let started = state.clock;
    let id = state.next_id;
    state.next_id += 1;
    state.transactions.push(SerializableTransaction {
        id,
        database,
        started,
        finished: None,
        reads: HashSet::new(),
        read_rows: HashMap::new(),
        reads_all: false,
        writes: HashSet::new(),
        write_rows: HashMap::new(),
        edges: HashSet::new(),
    });
    id
}

fn serializable_set_reads(
    id: u64,
    reads: &HashSet<OsString>,
    read_rows: &SerializableRowSets,
    reads_all: bool,
) {
    let mut state = SERIALIZABLE_STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(transaction) = state.transactions.iter_mut().find(|tx| tx.id == id) {
        transaction.reads.clone_from(reads);
        transaction.read_rows.clone_from(read_rows);
        transaction.reads_all = reads_all;
    }
}

fn serializable_access_conflict(
    reads: &HashSet<OsString>,
    read_rows: &HashMap<OsString, HashSet<Vec<CascadeValueKey>>>,
    reads_all: bool,
    writes: &HashSet<OsString>,
    write_rows: &SerializableRowSets,
) -> bool {
    if reads_all {
        return !writes.is_empty() || write_rows.values().any(|keys| !keys.is_empty());
    }
    if writes.iter().any(|write| {
        reads.contains(write) || read_rows.get(write).is_some_and(|keys| !keys.is_empty())
    }) {
        return true;
    }
    write_rows.iter().any(|(table, keys)| {
        reads.contains(table)
            || read_rows.get(table).is_some_and(|read_keys| {
                read_keys.iter().any(|read_key| {
                    keys.iter()
                        .any(|write_key| serializable_row_keys_conflict(read_key, write_key))
                })
            })
    })
}

fn serializable_row_keys_conflict(
    read_key: &SerializableRowKey,
    write_key: &SerializableRowKey,
) -> bool {
    if read_key == write_key {
        return true;
    }
    if read_key.len() == 1 {
        if let CascadeValueKey::PredicateCompositePoint(constraints) = &read_key[0] {
            if let [CascadeValueKey::PredicateRow(values)] = write_key.as_slice() {
                return constraints.iter().all(|(column, expected)| {
                    values
                        .iter()
                        .find(|(candidate, _)| candidate == column)
                        .is_some_and(|(_, value)| value == expected)
                });
            }
        }
        if let CascadeValueKey::PredicateCompositeIntegerRange {
            prefix,
            column,
            lower,
            upper,
        } = &read_key[0]
        {
            if let [CascadeValueKey::PredicateRow(values)] = write_key.as_slice() {
                let prefix_matches = prefix.iter().all(|(column, expected)| {
                    values
                        .iter()
                        .find(|(candidate, _)| candidate == column)
                        .is_some_and(|(_, value)| value == expected)
                });
                if !prefix_matches {
                    return false;
                }
                let Some(value) = values
                    .iter()
                    .find(|(candidate, _)| candidate == column)
                    .and_then(|(_, value)| serializable_integer_key(value))
                else {
                    return false;
                };
                return serializable_integer_in_range(value, *lower, *upper);
            }
        }
        if let CascadeValueKey::PredicateMultiColumnIntegerRange(ranges) = &read_key[0] {
            if let [CascadeValueKey::PredicateRow(values)] = write_key.as_slice() {
                return ranges.iter().all(|(column, lower, upper)| {
                    values
                        .iter()
                        .find(|(candidate, _)| candidate == column)
                        .and_then(|(_, value)| serializable_integer_key(value))
                        .is_some_and(|value| serializable_integer_in_range(value, *lower, *upper))
                });
            }
        }
        if let CascadeValueKey::PredicateMultiColumnTextRange(ranges) = &read_key[0] {
            if let [CascadeValueKey::PredicateRow(values)] = write_key.as_slice() {
                return ranges.iter().all(|(column, (lower, upper))| {
                    let Some(CascadeValueKey::Text(value)) = values
                        .iter()
                        .find(|(candidate, _)| candidate == column)
                        .map(|(_, value)| value)
                    else {
                        return false;
                    };
                    lower.as_ref().is_none_or(|(bound, inclusive)| {
                        value > bound || (*inclusive && value == bound)
                    }) && upper.as_ref().is_none_or(|(bound, inclusive)| {
                        value < bound || (*inclusive && value == bound)
                    })
                });
            }
        }
        if let CascadeValueKey::PredicateMultiColumnMixedRange(ranges) = &read_key[0] {
            if let [CascadeValueKey::PredicateRow(values)] = write_key.as_slice() {
                return ranges.iter().all(|(column, range)| {
                    let Some((_, value)) = values.iter().find(|(candidate, _)| candidate == column)
                    else {
                        return false;
                    };
                    match (range, value) {
                        (PredicateColumnRange::Integer(lower, upper), value) => {
                            serializable_integer_key(value).is_some_and(|value| {
                                serializable_integer_in_range(value, *lower, *upper)
                            })
                        }
                        (PredicateColumnRange::Real(lower, upper), value) => {
                            let Some(value) = serializable_real_key(value) else {
                                return false;
                            };
                            !value.is_nan()
                                && serializable_real_in_range(
                                    value,
                                    lower.map(|(bound, inclusive)| {
                                        (f64::from_bits(bound), inclusive)
                                    }),
                                    upper.map(|(bound, inclusive)| {
                                        (f64::from_bits(bound), inclusive)
                                    }),
                                )
                        }
                        (
                            PredicateColumnRange::Text((lower, upper)),
                            CascadeValueKey::Text(value),
                        ) => {
                            lower.as_ref().is_none_or(|(bound, inclusive)| {
                                value > bound || (*inclusive && value == bound)
                            }) && upper.as_ref().is_none_or(|(bound, inclusive)| {
                                value < bound || (*inclusive && value == bound)
                            })
                        }
                        _ => false,
                    }
                });
            }
        }
        if let CascadeValueKey::PredicateIntegerRange {
            column,
            lower,
            upper,
        } = &read_key[0]
        {
            if write_key.len() == 2
                && matches!(write_key.first(), Some(CascadeValueKey::PredicateColumn(name)) if name == column)
            {
                let value = match write_key.get(1) {
                    Some(CascadeValueKey::Byte(value)) => Some(*value as i128),
                    Some(CascadeValueKey::Short(value)) => Some(*value as i128),
                    Some(CascadeValueKey::Int(value)) => Some(*value as i128),
                    Some(CascadeValueKey::Long(value)) => Some(*value as i128),
                    Some(CascadeValueKey::Date(value) | CascadeValueKey::Timestamp(value)) => {
                        Some(*value as i128)
                    }
                    _ => None,
                };
                return value.is_some_and(|value| {
                    lower.is_none_or(|(bound, inclusive)| {
                        value > bound || (inclusive && value == bound)
                    }) && upper.is_none_or(|(bound, inclusive)| {
                        value < bound || (inclusive && value == bound)
                    })
                });
            }
        }
        if let CascadeValueKey::PredicateRealRange {
            column,
            lower,
            upper,
        } = &read_key[0]
        {
            if write_key.len() == 2
                && matches!(write_key.first(), Some(CascadeValueKey::PredicateColumn(name)) if name == column)
            {
                let Some(value) = write_key.get(1).and_then(serializable_real_key) else {
                    return false;
                };
                if value.is_nan() {
                    return true;
                }
                return serializable_real_in_range(
                    value,
                    lower.map(|(bound, inclusive)| (f64::from_bits(bound), inclusive)),
                    upper.map(|(bound, inclusive)| (f64::from_bits(bound), inclusive)),
                );
            }
        }
        if let CascadeValueKey::PredicateTextPrefix { column, prefix } = &read_key[0] {
            if let [CascadeValueKey::PredicateRow(values)] = write_key.as_slice() {
                return values
                    .iter()
                    .find(|(candidate, _)| candidate == column)
                    .is_some_and(|(_, value)| {
                        matches!(value, CascadeValueKey::Text(value) if value.starts_with(prefix))
                    });
            }
        }
        if let CascadeValueKey::PredicateTextRange {
            column,
            lower,
            upper,
        } = &read_key[0]
        {
            if let [CascadeValueKey::PredicateRow(values)] = write_key.as_slice() {
                let Some(CascadeValueKey::Text(value)) = values
                    .iter()
                    .find(|(candidate, _)| candidate == column)
                    .map(|(_, value)| value)
                else {
                    return false;
                };
                return lower.as_ref().is_none_or(|(bound, inclusive)| {
                    value > bound || (*inclusive && value == bound)
                }) && upper.as_ref().is_none_or(|(bound, inclusive)| {
                    value < bound || (*inclusive && value == bound)
                });
            }
        }
        if let CascadeValueKey::UniqueIntegerRange {
            index_name,
            prefix,
            suffix_len,
            lower,
            upper,
        } = &read_key[0]
        {
            if write_key.len() != prefix.len() + suffix_len + 2
                || !matches!(write_key.first(), Some(CascadeValueKey::UniqueIndex(name)) if name == index_name)
                || write_key[1..prefix.len() + 1] != prefix[..]
            {
                return false;
            }
            let range_index = prefix.len() + 1;
            let Some(value) = write_key
                .get(range_index)
                .and_then(serializable_integer_key)
            else {
                return false;
            };
            return serializable_integer_in_range(value, *lower, *upper);
        }
        if let CascadeValueKey::CompositePrefixRange {
            prefix,
            suffix_len,
            lower,
            upper,
        } = &read_key[0]
        {
            if write_key.len() != prefix.len() + suffix_len + 1
                || write_key[..prefix.len()] != prefix[..]
            {
                return false;
            }
            let Some(value) = write_key
                .get(prefix.len())
                .and_then(serializable_integer_key)
            else {
                return false;
            };
            return serializable_integer_in_range(value, *lower, *upper);
        }
    }
    if read_key.len() != 1 || write_key.len() != 1 {
        return false;
    }
    let CascadeValueKey::IntegerRange { lower, upper } = &read_key[0] else {
        return false;
    };
    let value = match write_key[0] {
        CascadeValueKey::Byte(value) => i128::from(value),
        CascadeValueKey::Short(value) => i128::from(value),
        CascadeValueKey::Char(value) => i128::from(value),
        CascadeValueKey::Int(value) => i128::from(value),
        CascadeValueKey::Long(value) => i128::from(value),
        CascadeValueKey::Date(value) | CascadeValueKey::Timestamp(value) => i128::from(value),
        _ => return false,
    };
    let after_lower =
        lower.is_none_or(|(bound, inclusive)| value > bound || (inclusive && value == bound));
    let before_upper =
        upper.is_none_or(|(bound, inclusive)| value < bound || (inclusive && value == bound));
    after_lower && before_upper
}

fn serializable_integer_key(value: &CascadeValueKey) -> Option<i128> {
    match value {
        CascadeValueKey::Byte(value) => Some(i128::from(*value)),
        CascadeValueKey::Short(value) => Some(i128::from(*value)),
        CascadeValueKey::Char(value) => Some(i128::from(*value)),
        CascadeValueKey::Int(value) => Some(i128::from(*value)),
        CascadeValueKey::Long(value) => Some(i128::from(*value)),
        CascadeValueKey::Date(value) | CascadeValueKey::Timestamp(value) => {
            Some(i128::from(*value))
        }
        _ => None,
    }
}

fn serializable_integer_in_range(
    value: i128,
    lower: Option<(i128, bool)>,
    upper: Option<(i128, bool)>,
) -> bool {
    lower.is_none_or(|(bound, inclusive)| value > bound || (inclusive && value == bound))
        && upper.is_none_or(|(bound, inclusive)| value < bound || (inclusive && value == bound))
}

fn serializable_real_key(value: &CascadeValueKey) -> Option<f64> {
    match value {
        CascadeValueKey::Byte(value) => Some(f64::from(*value)),
        CascadeValueKey::Short(value) => Some(f64::from(*value)),
        CascadeValueKey::Int(value) => Some(f64::from(*value)),
        CascadeValueKey::Long(value) => Some(*value as f64),
        CascadeValueKey::Float(value) => Some(f64::from(f32::from_bits(*value))),
        CascadeValueKey::Double(value) => Some(f64::from_bits(*value)),
        _ => None,
    }
}

fn serializable_real_in_range(
    value: f64,
    lower: Option<(f64, bool)>,
    upper: Option<(f64, bool)>,
) -> bool {
    lower.is_none_or(|(bound, inclusive)| value > bound || (inclusive && value == bound))
        && upper.is_none_or(|(bound, inclusive)| value < bound || (inclusive && value == bound))
}

fn serializable_filter_composite_integer_ranges(
    filter: &Filter,
    key_columns: &[(String, i32)],
) -> Option<HashSet<SerializableRowKey>> {
    if key_columns.len() < 2 {
        return None;
    }
    fn dnf(filter: &Filter) -> Option<Vec<Vec<Filter>>> {
        match filter {
            Filter::And(left, right) => {
                let left = dnf(left)?;
                let right = dnf(right)?;
                let capacity = left.len().checked_mul(right.len())?;
                if capacity > 4096 {
                    return None;
                }
                let mut branches = Vec::with_capacity(capacity);
                for left_branch in &left {
                    for right_branch in &right {
                        let mut branch = left_branch.clone();
                        branch.extend(right_branch.iter().cloned());
                        branches.push(branch);
                    }
                }
                Some(branches)
            }
            Filter::Or(left, right) => {
                let mut branches = dnf(left)?;
                branches.extend(dnf(right)?);
                (branches.len() <= 4096).then_some(branches)
            }
            _ => Some(vec![vec![filter.clone()]]),
        }
    }

    let branches = dnf(filter)?;
    let mut result = HashSet::new();
    for branch in branches {
        let branch_filter = branch
            .into_iter()
            .reduce(|left, right| Filter::And(Box::new(left), Box::new(right)))?;
        let mut selected: Option<HashSet<SerializableRowKey>> = None;
        for range_index in 0..key_columns.len() {
            let candidate = if range_index == 0 {
                serializable_filter_integer_ranges(
                    &branch_filter,
                    &key_columns[0].0,
                    key_columns[0].1,
                )
                .map(|ranges| {
                    ranges
                        .into_iter()
                        .filter_map(|mut key| {
                            if key.len() != 1 {
                                return None;
                            }
                            match key.pop()? {
                                CascadeValueKey::IntegerRange { lower, upper } => {
                                    Some(vec![CascadeValueKey::CompositePrefixRange {
                                        prefix: Vec::new(),
                                        suffix_len: key_columns.len() - 1,
                                        lower,
                                        upper,
                                    }])
                                }
                                _ => None,
                            }
                        })
                        .collect()
                })
            } else {
                serializable_filter_composite_prefix_integer_ranges(
                    &branch_filter,
                    &key_columns[..=range_index],
                )
                .map(|ranges| {
                    ranges
                        .into_iter()
                        .filter_map(|mut key| {
                            if key.len() != 1 {
                                return None;
                            }
                            match key.pop()? {
                                CascadeValueKey::CompositePrefixRange {
                                    prefix,
                                    lower,
                                    upper,
                                    ..
                                } => Some(vec![CascadeValueKey::CompositePrefixRange {
                                    prefix,
                                    suffix_len: key_columns.len() - range_index - 1,
                                    lower,
                                    upper,
                                }]),
                                _ => None,
                            }
                        })
                        .collect()
                })
            };
            if candidate.is_some() {
                selected = candidate;
            }
        }
        let branch_ranges = selected?;
        result.extend(branch_ranges);
        if result.len() > 4096 {
            return None;
        }
    }
    Some(result)
}

fn serializable_filter_composite_prefix_integer_ranges(
    filter: &Filter,
    primary_keys: &[(String, i32)],
) -> Option<HashSet<SerializableRowKey>> {
    if primary_keys.len() < 2
        || !matches!(
            primary_keys.last()?.1,
            TAG_BYTE | TAG_SHORT | TAG_INT | TAG_LONG | TAG_DATE | TAG_TIMESTAMP
        )
    {
        return None;
    }

    fn key(value: &Scalar, tag: i32) -> Option<CascadeValueKey> {
        match (tag, value) {
            (TAG_BYTE, Scalar::Int(value)) => Some(CascadeValueKey::Byte(*value as i8)),
            (TAG_SHORT, Scalar::Int(value)) => Some(CascadeValueKey::Short(*value as i16)),
            (TAG_CHAR, Scalar::Int(value)) => Some(CascadeValueKey::Char(*value as u16)),
            (TAG_INT, Scalar::Long(value)) => Some(CascadeValueKey::Int(*value as i32)),
            (TAG_LONG, Scalar::Int(value)) => Some(CascadeValueKey::Long(i64::from(*value))),
            (TAG_DATE, _) => qdb_sql::date_from_literal(value)
                .ok()
                .flatten()
                .map(CascadeValueKey::Date),
            (TAG_TIMESTAMP, _) => qdb_sql::timestamp_from_literal(value)
                .ok()
                .flatten()
                .map(CascadeValueKey::Timestamp),
            _ => Some(CascadeValueKey::from(value)),
        }
    }

    fn number(value: &Scalar, tag: i32) -> Option<i128> {
        match tag {
            TAG_DATE => qdb_sql::date_from_literal(value)
                .ok()
                .flatten()
                .map(i128::from),
            TAG_TIMESTAMP => qdb_sql::timestamp_from_literal(value)
                .ok()
                .flatten()
                .map(i128::from),
            _ => match value {
                Scalar::Byte(value) => Some(i128::from(*value)),
                Scalar::Short(value) => Some(i128::from(*value)),
                Scalar::Int(value) => Some(i128::from(*value)),
                Scalar::Long(value) => Some(i128::from(*value)),
                _ => None,
            },
        }
    }

    type Range = (Option<(i128, bool)>, Option<(i128, bool)>);
    fn intersect(left: Range, right: Range) -> Option<Range> {
        let lower = match (left.0, right.0) {
            (Some(a), Some(b)) if a.0 > b.0 => Some(a),
            (Some(a), Some(b)) if b.0 > a.0 => Some(b),
            (Some(a), Some(b)) => Some((a.0, a.1 && b.1)),
            (Some(bound), None) | (None, Some(bound)) => Some(bound),
            (None, None) => None,
        };
        let upper = match (left.1, right.1) {
            (Some(a), Some(b)) if a.0 < b.0 => Some(a),
            (Some(a), Some(b)) if b.0 < a.0 => Some(b),
            (Some(a), Some(b)) => Some((a.0, a.1 && b.1)),
            (Some(bound), None) | (None, Some(bound)) => Some(bound),
            (None, None) => None,
        };
        match (lower, upper) {
            (Some((low, low_inclusive)), Some((high, high_inclusive)))
                if low > high || (low == high && !(low_inclusive && high_inclusive)) =>
            {
                None
            }
            _ => Some((lower, upper)),
        }
    }

    fn collect_ranges(filter: &Filter, column: &str, tag: i32) -> Option<Vec<Range>> {
        match filter {
            Filter::Compare {
                column: filter_column,
                op,
                literal,
            } if filter_column
                .rsplit('.')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(column)) =>
            {
                let value = number(literal, tag)?;
                Some(vec![match op {
                    CmpOp::Eq => (Some((value, true)), Some((value, true))),
                    CmpOp::Gt => (Some((value, false)), None),
                    CmpOp::GtEq => (Some((value, true)), None),
                    CmpOp::Lt => (None, Some((value, false))),
                    CmpOp::LtEq => (None, Some((value, true))),
                    CmpOp::NotEq => return None,
                }])
            }
            Filter::Between {
                column: filter_column,
                low,
                high,
                negated: false,
            } if filter_column
                .rsplit('.')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(column)) =>
            {
                Some(vec![(
                    Some((number(low, tag)?, true)),
                    Some((number(high, tag)?, true)),
                )])
            }
            Filter::And(left, right) => {
                match (
                    collect_ranges(left, column, tag),
                    collect_ranges(right, column, tag),
                ) {
                    (Some(left), Some(right)) => Some(
                        left.iter()
                            .flat_map(|left| {
                                right.iter().filter_map(|right| intersect(*left, *right))
                            })
                            .collect(),
                    ),
                    (Some(ranges), None) | (None, Some(ranges)) => Some(ranges),
                    (None, None) => None,
                }
            }
            Filter::Or(left, right) => {
                let mut ranges = collect_ranges(left, column, tag)?;
                ranges.extend(collect_ranges(right, column, tag)?);
                Some(ranges)
            }
            _ => None,
        }
    }

    let columns = primary_keys
        .iter()
        .map(|(name, _)| name.to_ascii_lowercase())
        .collect::<Vec<_>>();
    let mut terms = Vec::new();
    fn flatten<'a>(filter: &'a Filter, terms: &mut Vec<&'a Filter>) {
        if let Filter::And(left, right) = filter {
            flatten(left, terms);
            flatten(right, terms);
        } else {
            terms.push(filter);
        }
    }
    flatten(filter, &mut terms);

    let column_index = |column: &str| {
        let name = column.rsplit('.').next().unwrap_or(column);
        columns
            .iter()
            .position(|key| name.eq_ignore_ascii_case(key))
    };
    let mut prefix_values = Vec::<HashSet<CascadeValueKey>>::new();
    for (index, (_, tag)) in primary_keys[..primary_keys.len() - 1].iter().enumerate() {
        let mut values: Option<HashSet<CascadeValueKey>> = None;
        for term in &terms {
            let candidates = match term {
                Filter::Compare {
                    column,
                    op: CmpOp::Eq,
                    literal,
                } if column_index(column) == Some(index) => {
                    Some(HashSet::from([key(literal, *tag)?]))
                }
                Filter::InList {
                    column,
                    items,
                    negated: false,
                    ..
                } if column_index(column) == Some(index) => Some(
                    items
                        .iter()
                        .map(|value| key(value, *tag))
                        .collect::<Option<HashSet<_>>>()?,
                ),
                _ => None,
            };
            if let Some(candidates) = candidates {
                values = Some(match values {
                    Some(current) => current.intersection(&candidates).cloned().collect(),
                    None => candidates,
                });
            }
        }
        let values = values?;
        if values.is_empty() {
            return Some(HashSet::new());
        }
        prefix_values.push(values);
    }

    let last_index = primary_keys.len() - 1;
    let mut ranges = Vec::new();
    let mut has_range = false;
    for term in &terms {
        let column = primary_keys.get(last_index).map(|key| key.0.as_str())?;
        let tag = primary_keys.get(last_index)?.1;
        if let Some(term_ranges) = collect_ranges(term, column, tag) {
            ranges = if !has_range {
                has_range = true;
                term_ranges
            } else {
                ranges
                    .iter()
                    .flat_map(|current| {
                        term_ranges
                            .iter()
                            .filter_map(|range| intersect(*current, *range))
                    })
                    .collect()
            };
        }
    }
    if !has_range {
        return None;
    }
    if ranges.is_empty() {
        return Some(HashSet::new());
    }

    let mut prefixes = HashSet::from([Vec::new()]);
    for values in prefix_values {
        let capacity = prefixes.len().checked_mul(values.len())?;
        if capacity.checked_mul(ranges.len())? > 4096 {
            return None;
        }
        let mut expanded = HashSet::with_capacity(capacity);
        for prefix in &prefixes {
            for value in &values {
                let mut next = prefix.clone();
                next.push(value.clone());
                expanded.insert(next);
            }
        }
        prefixes = expanded;
    }
    Some(
        prefixes
            .into_iter()
            .flat_map(|prefix| {
                ranges.iter().map(move |(lower, upper)| {
                    vec![CascadeValueKey::CompositePrefixRange {
                        prefix: prefix.clone(),
                        suffix_len: 0,
                        lower: *lower,
                        upper: *upper,
                    }]
                })
            })
            .collect(),
    )
}

fn serializable_path_exists(
    edges: &HashMap<u64, HashSet<u64>>,
    from: u64,
    target: u64,
    visited: &mut HashSet<u64>,
) -> bool {
    if from == target {
        return true;
    }
    if !visited.insert(from) {
        return false;
    }
    edges.get(&from).is_some_and(|next| {
        next.iter()
            .any(|id| serializable_path_exists(edges, *id, target, visited))
    })
}

fn serializable_would_cycle(
    id: u64,
    writes: &HashSet<OsString>,
    write_rows: &SerializableRowSets,
) -> bool {
    let state = SERIALIZABLE_STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(current) = state.transactions.iter().find(|tx| tx.id == id) else {
        return true;
    };
    let finish_order = state.clock + 1;
    let mut edges = state
        .transactions
        .iter()
        .map(|tx| (tx.id, tx.edges.clone()))
        .collect::<HashMap<_, _>>();
    for peer in &state.transactions {
        if peer.id == id || peer.database != current.database {
            continue;
        }
        let overlaps =
            peer.started < finish_order && current.started < peer.finished.unwrap_or(u64::MAX);
        if !overlaps {
            continue;
        }
        if serializable_access_conflict(
            &peer.reads,
            &peer.read_rows,
            peer.reads_all,
            writes,
            write_rows,
        ) {
            edges.entry(peer.id).or_default().insert(id);
        }
        if peer.finished.is_some()
            && serializable_access_conflict(
                &current.reads,
                &current.read_rows,
                current.reads_all,
                &peer.writes,
                &peer.write_rows,
            )
        {
            edges.entry(id).or_default().insert(peer.id);
        }
    }
    edges.get(&id).is_some_and(|next| {
        next.iter()
            .any(|next_id| serializable_path_exists(&edges, *next_id, id, &mut HashSet::new()))
    })
}

fn serializable_finish_commit(id: u64, writes: HashSet<OsString>, write_rows: SerializableRowSets) {
    let mut state = SERIALIZABLE_STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.clock += 1;
    let finished = state.clock;
    let Some(index) = state.transactions.iter().position(|tx| tx.id == id) else {
        return;
    };
    let database = state.transactions[index].database.clone();
    state.transactions[index].finished = Some(finished);
    state.transactions[index].writes = writes;
    state.transactions[index].write_rows = write_rows;
    let current_started = state.transactions[index].started;
    let current_reads = state.transactions[index].reads.clone();
    let current_read_rows = state.transactions[index].read_rows.clone();
    let current_reads_all = state.transactions[index].reads_all;
    let current_writes = state.transactions[index].writes.clone();
    let current_write_rows = state.transactions[index].write_rows.clone();
    for peer_index in 0..state.transactions.len() {
        if peer_index == index {
            continue;
        }
        let peer = &state.transactions[peer_index];
        if peer.database != database {
            continue;
        }
        let peer_id = peer.id;
        let peer_started = peer.started;
        let peer_finished = peer.finished;
        let peer_reads = peer.reads.clone();
        let peer_read_rows = peer.read_rows.clone();
        let peer_reads_all = peer.reads_all;
        let peer_writes = peer.writes.clone();
        let peer_write_rows = peer.write_rows.clone();
        let overlaps =
            peer_started < finished && current_started < peer_finished.unwrap_or(u64::MAX);
        if !overlaps {
            continue;
        }
        let peer_to_current = serializable_access_conflict(
            &peer_reads,
            &peer_read_rows,
            peer_reads_all,
            &current_writes,
            &current_write_rows,
        );
        let current_to_peer = peer_finished.is_some()
            && serializable_access_conflict(
                &current_reads,
                &current_read_rows,
                current_reads_all,
                &peer_writes,
                &peer_write_rows,
            );
        if peer_to_current {
            state.transactions[peer_index].edges.insert(id);
        }
        if current_to_peer {
            state.transactions[index].edges.insert(peer_id);
        }
    }
    let active_starts = state
        .transactions
        .iter()
        .filter(|tx| tx.database == database && tx.finished.is_none())
        .map(|tx| tx.started)
        .min();
    let removable = state
        .transactions
        .iter()
        .filter(|tx| {
            tx.database == database
                && tx
                    .finished
                    .is_some_and(|end| active_starts.is_none_or(|start| end <= start))
        })
        .map(|tx| tx.id)
        .collect::<HashSet<_>>();
    state.transactions.retain(|tx| !removable.contains(&tx.id));
    for transaction in &mut state.transactions {
        transaction
            .edges
            .retain(|target| !removable.contains(target));
    }
}

fn serializable_abort(id: u64) {
    let mut state = SERIALIZABLE_STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state.transactions.retain(|tx| tx.id != id);
    for transaction in &mut state.transactions {
        transaction.edges.remove(&id);
    }
}

#[derive(Clone, Default, Eq, PartialEq)]
struct SchemaOptions {
    default_expr: Option<String>,
    not_null: bool,
    primary_key: bool,
    primary_key_name: Option<String>,
    primary_key_deferrable: bool,
    primary_key_initially_deferred: bool,
    primary_key_deferred: bool,
    unique: bool,
    unique_name: Option<String>,
    unique_deferrable: bool,
    unique_initially_deferred: bool,
    unique_deferred: bool,
    reference: Option<String>,
    reference_name: Option<String>,
    on_delete_cascade: bool,
    on_update_cascade: bool,
    reference_deferrable: bool,
    reference_initially_deferred: bool,
    reference_deferred: bool,
}

impl SchemaOptions {
    fn is_empty(&self) -> bool {
        self.default_expr.is_none()
            && !self.not_null
            && !self.primary_key
            && self.primary_key_name.is_none()
            && !self.primary_key_deferrable
            && !self.primary_key_initially_deferred
            && !self.primary_key_deferred
            && !self.unique
            && self.unique_name.is_none()
            && !self.unique_deferrable
            && !self.unique_initially_deferred
            && !self.unique_deferred
            && self.reference.is_none()
            && self.reference_name.is_none()
            && !self.on_delete_cascade
            && !self.on_update_cascade
            && !self.reference_deferrable
            && !self.reference_initially_deferred
            && !self.reference_deferred
    }
}

struct ReferenceDefinition {
    target: String,
    on_delete_cascade: bool,
    on_update_cascade: bool,
    deferrable: bool,
    initially_deferred: bool,
}

fn is_transaction_batch(statements: &[&str]) -> bool {
    statements.len() >= 2
        && is_transaction_begin(statements[0])
        && (is_transaction_commit(statements[statements.len() - 1])
            || is_transaction_rollback(statements[statements.len() - 1]))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TransactionIsolation {
    ReadCommitted,
    RepeatableRead,
    Serializable,
}

#[derive(Clone, Copy)]
struct TransactionDefaults {
    isolation: TransactionIsolation,
    read_only: bool,
    deferrable: bool,
}

#[derive(Clone, Copy)]
struct TransactionOptions {
    isolation: Option<TransactionIsolation>,
    read_only: Option<bool>,
    deferrable: Option<bool>,
}

#[derive(Clone, Copy)]
enum DefaultTransactionParameter {
    Isolation,
    ReadOnly,
    Deferrable,
}

#[derive(Clone, Copy)]
enum DefaultTransactionValue {
    Default,
    Isolation(TransactionIsolation),
    Boolean(bool),
}

struct ParsedDefaultTransactionSetting {
    parameter: DefaultTransactionParameter,
    value: DefaultTransactionValue,
    local: bool,
}

pub struct SimpleQueryMessageResult {
    pub completed: Vec<(String, QueryResult)>,
    pub error: Option<Error>,
}

fn parse_transaction_begin(sql: &str) -> Option<TransactionOptions> {
    let raw = sql.trim().trim_end_matches(';').trim().to_ascii_lowercase();
    if raw.trim_end().ends_with(',') || raw.contains(",,") {
        return None;
    }
    let normalized = raw.replace(',', " ");
    let words = normalized.split_whitespace().collect::<Vec<_>>();
    let mut index = 0;
    match *words.get(index)? {
        "begin" | "start" => {}
        _ => return None,
    }
    if words[index] == "start" {
        index += 1;
        if *words.get(index)? != "transaction" {
            return None;
        }
    }
    index += 1;
    if words
        .get(index)
        .is_some_and(|word| matches!(*word, "work" | "transaction"))
    {
        index += 1;
    }
    let mut options = TransactionOptions {
        isolation: None,
        read_only: None,
        deferrable: None,
    };
    let mut isolation_seen = false;
    let mut access_seen = false;
    let mut deferrable_seen = false;
    while let Some(word) = words.get(index).copied() {
        index += 1;
        match word {
            "isolation" if !isolation_seen && words.get(index) == Some(&"level") => {
                index += 1;
                options.isolation = Some(match words.get(index).copied()? {
                    "read" => {
                        index += 1;
                        match words.get(index).copied()? {
                            "uncommitted" | "committed" => {
                                index += 1;
                                TransactionIsolation::ReadCommitted
                            }
                            _ => return None,
                        }
                    }
                    "repeatable" if words.get(index + 1) == Some(&"read") => {
                        index += 2;
                        TransactionIsolation::RepeatableRead
                    }
                    "serializable" => {
                        index += 1;
                        TransactionIsolation::Serializable
                    }
                    _ => return None,
                });
                isolation_seen = true;
            }
            "read" if !access_seen => {
                options.read_only = Some(match words.get(index).copied()? {
                    "only" => {
                        index += 1;
                        true
                    }
                    "write" => {
                        index += 1;
                        false
                    }
                    _ => return None,
                });
                access_seen = true;
            }
            "not" if !deferrable_seen && words.get(index) == Some(&"deferrable") => {
                index += 1;
                options.deferrable = Some(false);
                deferrable_seen = true;
            }
            "deferrable" if !deferrable_seen => {
                options.deferrable = Some(true);
                deferrable_seen = true;
            }
            _ => return None,
        }
    }
    Some(options)
}

fn is_transaction_begin(sql: &str) -> bool {
    parse_transaction_begin(sql).is_some()
}

/// Returns `(rollback, chain)` for PostgreSQL's transaction-boundary chaining
/// syntax. `AND NO CHAIN` is a valid boundary but does not start a new block.
fn parse_transaction_chain(sql: &str) -> Option<(bool, bool)> {
    let normalized = sql.trim().trim_end_matches(';').trim().to_ascii_lowercase();
    let words = normalized.split_whitespace().collect::<Vec<_>>();
    let rollback = match *words.first()? {
        "commit" | "end" => false,
        "rollback" => true,
        _ => return None,
    };
    let mut index = 1;
    if words
        .get(index)
        .is_some_and(|word| matches!(*word, "work" | "transaction"))
    {
        index += 1;
    }
    if words.get(index) != Some(&"and") {
        return None;
    }
    index += 1;
    let chain = if words.get(index) == Some(&"no") {
        index += 1;
        false
    } else {
        true
    };
    if words.get(index) != Some(&"chain") || index + 1 != words.len() {
        return None;
    }
    Some((rollback, chain))
}

fn is_set_transaction(sql: &str) -> bool {
    sql.trim_start()
        .to_ascii_lowercase()
        .starts_with("set transaction")
}

fn is_set_constraints(sql: &str) -> bool {
    sql.trim_start()
        .to_ascii_lowercase()
        .starts_with("set constraints")
}

fn parse_lock_timeout_setting(sql: &str) -> Option<Result<(Duration, bool), Error>> {
    let normalized = sql.trim().trim_end_matches(';').trim();
    let lower = normalized.to_ascii_lowercase();
    if lower == "reset lock_timeout" {
        return Some(Ok((Duration::ZERO, false)));
    }
    let setting = lower.strip_prefix("set ")?;
    let (setting, local) = if let Some(setting) = setting.strip_prefix("local ") {
        (setting, true)
    } else if let Some(setting) = setting.strip_prefix("session ") {
        (setting, false)
    } else {
        (setting, false)
    };
    let setting = setting.trim();
    let (name, value) = setting.split_once('=').or_else(|| {
        let (name, value) = setting.split_once(" to ")?;
        Some((name, value))
    })?;
    if !name.trim().eq_ignore_ascii_case("lock_timeout") {
        return None;
    }
    let value = value.trim();
    let value = if value.len() >= 2
        && ((value.starts_with('\'') && value.ends_with('\''))
            || (value.starts_with('"') && value.ends_with('"')))
    {
        &value[1..value.len() - 1]
    } else {
        value
    };
    if value.eq_ignore_ascii_case("default") {
        return Some(Ok((Duration::ZERO, local)));
    }
    let compact = value
        .chars()
        .filter(|character| !character.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    let (digits, multiplier) = if let Some(value) = compact.strip_suffix("ms") {
        (value, 1_u64)
    } else if let Some(value) = compact.strip_suffix('s') {
        (value, 1_000)
    } else if let Some(value) = compact.strip_suffix("min") {
        (value, 60_000)
    } else if let Some(value) = compact.strip_suffix('h') {
        (value, 3_600_000)
    } else {
        (compact.as_str(), 1)
    };
    Some(
        digits
            .parse::<u64>()
            .ok()
            .and_then(|value| value.checked_mul(multiplier))
            .map(Duration::from_millis)
            .map(|timeout| (timeout, local))
            .ok_or_else(|| {
                Error::with_sqlstate("22023", "invalid value for parameter \"lock_timeout\"")
            }),
    )
}

fn parse_default_transaction_setting(
    sql: &str,
) -> Option<Result<ParsedDefaultTransactionSetting, Error>> {
    let normalized = sql.trim().trim_end_matches(';').trim();
    let lower = normalized.to_ascii_lowercase();
    let (parameter_name, value, local) = if let Some(name) = lower.strip_prefix("reset ") {
        (name.trim(), "default", false)
    } else {
        let setting = lower.strip_prefix("set ")?;
        let (setting, local) = if let Some(setting) = setting.strip_prefix("local ") {
            (setting, true)
        } else if let Some(setting) = setting.strip_prefix("session ") {
            (setting, false)
        } else {
            (setting, false)
        };
        let (name, value) = setting
            .split_once('=')
            .or_else(|| setting.split_once(" to "))?;
        (name.trim(), value.trim(), local)
    };
    let parameter = match parameter_name {
        "default_transaction_isolation" => DefaultTransactionParameter::Isolation,
        "default_transaction_read_only" => DefaultTransactionParameter::ReadOnly,
        "default_transaction_deferrable" => DefaultTransactionParameter::Deferrable,
        _ => return None,
    };
    let value = value.trim();
    let value = value
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''))
        .unwrap_or(value)
        .trim();
    let value = if value.eq_ignore_ascii_case("default") {
        Ok(DefaultTransactionValue::Default)
    } else {
        let lower = value.to_ascii_lowercase();
        match parameter {
            DefaultTransactionParameter::Isolation => match lower.as_str() {
                "read uncommitted" | "read committed" => Ok(DefaultTransactionValue::Isolation(
                    TransactionIsolation::ReadCommitted,
                )),
                "repeatable read" => Ok(DefaultTransactionValue::Isolation(
                    TransactionIsolation::RepeatableRead,
                )),
                "serializable" => Ok(DefaultTransactionValue::Isolation(
                    TransactionIsolation::Serializable,
                )),
                _ => Err(()),
            },
            DefaultTransactionParameter::ReadOnly | DefaultTransactionParameter::Deferrable => {
                let parsed = match lower.as_str() {
                    "on" | "true" | "yes" | "1" => Some(true),
                    "off" | "false" | "no" | "0" => Some(false),
                    _ => None,
                };
                parsed.map(DefaultTransactionValue::Boolean).ok_or(())
            }
        }
    }
    .map_err(|()| {
        Error::with_sqlstate(
            "22023",
            format!("invalid value for parameter \"{parameter_name}\""),
        )
    });
    Some(value.map(|value| ParsedDefaultTransactionSetting {
        parameter,
        value,
        local,
    }))
}

fn is_show_lock_timeout(sql: &str) -> bool {
    sql.trim()
        .trim_end_matches(';')
        .trim()
        .eq_ignore_ascii_case("show lock_timeout")
}

fn show_transaction_setting(sql: &str) -> Option<&'static str> {
    let setting = sql.trim().trim_end_matches(';').trim();
    [
        ("show transaction_isolation", "transaction_isolation"),
        ("show transaction_read_only", "transaction_read_only"),
        ("show transaction_deferrable", "transaction_deferrable"),
        (
            "show default_transaction_isolation",
            "default_transaction_isolation",
        ),
        (
            "show default_transaction_read_only",
            "default_transaction_read_only",
        ),
        (
            "show default_transaction_deferrable",
            "default_transaction_deferrable",
        ),
    ]
    .into_iter()
    .find_map(|(command, setting_name)| {
        setting
            .eq_ignore_ascii_case(command)
            .then_some(setting_name)
    })
}

fn transaction_isolation_name(isolation: TransactionIsolation) -> &'static str {
    match isolation {
        TransactionIsolation::ReadCommitted => "read committed",
        TransactionIsolation::RepeatableRead => "repeatable read",
        TransactionIsolation::Serializable => "serializable",
    }
}

fn apply_default_transaction_value(
    mut defaults: TransactionDefaults,
    parameter: DefaultTransactionParameter,
    value: DefaultTransactionValue,
    reset_to: TransactionDefaults,
) -> TransactionDefaults {
    match (parameter, value) {
        (DefaultTransactionParameter::Isolation, DefaultTransactionValue::Isolation(value)) => {
            defaults.isolation = value;
        }
        (DefaultTransactionParameter::Isolation, DefaultTransactionValue::Default) => {
            defaults.isolation = reset_to.isolation;
        }
        (DefaultTransactionParameter::ReadOnly, DefaultTransactionValue::Boolean(value)) => {
            defaults.read_only = value;
        }
        (DefaultTransactionParameter::ReadOnly, DefaultTransactionValue::Default) => {
            defaults.read_only = reset_to.read_only;
        }
        (DefaultTransactionParameter::Deferrable, DefaultTransactionValue::Boolean(value)) => {
            defaults.deferrable = value;
        }
        (DefaultTransactionParameter::Deferrable, DefaultTransactionValue::Default) => {
            defaults.deferrable = reset_to.deferrable;
        }
        _ => unreachable!("parameter parser validates setting value types"),
    }
    defaults
}

fn format_lock_timeout(timeout: Duration) -> String {
    if timeout.is_zero() {
        "0".to_owned()
    } else {
        format!("{}ms", timeout.as_millis())
    }
}

struct CurrentSettingProjection {
    setting: String,
    alias: String,
    has_from: bool,
    has_missing_ok: bool,
    call_end: usize,
}

fn current_setting_projection(sql: &str) -> Option<CurrentSettingProjection> {
    let normalized = sql.trim().trim_end_matches(';').trim();
    let select = normalized.get(..6)?;
    if !select.eq_ignore_ascii_case("select") {
        return None;
    }
    let after_select = normalized.get(6..)?;
    let expression_offset = 6 + after_select.len() - after_select.trim_start().len();
    let expression = after_select.trim_start();
    let expression_lower = expression.to_ascii_lowercase();
    let close = expression_lower.find(')')?;
    let call = expression_lower[..=close]
        .chars()
        .filter(|character| !character.is_ascii_whitespace())
        .collect::<String>();
    let (_function, arguments) = ["current_setting(", "pg_catalog.current_setting("]
        .into_iter()
        .find_map(|function| call.strip_prefix(function).map(|args| (function, args)))?;
    let arguments = arguments.strip_suffix(')')?;
    let mut args = arguments.split(',');
    let setting = args.next()?.trim_matches('\'').to_owned();
    let supported = [
        "lock_timeout",
        "transaction_isolation",
        "transaction_read_only",
        "transaction_deferrable",
        "default_transaction_isolation",
        "default_transaction_read_only",
        "default_transaction_deferrable",
    ];
    let missing_ok = args.next().map(str::trim);
    if args.next().is_some()
        || missing_ok.is_some_and(|value| !matches!(value, "true" | "false"))
        || !supported.contains(&setting.as_str())
    {
        return None;
    }
    let mut suffix = expression[close + 1..].trim();
    let mut alias = "current_setting".to_owned();
    let words = suffix.split_whitespace().collect::<Vec<_>>();
    if words
        .first()
        .is_some_and(|word| word.eq_ignore_ascii_case("as"))
    {
        if words.len() < 2 {
            return None;
        }
        alias = words[1].trim_matches('"').to_owned();
        suffix = suffix[suffix.find(words[1])? + words[1].len()..].trim();
    } else if !words.is_empty() && !words[0].eq_ignore_ascii_case("from") {
        alias = words[0].trim_matches('"').to_owned();
        suffix = suffix[suffix.find(words[0])? + words[0].len()..].trim();
    }
    let has_from = suffix
        .split_whitespace()
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("from"));
    if !has_from && !suffix.is_empty() {
        return None;
    }
    Some(CurrentSettingProjection {
        setting,
        alias,
        has_from,
        has_missing_ok: missing_ok.is_some(),
        call_end: expression_offset + close + 1,
    })
}

fn normalize_current_setting(sql: &str) -> Option<String> {
    let projection = current_setting_projection(sql)?;
    let trimmed = sql.trim();
    let mut normalized = trimmed.to_owned();
    if projection.has_missing_ok {
        let close = projection.call_end.checked_sub(1)?;
        let comma = normalized.get(..close)?.rfind(',')?;
        normalized.replace_range(comma..close, "");
    }
    let lower = normalized.to_ascii_lowercase();
    if let Some(start) = lower.find("pg_catalog.current_setting(") {
        let end = start + "pg_catalog.current_setting".len();
        normalized.replace_range(start..end, "current_setting");
    }
    (normalized != trimmed).then_some(normalized)
}

fn apply_current_setting_value(result: &mut QueryResult, value: &str) {
    if result.columns.is_empty() {
        return;
    }
    let column = 0;
    let value = Scalar::Text(value.to_owned());
    for row in &mut result.rows {
        if let Some(cell) = row.get_mut(column) {
            *cell = value.clone();
        }
    }
}

fn execute_session_query(
    data_dir: &Path,
    sql: &str,
    timeout: Duration,
    current_setting_value: Option<String>,
) -> Result<QueryResult, Error> {
    if let Some(projection) = current_setting_projection(sql) {
        if !projection.has_from {
            let value = current_setting_value.unwrap_or_else(|| format_lock_timeout(timeout));
            return Ok(QueryResult {
                columns: vec![projection.alias],
                column_types: vec![qdb_types::TAG_STRING],
                timestamp_index: -1,
                rows: vec![vec![Scalar::Text(value)]],
            });
        }
        let normalized = normalize_current_setting(sql);
        let mut result = execute(data_dir, normalized.as_deref().unwrap_or(sql))?;
        if let Some(value) = current_setting_value {
            apply_current_setting_value(&mut result, &value);
        }
        return Ok(result);
    }
    execute(data_dir, sql)
}

fn parse_set_constraints(sql: &str) -> Result<Option<ParsedSetConstraints>, Error> {
    const PREFIX: &str = "set constraints";
    let normalized = sql.trim().trim_end_matches(';').trim();
    if normalized.len() < PREFIX.len()
        || !normalized
            .get(..PREFIX.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(PREFIX))
    {
        return Ok(None);
    }
    let suffix = normalized[PREFIX.len()..].trim();
    let (targets, timing) = suffix
        .rsplit_once(char::is_whitespace)
        .ok_or_else(|| Error::new("SET CONSTRAINTS requires DEFERRED or IMMEDIATE"))?;
    let timing = if timing.eq_ignore_ascii_case("deferred") {
        ConstraintTiming::Deferred
    } else if timing.eq_ignore_ascii_case("immediate") {
        ConstraintTiming::Immediate
    } else {
        return Err(Error::new("SET CONSTRAINTS requires DEFERRED or IMMEDIATE"));
    };
    if targets.eq_ignore_ascii_case("all") {
        return Ok(Some(ParsedSetConstraints {
            targets: None,
            timing,
        }));
    }
    let names = split_top_level(targets, b',')?
        .into_iter()
        .map(|target| {
            let target = target.trim();
            let (first, mut end) = read_identifier(target, 0)?;
            let name = if target.as_bytes().get(end) == Some(&b'.') {
                if !first.eq_ignore_ascii_case("public") {
                    return Err(Error::new(format!(
                        "schema `{first}` does not exist in SET CONSTRAINTS"
                    )));
                }
                let (name, name_end) = read_identifier(target, end + 1)?;
                end = name_end;
                name
            } else {
                first
            };
            if !target[end..].trim().is_empty() {
                return Err(Error::new("invalid SET CONSTRAINTS name"));
            }
            Ok(name.to_ascii_lowercase())
        })
        .collect::<Result<Vec<_>, Error>>()?;
    if names.is_empty() {
        return Err(Error::new("SET CONSTRAINTS requires a constraint name"));
    }
    Ok(Some(ParsedSetConstraints {
        targets: Some(names),
        timing,
    }))
}

fn parse_set_transaction(sql: &str) -> Option<TransactionOptions> {
    let normalized = sql.trim().trim_end_matches(';').trim();
    let options = normalized.get("set transaction".len()..)?.trim();
    if !normalized
        .get(.."set transaction".len())?
        .eq_ignore_ascii_case("set transaction")
        || options.is_empty()
    {
        return None;
    }
    parse_transaction_begin(&format!("BEGIN {options}"))
}

fn is_set_session_characteristics(sql: &str) -> bool {
    sql.trim_start()
        .to_ascii_lowercase()
        .starts_with("set session characteristics")
}

fn parse_set_session_characteristics(sql: &str) -> Option<TransactionOptions> {
    const PREFIX: &str = "set session characteristics as transaction";
    let normalized = sql.trim().trim_end_matches(';').trim();
    if normalized.len() <= PREFIX.len()
        || !normalized.get(..PREFIX.len())?.eq_ignore_ascii_case(PREFIX)
    {
        return None;
    }
    let options = normalized[PREFIX.len()..].trim();
    if options.is_empty() {
        return None;
    }
    parse_transaction_begin(&format!("BEGIN {options}"))
}

fn is_transaction_commit(sql: &str) -> bool {
    matches!(
        sql.trim()
            .trim_end_matches(';')
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "commit" | "commit work" | "commit transaction" | "end" | "end work" | "end transaction"
    ) || parse_transaction_chain(sql).is_some_and(|(rollback, _)| !rollback)
}

fn is_transaction_rollback(sql: &str) -> bool {
    matches!(
        sql.trim()
            .trim_end_matches(';')
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "rollback"
            | "rollback work"
            | "rollback transaction"
            | "abort"
            | "abort work"
            | "abort transaction"
    ) || parse_transaction_chain(sql).is_some_and(|(rollback, _)| rollback)
}

fn is_outer_transaction_boundary(sql: &str) -> bool {
    is_transaction_begin(sql) || is_transaction_commit(sql) || is_transaction_rollback(sql)
}

enum SavepointCommand {
    Create(String),
    RollbackTo(String),
    Release(String),
}

fn parse_savepoint_command(sql: &str) -> Result<Option<SavepointCommand>, Error> {
    let sql = sql.trim().trim_end_matches(';').trim();
    let lower = sql.to_ascii_lowercase();
    let mut at = 0;
    let command = if lower.starts_with("savepoint")
        && lower["savepoint".len()..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    {
        at = skip_space(sql, "savepoint".len());
        Some(0)
    } else if lower.starts_with("release")
        && lower["release".len()..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    {
        at = skip_space(sql, "release".len());
        if lower[at..].starts_with("savepoint")
            && lower[at + "savepoint".len()..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace)
        {
            at = skip_space(sql, at + "savepoint".len());
        }
        Some(2)
    } else if lower.starts_with("rollback")
        && lower["rollback".len()..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    {
        at = skip_space(sql, "rollback".len());
        if lower[at..].starts_with("work")
            && lower[at + "work".len()..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace)
        {
            at = skip_space(sql, at + "work".len());
        } else if lower[at..].starts_with("transaction")
            && lower[at + "transaction".len()..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace)
        {
            at = skip_space(sql, at + "transaction".len());
        }
        if !lower[at..].starts_with("to")
            || lower[at + "to".len()..]
                .chars()
                .next()
                .is_some_and(|ch| !ch.is_whitespace())
        {
            return Ok(None);
        }
        at = skip_space(sql, at + "to".len());
        if lower[at..].starts_with("savepoint")
            && lower[at + "savepoint".len()..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace)
        {
            at = skip_space(sql, at + "savepoint".len());
        }
        Some(1)
    } else {
        None
    };
    let Some(command) = command else {
        return Ok(None);
    };
    let name_start = skip_space(sql, at);
    let (mut name, end) = read_identifier(sql, name_start)?;
    if sql.as_bytes().get(name_start) != Some(&b'"') {
        name.make_ascii_lowercase();
    }
    if !sql[end..].trim().is_empty() {
        return Err(Error::new("unexpected trailing SAVEPOINT command text"));
    }
    Ok(Some(match command {
        0 => SavepointCommand::Create(name),
        1 => SavepointCommand::RollbackTo(name),
        _ => SavepointCommand::Release(name),
    }))
}

fn create_savepoint_snapshot(transaction_root: &Path) -> Result<PathBuf, Error> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::new(format!("system clock before Unix epoch: {error}")))?
        .as_nanos();
    let snapshot = transaction_root.join(format!(
        ".qdb-rust-savepoint-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&snapshot)
        .map_err(|error| Error::new(format!("cannot create SAVEPOINT snapshot: {error}")))?;
    if let Err(error) = copy_native_tree(&transaction_root.join("db"), &snapshot.join("db")) {
        let _ = fs::remove_dir_all(&snapshot);
        return Err(error);
    }
    Ok(snapshot)
}

fn restore_savepoint_snapshot(transaction_root: &Path, snapshot: &Path) -> Result<(), Error> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::new(format!("system clock before Unix epoch: {error}")))?
        .as_nanos();
    let restore = transaction_root.join(format!(".qdb-rust-restore-{nonce}"));
    let current = transaction_root.join("db");
    let previous = transaction_root.join(format!(".qdb-rust-savepoint-old-{nonce}"));
    fs::create_dir_all(&restore)
        .map_err(|error| Error::new(format!("cannot prepare SAVEPOINT rollback: {error}")))?;
    if let Err(error) = copy_native_tree(&snapshot.join("db"), &restore.join("db")) {
        let _ = fs::remove_dir_all(&restore);
        return Err(error);
    }
    fs::rename(&current, &previous).map_err(|error| {
        Error::new(format!(
            "cannot preserve transaction state for SAVEPOINT rollback: {error}"
        ))
    })?;
    if let Err(error) = fs::rename(restore.join("db"), &current) {
        let _ = fs::rename(&previous, &current);
        let _ = fs::remove_dir_all(&restore);
        return Err(Error::new(format!(
            "cannot restore SAVEPOINT state: {error}"
        )));
    }
    fs::remove_dir_all(&previous)
        .map_err(|error| Error::new(format!("cannot clean prior transaction state: {error}")))?;
    fs::remove_dir_all(&restore)
        .map_err(|error| Error::new(format!("cannot clean SAVEPOINT staging state: {error}")))
}

fn execute_transaction_batch(data_dir: &Path, statements: &[&str]) -> Result<QueryResult, Error> {
    if statements[1..statements.len() - 1]
        .iter()
        .any(|statement| is_outer_transaction_boundary(statement))
    {
        return Err(Error::new("nested transaction controls are unsupported"));
    }
    let mut session = Session::new();
    let mut result = empty_result();
    for statement in statements {
        let next = session.execute(data_dir, statement)?;
        if !is_transaction_commit(statement) && !is_transaction_rollback(statement) {
            result = next;
        }
    }
    if is_transaction_rollback(statements[statements.len() - 1]) {
        return Ok(empty_result());
    }
    Ok(result)
}

fn execute_unlocked(data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
    execute_unlocked_at(data_dir, sql, None)
}

fn execute_unlocked_at(
    data_dir: &Path,
    sql: &str,
    transaction_timestamp: Option<i64>,
) -> Result<QueryResult, Error> {
    let mut result = empty_result();
    for statement in split_statements(sql)? {
        result = execute_one_at(data_dir, statement, transaction_timestamp)?;
    }
    Ok(result)
}

fn execute_select(data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
    let normalized = normalize_quoted_identifiers(sql)?;
    if let Some(from_at) = select_one_from_position(&normalized) {
        let scan_sql = format!("SELECT * {}", &normalized[from_at..]);
        let mut result = execute_sql(data_dir, &scan_sql)?;
        result.columns = vec!["1".to_string()];
        result.column_types = vec![TAG_INT];
        result.timestamp_index = -1;
        result.rows = result.rows.iter().map(|_| vec![Scalar::Int(1)]).collect();
        return Ok(result);
    }
    execute_sql(data_dir, &normalized)
}

fn serializable_filter_point_keys(
    filter: &Filter,
    primary_keys: &[(String, i32)],
) -> Option<HashSet<SerializableRowKey>> {
    fn key(value: &Scalar, tag: i32) -> CascadeValueKey {
        match (tag, value) {
            (TAG_BYTE, Scalar::Int(value)) => CascadeValueKey::Byte(*value as i8),
            (TAG_SHORT, Scalar::Int(value)) => CascadeValueKey::Short(*value as i16),
            (TAG_CHAR, Scalar::Int(value)) => CascadeValueKey::Char(*value as u16),
            (TAG_INT, Scalar::Long(value)) => CascadeValueKey::Int(*value as i32),
            (TAG_LONG, Scalar::Int(value)) => CascadeValueKey::Long(i64::from(*value)),
            _ => CascadeValueKey::from(value),
        }
    }

    type Constraints = HashMap<usize, HashSet<CascadeValueKey>>;

    fn full_points(constraints: Constraints, width: usize) -> Option<HashSet<SerializableRowKey>> {
        if (0..width).any(|index| !constraints.contains_key(&index)) {
            return None;
        }
        let mut points = HashSet::from([Vec::new()]);
        for index in 0..width {
            let values = constraints.get(&index)?;
            if values.is_empty() {
                return Some(HashSet::new());
            }
            let capacity = points.len().checked_mul(values.len())?;
            if capacity > 4096 {
                return None;
            }
            let mut expanded = HashSet::with_capacity(capacity);
            for point in &points {
                for value in values {
                    let mut point = point.clone();
                    point.push(value.clone());
                    expanded.insert(point);
                }
            }
            points = expanded;
        }
        Some(points)
    }

    fn merge_and(mut left: Constraints, right: Constraints) -> Constraints {
        for (index, right_values) in right {
            left.entry(index)
                .and_modify(|left_values| {
                    *left_values = left_values.intersection(&right_values).cloned().collect();
                })
                .or_insert(right_values);
        }
        left
    }

    fn collect(filter: &Filter, primary_keys: &[(String, i32)]) -> Option<Constraints> {
        let column_index = |column: &str| {
            let name = column.rsplit('.').next().unwrap_or(column);
            primary_keys
                .iter()
                .position(|(primary_key, _)| name.eq_ignore_ascii_case(primary_key))
        };
        match filter {
            Filter::Compare {
                column,
                op: CmpOp::Eq,
                literal,
            } if column_index(column).is_some() => {
                let index = column_index(column)?;
                Some(HashMap::from([(
                    index,
                    HashSet::from([key(literal, primary_keys[index].1)]),
                )]))
            }
            Filter::InList {
                column,
                items,
                negated: false,
                ..
            } if column_index(column).is_some() => {
                let index = column_index(column)?;
                Some(HashMap::from([(
                    index,
                    items
                        .iter()
                        .map(|item| key(item, primary_keys[index].1))
                        .collect(),
                )]))
            }
            Filter::And(left, right) => {
                match (collect(left, primary_keys), collect(right, primary_keys)) {
                    (Some(left), Some(right)) => Some(merge_and(left, right)),
                    (Some(points), None) | (None, Some(points)) => Some(points),
                    (None, None) => None,
                }
            }
            Filter::Or(left, right) => {
                let left = full_points(collect(left, primary_keys)?, primary_keys.len())?;
                let right = full_points(collect(right, primary_keys)?, primary_keys.len())?;
                let mut points = HashMap::<usize, HashSet<CascadeValueKey>>::new();
                for point in left.union(&right) {
                    for (index, value) in point.iter().enumerate() {
                        points.entry(index).or_default().insert(value.clone());
                    }
                }
                Some(points)
            }
            _ => None,
        }
    }

    full_points(collect(filter, primary_keys)?, primary_keys.len())
}

fn serializable_filter_integer_ranges(
    filter: &Filter,
    primary_key: &str,
    primary_key_tag: i32,
) -> Option<HashSet<SerializableRowKey>> {
    if !matches!(
        primary_key_tag,
        TAG_BYTE | TAG_SHORT | TAG_INT | TAG_LONG | TAG_DATE | TAG_TIMESTAMP
    ) {
        return None;
    }
    fn numeric(value: &Scalar, tag: i32) -> Option<i128> {
        match tag {
            TAG_DATE => qdb_sql::date_from_literal(value)
                .ok()
                .flatten()
                .map(i128::from),
            TAG_TIMESTAMP => qdb_sql::timestamp_from_literal(value)
                .ok()
                .flatten()
                .map(i128::from),
            _ => match value {
                Scalar::Byte(value) => Some(i128::from(*value)),
                Scalar::Short(value) => Some(i128::from(*value)),
                Scalar::Int(value) => Some(i128::from(*value)),
                Scalar::Long(value) => Some(i128::from(*value)),
                _ => None,
            },
        }
    }
    type Range = (Option<(i128, bool)>, Option<(i128, bool)>);
    fn intersect(left: Range, right: Range) -> Option<Range> {
        let lower = match (left.0, right.0) {
            (Some(a), Some(b)) if a.0 > b.0 => Some(a),
            (Some(a), Some(b)) if b.0 > a.0 => Some(b),
            (Some(a), Some(b)) => Some((a.0, a.1 && b.1)),
            (Some(bound), None) | (None, Some(bound)) => Some(bound),
            (None, None) => None,
        };
        let upper = match (left.1, right.1) {
            (Some(a), Some(b)) if a.0 < b.0 => Some(a),
            (Some(a), Some(b)) if b.0 < a.0 => Some(b),
            (Some(a), Some(b)) => Some((a.0, a.1 && b.1)),
            (Some(bound), None) | (None, Some(bound)) => Some(bound),
            (None, None) => None,
        };
        let valid = match (lower, upper) {
            (Some((low, low_inclusive)), Some((high, high_inclusive))) => {
                low < high || (low == high && low_inclusive && high_inclusive)
            }
            _ => true,
        };
        valid.then_some((lower, upper))
    }
    fn collect(filter: &Filter, primary_key: &str, primary_key_tag: i32) -> Option<Vec<Range>> {
        let is_key = |column: &str| {
            column
                .rsplit('.')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(primary_key))
        };
        match filter {
            Filter::Compare {
                column,
                op,
                literal,
            } if is_key(column) => {
                let bound = numeric(literal, primary_key_tag)?;
                let range = match op {
                    CmpOp::Eq => (Some((bound, true)), Some((bound, true))),
                    CmpOp::Gt => (Some((bound, false)), None),
                    CmpOp::GtEq => (Some((bound, true)), None),
                    CmpOp::Lt => (None, Some((bound, false))),
                    CmpOp::LtEq => (None, Some((bound, true))),
                    CmpOp::NotEq => return None,
                };
                Some(vec![range])
            }
            Filter::Between {
                column,
                low,
                high,
                negated: false,
            } if is_key(column) => Some(vec![(
                Some((numeric(low, primary_key_tag)?, true)),
                Some((numeric(high, primary_key_tag)?, true)),
            )]),
            Filter::And(left, right) => {
                match (
                    collect(left, primary_key, primary_key_tag),
                    collect(right, primary_key, primary_key_tag),
                ) {
                    (Some(left), Some(right)) => Some(
                        left.iter()
                            .flat_map(|left| {
                                right.iter().filter_map(|right| intersect(*left, *right))
                            })
                            .collect(),
                    ),
                    (Some(ranges), None) | (None, Some(ranges)) => Some(ranges),
                    (None, None) => None,
                }
            }
            Filter::Or(left, right) => {
                let mut ranges = collect(left, primary_key, primary_key_tag)?;
                ranges.extend(collect(right, primary_key, primary_key_tag)?);
                Some(ranges)
            }
            _ => None,
        }
    }

    let ranges = collect(filter, primary_key, primary_key_tag)?;
    Some(
        ranges
            .into_iter()
            .map(|(lower, upper)| vec![CascadeValueKey::IntegerRange { lower, upper }])
            .collect(),
    )
}

fn serializable_unique_indexes(
    table: &qdb_storage::Table,
    options: &[SchemaOptions],
) -> Vec<(String, Vec<usize>)> {
    let mut groups = HashMap::<String, Vec<usize>>::new();
    for (index, option) in options.iter().enumerate() {
        if !option.unique || option.primary_key {
            continue;
        }
        let group = option.unique_name.as_ref().map_or_else(
            || format!("column:{}", table.meta.columns[index].name),
            |name| format!("constraint:{name}"),
        );
        groups.entry(group).or_default().push(index);
    }
    let mut indexes = groups
        .into_iter()
        .map(|(group, mut columns)| {
            columns.sort_unstable();
            let names = columns
                .iter()
                .map(|index| table.meta.columns[*index].name.as_str())
                .collect::<Vec<_>>()
                .join(",");
            (format!("{group}({names})"), columns)
        })
        .collect::<Vec<_>>();
    indexes.sort_by(|left, right| left.0.cmp(&right.0));
    indexes
}

fn serializable_unique_access_key(
    index_name: &str,
    row: &[Scalar],
    columns: &[usize],
) -> Option<SerializableRowKey> {
    let mut key = Vec::with_capacity(columns.len() + 1);
    key.push(CascadeValueKey::UniqueIndex(index_name.to_string()));
    for column in columns {
        let value = row.get(*column)?;
        if value.is_null() {
            return None;
        }
        key.push(CascadeValueKey::from(value));
    }
    Some(key)
}

fn serializable_filter_column_points(filter: &Filter) -> Option<HashSet<SerializableRowKey>> {
    fn points(filter: &Filter, out: &mut HashSet<SerializableRowKey>) -> Option<()> {
        match filter {
            Filter::Compare {
                column,
                op: CmpOp::Eq,
                literal,
            } => {
                if !literal.is_null() {
                    out.insert(vec![
                        CascadeValueKey::PredicateColumn(
                            column.rsplit('.').next()?.to_ascii_lowercase(),
                        ),
                        CascadeValueKey::from(literal),
                    ]);
                }
                Some(())
            }
            Filter::Like {
                column,
                pattern: ConcatArg::Literal(Scalar::Text(value)),
                case_insensitive: false,
                negated: false,
            } if !value
                .chars()
                .any(|character| matches!(character, '%' | '_' | '\\')) =>
            {
                out.insert(vec![
                    CascadeValueKey::PredicateColumn(
                        column.rsplit('.').next()?.to_ascii_lowercase(),
                    ),
                    CascadeValueKey::Text(value.clone()),
                ]);
                Some(())
            }
            Filter::InList {
                column,
                items,
                negated: false,
                ..
            } => {
                for item in items {
                    if !item.is_null() {
                        out.insert(vec![
                            CascadeValueKey::PredicateColumn(
                                column.rsplit('.').next()?.to_ascii_lowercase(),
                            ),
                            CascadeValueKey::from(item),
                        ]);
                    }
                }
                Some(())
            }
            Filter::And(left, right) => {
                // Either conjunct is a safe superset of the rows satisfying the full predicate.
                let left_ok = points(left, out).is_some();
                let right_ok = points(right, out).is_some();
                (left_ok || right_ok).then_some(())
            }
            Filter::Or(left, right) => {
                points(left, out)?;
                points(right, out)
            }
            _ => None,
        }
    }
    let mut result = HashSet::new();
    points(filter, &mut result)?;
    (!result.is_empty()).then_some(result)
}

fn serializable_filter_composite_points(filter: &Filter) -> Option<HashSet<SerializableRowKey>> {
    type Point = Vec<(String, CascadeValueKey)>;

    fn collect(filter: &Filter) -> Option<Vec<Point>> {
        match filter {
            Filter::Compare {
                column,
                op: CmpOp::Eq,
                literal,
            } => {
                let column = column.rsplit('.').next()?.to_ascii_lowercase();
                if literal.is_null() {
                    Some(Vec::new())
                } else {
                    Some(vec![vec![(column, CascadeValueKey::from(literal))]])
                }
            }
            Filter::InList {
                column,
                items,
                negated: false,
                ..
            } => {
                let column = column.rsplit('.').next()?.to_ascii_lowercase();
                Some(
                    items
                        .iter()
                        .filter(|value| !value.is_null())
                        .map(|value| vec![(column.clone(), CascadeValueKey::from(value))])
                        .collect(),
                )
            }
            Filter::Like {
                column,
                pattern: ConcatArg::Literal(Scalar::Text(value)),
                case_insensitive: false,
                negated: false,
            } if !value
                .chars()
                .any(|character| matches!(character, '%' | '_' | '\\')) =>
            {
                let column = column.rsplit('.').next()?.to_ascii_lowercase();
                Some(vec![vec![(column, CascadeValueKey::Text(value.clone()))]])
            }
            Filter::And(left, right) => {
                let left = collect(left)?;
                let right = collect(right)?;
                if left.len().saturating_mul(right.len()) > 4096 {
                    return None;
                }
                let mut combined = Vec::new();
                for left_point in &left {
                    for right_point in &right {
                        let mut point = left_point.clone();
                        let mut consistent = true;
                        for (column, value) in right_point {
                            if let Some((_, existing)) =
                                point.iter().find(|(candidate, _)| candidate == column)
                            {
                                if existing != value {
                                    consistent = false;
                                    break;
                                }
                            } else {
                                point.push((column.clone(), value.clone()));
                            }
                        }
                        if consistent {
                            point.sort_by(|left, right| left.0.cmp(&right.0));
                            combined.push(point);
                        }
                    }
                }
                Some(combined)
            }
            Filter::Or(left, right) => {
                let mut points = collect(left)?;
                points.extend(collect(right)?);
                (points.len() <= 4096).then_some(points)
            }
            _ => None,
        }
    }

    let points = collect(filter)?;
    let mut result = HashSet::new();
    for mut point in points {
        point.sort_by(|left, right| left.0.cmp(&right.0));
        point.dedup();
        if point.len() > 1 {
            result.insert(vec![CascadeValueKey::PredicateCompositePoint(point)]);
        }
    }
    (!result.is_empty()).then_some(result)
}

fn serializable_filter_column_ranges(
    filter: &Filter,
    table: &qdb_storage::Table,
) -> Option<HashSet<SerializableRowKey>> {
    let mut result = HashSet::new();
    for column in &table.meta.columns {
        if let Some(ranges) = serializable_filter_integer_ranges(filter, &column.name, column.tag) {
            for key in ranges.into_iter().flatten() {
                if let CascadeValueKey::IntegerRange { lower, upper } = key {
                    result.insert(vec![CascadeValueKey::PredicateIntegerRange {
                        column: column.name.to_ascii_lowercase(),
                        lower,
                        upper,
                    }]);
                }
            }
        }
        if matches!(column.tag, TAG_FLOAT | TAG_DOUBLE) {
            if let Some(ranges) = serializable_filter_real_ranges(filter, &column.name, column.tag)
            {
                for (lower, upper) in ranges {
                    result.insert(vec![CascadeValueKey::PredicateRealRange {
                        column: column.name.to_ascii_lowercase(),
                        lower: lower.map(|(value, inclusive)| (value.to_bits(), inclusive)),
                        upper: upper.map(|(value, inclusive)| (value.to_bits(), inclusive)),
                    }]);
                }
            }
        }
        if matches!(column.tag, TAG_STRING | TAG_SYMBOL | TAG_VARCHAR) {
            if let Some(ranges) = serializable_filter_text_ranges(filter, &column.name) {
                for (lower, upper) in ranges {
                    result.insert(vec![CascadeValueKey::PredicateTextRange {
                        column: column.name.to_ascii_lowercase(),
                        lower,
                        upper,
                    }]);
                }
            }
            if let Some(prefix) = serializable_filter_text_prefix(filter, &column.name) {
                result.insert(vec![CascadeValueKey::PredicateTextPrefix {
                    column: column.name.to_ascii_lowercase(),
                    prefix,
                }]);
            }
        }
    }
    (!result.is_empty()).then_some(result)
}

fn serializable_filter_multi_column_text_ranges(
    filter: &Filter,
    table: &qdb_storage::Table,
) -> Option<HashSet<SerializableRowKey>> {
    fn dnf(filter: &Filter) -> Option<Vec<Vec<Filter>>> {
        match filter {
            Filter::And(left, right) => {
                let left = dnf(left)?;
                let right = dnf(right)?;
                let count = left.len().checked_mul(right.len())?;
                if count > 4096 {
                    return None;
                }
                Some(
                    left.iter()
                        .flat_map(|left| {
                            right.iter().map(|right| {
                                left.iter().chain(right).cloned().collect::<Vec<Filter>>()
                            })
                        })
                        .collect(),
                )
            }
            Filter::Or(left, right) => {
                let mut branches = dnf(left)?;
                branches.extend(dnf(right)?);
                (branches.len() <= 4096).then_some(branches)
            }
            _ => Some(vec![vec![filter.clone()]]),
        }
    }

    let mut result = HashSet::new();
    for branch in dnf(filter)? {
        let branch = branch
            .into_iter()
            .reduce(|left, right| Filter::And(Box::new(left), Box::new(right)))?;
        let mut dimensions = Vec::new();
        for column in &table.meta.columns {
            if !matches!(column.tag, TAG_STRING | TAG_SYMBOL | TAG_VARCHAR) {
                continue;
            }
            let Some(ranges) = serializable_filter_text_ranges(&branch, &column.name) else {
                continue;
            };
            dimensions.push((column.name.to_ascii_lowercase(), ranges));
        }
        if dimensions.len() < 2 {
            return None;
        }
        let mut combinations = vec![Vec::new()];
        for (column, ranges) in dimensions {
            let count = combinations.len().checked_mul(ranges.len())?;
            if count > 4096 {
                return None;
            }
            let mut expanded = Vec::with_capacity(count);
            for prefix in combinations {
                for (lower, upper) in &ranges {
                    let mut values = prefix.clone();
                    values.push((column.clone(), (lower.clone(), upper.clone())));
                    expanded.push(values);
                }
            }
            combinations = expanded;
        }
        result.extend(combinations.into_iter().map(|mut ranges| {
            ranges.sort_by(|left, right| left.0.cmp(&right.0));
            vec![CascadeValueKey::PredicateMultiColumnTextRange(ranges)]
        }));
        if result.len() > 4096 {
            return None;
        }
    }
    (!result.is_empty()).then_some(result)
}

fn serializable_filter_multi_column_mixed_ranges(
    filter: &Filter,
    table: &qdb_storage::Table,
) -> Option<HashSet<SerializableRowKey>> {
    fn dnf(filter: &Filter) -> Option<Vec<Vec<Filter>>> {
        match filter {
            Filter::And(left, right) => {
                let left = dnf(left)?;
                let right = dnf(right)?;
                let count = left.len().checked_mul(right.len())?;
                if count > 4096 {
                    return None;
                }
                Some(
                    left.iter()
                        .flat_map(|left| {
                            right.iter().map(|right| {
                                left.iter().chain(right).cloned().collect::<Vec<Filter>>()
                            })
                        })
                        .collect(),
                )
            }
            Filter::Or(left, right) => {
                let mut branches = dnf(left)?;
                branches.extend(dnf(right)?);
                (branches.len() <= 4096).then_some(branches)
            }
            _ => Some(vec![vec![filter.clone()]]),
        }
    }

    let mut result = HashSet::new();
    for branch in dnf(filter)? {
        let branch = branch
            .into_iter()
            .reduce(|left, right| Filter::And(Box::new(left), Box::new(right)))?;
        let mut dimensions = Vec::new();
        let mut has_text = false;
        let mut has_numeric = false;
        for column in &table.meta.columns {
            let bounds = match column.tag {
                TAG_BYTE | TAG_SHORT | TAG_INT | TAG_LONG | TAG_DATE | TAG_TIMESTAMP => {
                    serializable_filter_integer_ranges(&branch, &column.name, column.tag).map(
                        |ranges| {
                            ranges
                                .into_iter()
                                .filter_map(|mut range| match range.pop()? {
                                    CascadeValueKey::IntegerRange { lower, upper }
                                        if range.is_empty() =>
                                    {
                                        Some(PredicateColumnRange::Integer(lower, upper))
                                    }
                                    _ => None,
                                })
                                .collect::<Vec<_>>()
                        },
                    )
                }
                TAG_FLOAT | TAG_DOUBLE => serializable_filter_real_ranges(
                    &branch,
                    &column.name,
                    column.tag,
                )
                .map(|ranges| {
                    ranges
                        .into_iter()
                        .map(|(lower, upper)| {
                            PredicateColumnRange::Real(
                                lower.map(|(value, inclusive)| (value.to_bits(), inclusive)),
                                upper.map(|(value, inclusive)| (value.to_bits(), inclusive)),
                            )
                        })
                        .collect()
                }),
                TAG_STRING | TAG_SYMBOL | TAG_VARCHAR => {
                    serializable_filter_text_ranges(&branch, &column.name).map(|ranges| {
                        ranges
                            .into_iter()
                            .map(|(lower, upper)| PredicateColumnRange::Text((lower, upper)))
                            .collect()
                    })
                }
                _ => continue,
            };
            let Some(bounds) = bounds else {
                continue;
            };
            if bounds.is_empty() {
                continue;
            }
            match column.tag {
                TAG_STRING | TAG_SYMBOL | TAG_VARCHAR => has_text = true,
                _ => has_numeric = true,
            }
            dimensions.push((column.name.to_ascii_lowercase(), bounds));
        }
        if dimensions.len() < 2 || !has_text || !has_numeric {
            return None;
        }
        let mut combinations = vec![Vec::new()];
        for (column, bounds) in dimensions {
            let count = combinations.len().checked_mul(bounds.len())?;
            if count > 4096 {
                return None;
            }
            let mut expanded = Vec::with_capacity(count);
            for prefix in combinations {
                for bound in &bounds {
                    let mut values = prefix.clone();
                    values.push((column.clone(), bound.clone()));
                    expanded.push(values);
                }
            }
            combinations = expanded;
        }
        result.extend(combinations.into_iter().map(|mut ranges| {
            ranges.sort_by(|left, right| left.0.cmp(&right.0));
            vec![CascadeValueKey::PredicateMultiColumnMixedRange(ranges)]
        }));
        if result.len() > 4096 {
            return None;
        }
    }
    (!result.is_empty()).then_some(result)
}

fn serializable_filter_text_ranges(
    filter: &Filter,
    column: &str,
) -> Option<Vec<PredicateTextRangeBounds>> {
    type Range = PredicateTextRangeBounds;
    fn intersect(left: Range, right: Range) -> Option<Range> {
        let lower = match (left.0, right.0) {
            (Some(a), Some(b)) if a.0 > b.0 => Some(a),
            (Some(a), Some(b)) if b.0 > a.0 => Some(b),
            (Some(a), Some(b)) => Some((a.0, a.1 && b.1)),
            (Some(bound), None) | (None, Some(bound)) => Some(bound),
            (None, None) => None,
        };
        let upper = match (left.1, right.1) {
            (Some(a), Some(b)) if a.0 < b.0 => Some(a),
            (Some(a), Some(b)) if b.0 < a.0 => Some(b),
            (Some(a), Some(b)) => Some((a.0, a.1 && b.1)),
            (Some(bound), None) | (None, Some(bound)) => Some(bound),
            (None, None) => None,
        };
        let valid = match (&lower, &upper) {
            (Some((low, low_inclusive)), Some((high, high_inclusive))) => {
                low < high || (low == high && *low_inclusive && *high_inclusive)
            }
            _ => true,
        };
        valid.then_some((lower, upper))
    }
    fn collect(filter: &Filter, column: &str) -> Option<Vec<Range>> {
        let is_column = |candidate: &str| {
            candidate
                .rsplit('.')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(column))
        };
        match filter {
            Filter::Compare {
                column: candidate,
                op,
                literal: Scalar::Text(value),
            } if is_column(candidate) => {
                let bound = value.clone();
                let range = match op {
                    CmpOp::Eq => (Some((bound.clone(), true)), Some((bound, true))),
                    CmpOp::Gt => (Some((bound, false)), None),
                    CmpOp::GtEq => (Some((bound, true)), None),
                    CmpOp::Lt => (None, Some((bound, false))),
                    CmpOp::LtEq => (None, Some((bound, true))),
                    CmpOp::NotEq => return None,
                };
                Some(vec![range])
            }
            Filter::Between {
                column: candidate,
                low: Scalar::Text(low),
                high: Scalar::Text(high),
                negated: false,
            } if is_column(candidate) => Some(vec![(
                Some((low.clone(), true)),
                Some((high.clone(), true)),
            )]),
            Filter::And(left, right) => match (collect(left, column), collect(right, column)) {
                (Some(left), Some(right)) => Some(
                    left.iter()
                        .flat_map(|left| {
                            right
                                .iter()
                                .filter_map(|right| intersect(left.clone(), right.clone()))
                        })
                        .collect(),
                ),
                (Some(ranges), None) | (None, Some(ranges)) => Some(ranges),
                (None, None) => None,
            },
            Filter::Or(left, right) => {
                let mut ranges = collect(left, column)?;
                ranges.extend(collect(right, column)?);
                Some(ranges)
            }
            _ => None,
        }
    }
    collect(filter, column)
}

fn serializable_filter_text_prefix(filter: &Filter, column: &str) -> Option<String> {
    match filter {
        Filter::Like {
            column: candidate,
            pattern: ConcatArg::Literal(Scalar::Text(pattern)),
            case_insensitive: false,
            negated: false,
        } if candidate
            .rsplit('.')
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case(column)) =>
        {
            let prefix = pattern.strip_suffix('%')?;
            if prefix
                .chars()
                .any(|character| matches!(character, '%' | '_' | '\\'))
            {
                return None;
            }
            Some(prefix.to_owned())
        }
        _ => None,
    }
}

fn serializable_filter_real_ranges(
    filter: &Filter,
    column: &str,
    tag: i32,
) -> Option<Vec<RealRangeBounds>> {
    if !matches!(tag, TAG_FLOAT | TAG_DOUBLE) {
        return None;
    }
    fn number(value: &Scalar, tag: i32) -> Option<f64> {
        let value = match value {
            Scalar::Byte(value) => f64::from(*value),
            Scalar::Short(value) => f64::from(*value),
            Scalar::Int(value) => f64::from(*value),
            Scalar::Long(value) => *value as f64,
            Scalar::Float(value) => f64::from(*value),
            Scalar::Double(value) => *value,
            _ => return None,
        };
        let value = if tag == TAG_FLOAT {
            f64::from(value as f32)
        } else {
            value
        };
        value.is_finite().then_some(value)
    }
    fn intersect(left: RealRangeBounds, right: RealRangeBounds) -> Option<RealRangeBounds> {
        let lower = match (left.0, right.0) {
            (Some(a), Some(b)) if a.0 > b.0 => Some(a),
            (Some(a), Some(b)) if b.0 > a.0 => Some(b),
            (Some(a), Some(b)) => Some((a.0, a.1 && b.1)),
            (Some(bound), None) | (None, Some(bound)) => Some(bound),
            (None, None) => None,
        };
        let upper = match (left.1, right.1) {
            (Some(a), Some(b)) if a.0 < b.0 => Some(a),
            (Some(a), Some(b)) if b.0 < a.0 => Some(b),
            (Some(a), Some(b)) => Some((a.0, a.1 && b.1)),
            (Some(bound), None) | (None, Some(bound)) => Some(bound),
            (None, None) => None,
        };
        match (lower, upper) {
            (Some((low, low_inclusive)), Some((high, high_inclusive)))
                if low > high || (low == high && !(low_inclusive && high_inclusive)) =>
            {
                None
            }
            _ => Some((lower, upper)),
        }
    }
    fn collect(filter: &Filter, column: &str, tag: i32) -> Option<Vec<RealRangeBounds>> {
        match filter {
            Filter::Compare {
                column: filter_column,
                op,
                literal,
            } if filter_column
                .rsplit('.')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(column)) =>
            {
                let bound = number(literal, tag)?;
                let range = match op {
                    CmpOp::Eq => (Some((bound, true)), Some((bound, true))),
                    CmpOp::Gt => (Some((bound, false)), None),
                    CmpOp::GtEq => (Some((bound, true)), None),
                    CmpOp::Lt => (None, Some((bound, false))),
                    CmpOp::LtEq => (None, Some((bound, true))),
                    CmpOp::NotEq => return None,
                };
                Some(vec![range])
            }
            Filter::Between {
                column: filter_column,
                low,
                high,
                negated: false,
            } if filter_column
                .rsplit('.')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(column)) =>
            {
                Some(vec![(
                    Some((number(low, tag)?, true)),
                    Some((number(high, tag)?, true)),
                )])
            }
            Filter::And(left, right) => {
                match (collect(left, column, tag), collect(right, column, tag)) {
                    (Some(left), Some(right)) => Some(
                        left.iter()
                            .flat_map(|left| {
                                right.iter().filter_map(|right| intersect(*left, *right))
                            })
                            .collect(),
                    ),
                    (Some(ranges), None) | (None, Some(ranges)) => Some(ranges),
                    (None, None) => None,
                }
            }
            Filter::Or(left, right) => {
                let mut ranges = collect(left, column, tag)?;
                ranges.extend(collect(right, column, tag)?);
                Some(ranges)
            }
            _ => None,
        }
    }
    collect(filter, column, tag)
}

fn serializable_filter_composite_column_ranges(
    filter: &Filter,
    table: &qdb_storage::Table,
) -> Option<HashSet<SerializableRowKey>> {
    fn equality_columns(filter: &Filter, columns: &mut HashSet<String>) {
        match filter {
            Filter::Compare {
                column,
                op: CmpOp::Eq,
                ..
            }
            | Filter::InList {
                column,
                negated: false,
                ..
            } => {
                if let Some(name) = column.rsplit('.').next() {
                    columns.insert(name.to_ascii_lowercase());
                }
            }
            Filter::And(left, right) | Filter::Or(left, right) => {
                equality_columns(left, columns);
                equality_columns(right, columns);
            }
            _ => {}
        }
    }

    let mut equalities = HashSet::new();
    equality_columns(filter, &mut equalities);
    let mut result = HashSet::new();
    for range_column in &table.meta.columns {
        if !matches!(
            range_column.tag,
            TAG_BYTE | TAG_SHORT | TAG_INT | TAG_LONG | TAG_DATE | TAG_TIMESTAMP
        ) {
            continue;
        }
        let mut columns = table
            .meta
            .columns
            .iter()
            .filter(|column| {
                column.name.eq_ignore_ascii_case(&range_column.name)
                    || equalities.contains(&column.name.to_ascii_lowercase())
            })
            .filter(|column| !column.name.eq_ignore_ascii_case(&range_column.name))
            .map(|column| (column.name.clone(), column.tag))
            .collect::<Vec<_>>();
        if columns.is_empty() {
            continue;
        }
        columns.push((range_column.name.clone(), range_column.tag));
        let Some(ranges) = serializable_filter_composite_integer_ranges(filter, &columns) else {
            continue;
        };
        for mut key in ranges {
            if key.len() != 1 {
                continue;
            }
            let CascadeValueKey::CompositePrefixRange {
                prefix,
                lower,
                upper,
                ..
            } = key.pop()?
            else {
                continue;
            };
            if prefix.is_empty() || prefix.len() >= columns.len() {
                continue;
            }
            let range_index = prefix.len();
            let prefix = columns[..prefix.len()]
                .iter()
                .zip(prefix)
                .map(|((column, _), value)| (column.to_ascii_lowercase(), value))
                .collect();
            result.insert(vec![CascadeValueKey::PredicateCompositeIntegerRange {
                prefix,
                column: columns[range_index].0.to_ascii_lowercase(),
                lower,
                upper,
            }]);
        }
    }
    (!result.is_empty()).then_some(result)
}

fn serializable_filter_multi_column_integer_ranges(
    filter: &Filter,
    table: &qdb_storage::Table,
) -> Option<HashSet<SerializableRowKey>> {
    fn dnf(filter: &Filter) -> Option<Vec<Vec<Filter>>> {
        match filter {
            Filter::And(left, right) => {
                let left = dnf(left)?;
                let right = dnf(right)?;
                let count = left.len().checked_mul(right.len())?;
                if count > 4096 {
                    return None;
                }
                Some(
                    left.iter()
                        .flat_map(|left| {
                            right.iter().map(|right| {
                                left.iter().chain(right).cloned().collect::<Vec<Filter>>()
                            })
                        })
                        .collect(),
                )
            }
            Filter::Or(left, right) => {
                let mut branches = dnf(left)?;
                branches.extend(dnf(right)?);
                (branches.len() <= 4096).then_some(branches)
            }
            _ => Some(vec![vec![filter.clone()]]),
        }
    }

    let mut result = HashSet::new();
    for branch in dnf(filter)? {
        let branch = branch
            .into_iter()
            .reduce(|left, right| Filter::And(Box::new(left), Box::new(right)))?;
        let mut dimensions = Vec::new();
        for column in &table.meta.columns {
            if !matches!(
                column.tag,
                TAG_BYTE | TAG_SHORT | TAG_INT | TAG_LONG | TAG_DATE | TAG_TIMESTAMP
            ) {
                continue;
            }
            let Some(keys) = serializable_filter_integer_ranges(&branch, &column.name, column.tag)
            else {
                continue;
            };
            let ranges = keys
                .into_iter()
                .filter_map(|mut key| match key.pop()? {
                    CascadeValueKey::IntegerRange { lower, upper } if key.is_empty() => {
                        Some((lower, upper))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            dimensions.push((column.name.to_ascii_lowercase(), ranges));
        }
        if dimensions.len() < 2 {
            return None;
        }
        let mut combinations = vec![Vec::new()];
        for (column, ranges) in dimensions {
            let count = combinations.len().checked_mul(ranges.len())?;
            if count > 4096 {
                return None;
            }
            let mut expanded = Vec::with_capacity(count);
            for prefix in combinations {
                for (lower, upper) in &ranges {
                    let mut values = prefix.clone();
                    values.push((column.clone(), *lower, *upper));
                    expanded.push(values);
                }
            }
            combinations = expanded;
        }
        result.extend(combinations.into_iter().map(|mut ranges| {
            ranges.sort_by(|left, right| left.0.cmp(&right.0));
            vec![CascadeValueKey::PredicateMultiColumnIntegerRange(ranges)]
        }));
        if result.len() > 4096 {
            return None;
        }
    }
    (!result.is_empty()).then_some(result)
}

fn serializable_filter_unique_points(
    filter: &Filter,
    table: &qdb_storage::Table,
    options: &[SchemaOptions],
) -> Option<HashSet<SerializableRowKey>> {
    let indexes = serializable_unique_indexes(table, options);
    let mut recognized = false;
    let mut points = HashSet::new();
    for (name, columns) in indexes {
        let key_columns = columns
            .iter()
            .map(|index| {
                (
                    table.meta.columns[*index].name.clone(),
                    table.meta.columns[*index].tag,
                )
            })
            .collect::<Vec<_>>();
        if let Some(keys) = serializable_filter_point_keys(filter, &key_columns) {
            recognized = true;
            points.extend(keys.into_iter().filter_map(|key| {
                if key
                    .iter()
                    .any(|value| matches!(value, CascadeValueKey::Null))
                {
                    return None;
                }
                let mut unique_key = Vec::with_capacity(key.len() + 1);
                unique_key.push(CascadeValueKey::UniqueIndex(name.clone()));
                unique_key.extend(key);
                Some(unique_key)
            }));
            continue;
        }
        let ranges = if key_columns.len() == 1 {
            serializable_filter_integer_ranges(filter, &key_columns[0].0, key_columns[0].1)
        } else {
            serializable_filter_composite_integer_ranges(filter, &key_columns)
        };
        if let Some(ranges) = ranges {
            recognized = true;
            points.extend(ranges.into_iter().filter_map(|mut key| {
                if key.len() != 1 {
                    return None;
                }
                let range = key.pop()?;
                let (prefix, suffix_len, lower, upper) = match range {
                    CascadeValueKey::IntegerRange { lower, upper } => (Vec::new(), 0, lower, upper),
                    CascadeValueKey::CompositePrefixRange {
                        prefix,
                        suffix_len,
                        lower,
                        upper,
                    } => (prefix, suffix_len, lower, upper),
                    _ => return None,
                };
                Some(vec![CascadeValueKey::UniqueIntegerRange {
                    index_name: name.clone(),
                    prefix,
                    suffix_len,
                    lower,
                    upper,
                }])
            }));
        }
    }
    recognized.then_some(points)
}

fn serializable_changed_access_keys(
    data_dir: &Path,
    table_name: &str,
    before: &SerializableRowState,
    after: &SerializableRowState,
) -> Option<HashSet<SerializableRowKey>> {
    let mut changed = serializable_changed_row_keys(before, after);
    let changed_row_keys = changed.clone();
    let table = open_table(data_dir, table_name).ok()?;
    let options = load_schema_options(data_dir, table_name, &table).ok()?;
    for (name, columns) in serializable_unique_indexes(&table, &options) {
        for key in &changed_row_keys {
            if let Some(row) = before.get(key) {
                if let Some(unique_key) = serializable_unique_access_key(&name, row, &columns) {
                    changed.insert(unique_key);
                }
            }
            if let Some(row) = after.get(key) {
                if let Some(unique_key) = serializable_unique_access_key(&name, row, &columns) {
                    changed.insert(unique_key);
                }
            }
        }
    }
    for key in &changed_row_keys {
        for row in [before.get(key), after.get(key)].into_iter().flatten() {
            let signature = table
                .meta
                .columns
                .iter()
                .zip(row)
                .map(|(column, value)| {
                    (
                        column.name.to_ascii_lowercase(),
                        CascadeValueKey::from(value),
                    )
                })
                .collect();
            changed.insert(vec![CascadeValueKey::PredicateRow(signature)]);
            for (column, value) in table.meta.columns.iter().zip(row) {
                if !value.is_null() {
                    changed.insert(vec![
                        CascadeValueKey::PredicateColumn(column.name.to_ascii_lowercase()),
                        CascadeValueKey::from(value),
                    ]);
                }
            }
        }
    }
    Some(changed)
}

fn serializable_read_targets(
    data_dir: &Path,
    sql: &str,
) -> (HashSet<OsString>, SerializableRowSets, bool) {
    let mut reads = HashSet::new();
    let mut read_rows = HashMap::<OsString, HashSet<SerializableRowKey>>::new();
    let mut reads_all = false;
    let statements = match split_statements(sql) {
        Ok(statements) => statements,
        Err(_) => return (reads, read_rows, true),
    };
    for statement in statements {
        let statement = statement.trim();
        if !statement
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("select"))
        {
            continue;
        }
        let query_sql = json_select_inner(statement)
            .map(|(inner, _)| inner)
            .unwrap_or(statement);
        let normalized = match normalize_quoted_identifiers(query_sql) {
            Ok(normalized) => normalized,
            Err(_) => {
                reads_all = true;
                continue;
            }
        };
        let query = match parse_query(&normalized) {
            Ok(query) => query,
            Err(_) => {
                reads_all = true;
                continue;
            }
        };
        if query.long_sequence.is_some() || query.generate_series.is_some() {
            continue;
        }
        let table_name = query.table.to_ascii_lowercase();
        let table_key = OsString::from(&table_name);
        let point_keys = if query.join.is_empty() && query.group_by.is_none() {
            let table = open_table(data_dir, &table_name).ok();
            table.and_then(|table| {
                let options = load_schema_options(data_dir, &table_name, &table).ok()?;
                let primary_keys = options
                    .iter()
                    .enumerate()
                    .filter_map(|(index, option)| option.primary_key.then_some(index))
                    .collect::<Vec<_>>();
                let primary_keys = primary_keys
                    .iter()
                    .map(|index| {
                        (
                            table.meta.columns[*index].name.clone(),
                            table.meta.columns[*index].tag,
                        )
                    })
                    .collect::<Vec<_>>();
                let filter = query.filter.as_ref()?;
                let primary_key_points = if primary_keys.is_empty() {
                    None
                } else {
                    serializable_filter_point_keys(filter, &primary_keys)
                        .or_else(|| {
                            (primary_keys.len() == 1).then(|| {
                                serializable_filter_integer_ranges(
                                    filter,
                                    &primary_keys[0].0,
                                    primary_keys[0].1,
                                )
                            })?
                        })
                        .or_else(|| {
                            serializable_filter_composite_integer_ranges(filter, &primary_keys)
                        })
                };
                primary_key_points
                    .or_else(|| serializable_filter_unique_points(filter, &table, &options))
                    .or_else(|| serializable_filter_multi_column_integer_ranges(filter, &table))
                    .or_else(|| serializable_filter_multi_column_text_ranges(filter, &table))
                    .or_else(|| serializable_filter_multi_column_mixed_ranges(filter, &table))
                    .or_else(|| serializable_filter_composite_column_ranges(filter, &table))
                    .or_else(|| serializable_filter_composite_points(filter))
                    .or_else(|| serializable_filter_column_points(filter))
                    .or_else(|| serializable_filter_column_ranges(filter, &table))
            })
        } else {
            None
        };
        if let Some(points) = point_keys {
            read_rows.entry(table_key).or_default().extend(points);
        } else {
            reads.insert(table_key);
        }
        for join in query.join {
            reads.insert(OsString::from(join.right_table.to_ascii_lowercase()));
        }
    }
    (reads, read_rows, reads_all)
}

fn serializable_dml_point_targets(data_dir: &Path, sql: &str) -> SerializableRowSets {
    let mut targets = SerializableRowSets::new();
    let Ok(statements) = split_statements(sql) else {
        return targets;
    };
    for statement in statements {
        let Ok(mutation) = parse_mutation(statement) else {
            continue;
        };
        let table_name = mutation.table_name.to_ascii_lowercase();
        let Ok(table) = open_table(data_dir, &table_name) else {
            continue;
        };
        let Ok(options) = load_schema_options(data_dir, &table_name, &table) else {
            continue;
        };
        let primary_keys = options
            .iter()
            .enumerate()
            .filter_map(|(index, option)| option.primary_key.then_some(index))
            .collect::<Vec<_>>();
        if mutation.predicate.trim().is_empty()
            || (!primary_keys.is_empty()
                && options.iter().enumerate().any(|(index, option)| {
                    option.unique && !option.primary_key && !primary_keys.contains(&index)
                }))
        {
            continue;
        }
        // FK checks may read related rows, so retain the conservative table
        // dependency whenever this table participates in a foreign key.
        let mut has_foreign_key = options.iter().any(|option| option.reference.is_some());
        if !has_foreign_key {
            if let Ok(names) = native_constraint_table_names(data_dir) {
                has_foreign_key = names.into_iter().any(|name| {
                    open_table(data_dir, &name)
                        .and_then(|table| load_schema_options(data_dir, &name, &table))
                        .is_ok_and(|options| {
                            options.iter().any(|option| {
                                option
                                    .reference
                                    .as_deref()
                                    .and_then(|reference| reference.split_once('.'))
                                    .is_some_and(|(parent, _)| {
                                        parent.eq_ignore_ascii_case(&table_name)
                                    })
                            })
                        })
                });
            }
        }
        if has_foreign_key {
            continue;
        }
        let primary_key_columns = primary_keys
            .iter()
            .map(|index| {
                (
                    table.meta.columns[*index].name.clone(),
                    table.meta.columns[*index].tag,
                )
            })
            .collect::<Vec<_>>();
        let query_sql = format!("SELECT * FROM {table_name} WHERE {}", mutation.predicate);
        let Ok(query) = parse_query(&query_sql) else {
            continue;
        };
        let points = query.filter.as_ref().and_then(|filter| {
            if primary_key_columns.is_empty() {
                serializable_filter_unique_points(filter, &table, &options)
                    .or_else(|| serializable_filter_multi_column_integer_ranges(filter, &table))
                    .or_else(|| serializable_filter_multi_column_text_ranges(filter, &table))
                    .or_else(|| serializable_filter_multi_column_mixed_ranges(filter, &table))
                    .or_else(|| serializable_filter_composite_column_ranges(filter, &table))
                    .or_else(|| serializable_filter_composite_points(filter))
                    .or_else(|| serializable_filter_column_points(filter))
                    .or_else(|| serializable_filter_column_ranges(filter, &table))
            } else {
                serializable_filter_point_keys(filter, &primary_key_columns)
                    .or_else(|| {
                        (primary_key_columns.len() == 1).then(|| {
                            serializable_filter_integer_ranges(
                                filter,
                                &primary_key_columns[0].0,
                                primary_key_columns[0].1,
                            )
                        })?
                    })
                    .or_else(|| {
                        serializable_filter_composite_integer_ranges(filter, &primary_key_columns)
                    })
            }
        });
        if let Some(points) = points {
            targets
                .entry(OsString::from(table_name))
                .or_default()
                .extend(points);
        }
    }
    targets
}

#[derive(Default)]
struct RowWriteTableTargets {
    identity_columns: Vec<String>,
    rows: HashMap<SerializableRowKey, Vec<Scalar>>,
    row_ids: HashSet<u64>,
    row_id_values: HashMap<u64, Vec<Scalar>>,
    uses_transaction_row_ids: bool,
}

#[derive(Default)]
struct RowWriteTargets {
    locks: HashSet<RowWriteLockKey>,
    tables: HashMap<String, RowWriteTableTargets>,
}

fn sql_literal_for_row_lock(value: &Scalar) -> Option<String> {
    match value {
        Scalar::Null => Some("NULL".into()),
        Scalar::Boolean(value) => Some(value.to_string()),
        Scalar::Byte(value) => Some(value.to_string()),
        Scalar::Short(value) => Some(value.to_string()),
        Scalar::Int(value) => Some(value.to_string()),
        Scalar::Long(value) => Some(value.to_string()),
        Scalar::Float(value) if value.is_finite() => Some(value.to_string()),
        Scalar::Double(value) if value.is_finite() => Some(value.to_string()),
        Scalar::Char(value) => {
            let value = char::from_u32(u32::from(*value))?;
            Some(format!("'{}'", value.to_string().replace('\'', "''")))
        }
        Scalar::Text(value) => Some(format!("'{}'", value.replace('\'', "''"))),
        Scalar::Date(_) | Scalar::Timestamp(_) => {
            Some(format!("'{}'", value.to_string().replace('\'', "''")))
        }
        Scalar::Float(_) | Scalar::Double(_) => None,
    }
}

fn row_write_target_predicate(targets: &RowWriteTableTargets) -> Option<String> {
    if targets.rows.is_empty() {
        return Some("false".to_string());
    }
    let mut alternatives = Vec::with_capacity(targets.rows.len());
    for values in targets.rows.values() {
        if values.len() != targets.identity_columns.len() {
            return None;
        }
        let mut components = Vec::with_capacity(values.len());
        for (column, value) in targets.identity_columns.iter().zip(values) {
            let literal = sql_literal_for_row_lock(value)?;
            let column = format!("\"{}\"", column.replace('"', "\"\""));
            components.push(if value.is_null() {
                format!("{column} IS NULL")
            } else {
                format!("{column} = {literal}")
            });
        }
        alternatives.push(format!("({})", components.join(" AND ")));
    }
    alternatives.sort();
    Some(format!("({})", alternatives.join(" OR ")))
}

fn refresh_row_write_targets(
    snapshot_dir: &Path,
    targets: &mut RowWriteTargets,
    transaction_row_ids: &HashMap<OsString, Vec<u64>>,
) -> Result<(), Error> {
    for (table_name, table_targets) in &mut targets.tables {
        if table_targets.row_ids.is_empty() {
            continue;
        }
        let ids = transaction_row_ids
            .iter()
            .find_map(|(name, ids)| (name.to_string_lossy() == *table_name).then_some(ids))
            .ok_or_else(|| Error::with_sqlstate("40001", "row identity history was lost"))?;
        let table = open_table(snapshot_dir, table_name)?;
        if ids.len() != table.row_count() {
            return Err(Error::with_sqlstate(
                "40001",
                "row identity history no longer matches the native table",
            ));
        }
        let rows = table_rows(&table);
        let identity_indexes = table_targets
            .identity_columns
            .iter()
            .map(|column| {
                table
                    .column_index(column)
                    .ok_or_else(|| Error::with_sqlstate("40001", "row identity column disappeared"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut identity_changed = false;
        for row_id in &table_targets.row_ids {
            let Some(row_index) = ids.iter().position(|candidate| candidate == row_id) else {
                identity_changed = true;
                continue;
            };
            let Some(expected) = table_targets.row_id_values.get(row_id) else {
                return Err(Error::with_sqlstate(
                    "40001",
                    "row identity values were lost",
                ));
            };
            let current = identity_indexes
                .iter()
                .map(|index| rows[row_index][*index].clone())
                .collect::<Vec<_>>();
            if !rows_equal(expected, &current) {
                identity_changed = true;
            }
        }
        if !identity_changed {
            continue;
        }
        let current_identity_indexes = if table_targets.uses_transaction_row_ids {
            table_targets.identity_columns = table
                .meta
                .columns
                .iter()
                .map(|column| column.name.clone())
                .collect();
            (0..table.meta.columns.len()).collect::<Vec<_>>()
        } else {
            identity_indexes
        };
        let mut refreshed = HashMap::new();
        let mut refreshed_identity_values = HashMap::new();
        for row_id in &table_targets.row_ids {
            let Some(row_index) = ids.iter().position(|candidate| candidate == row_id) else {
                continue;
            };
            let row = current_identity_indexes
                .iter()
                .map(|index| rows[row_index][*index].clone())
                .collect::<Vec<_>>();
            if row
                .iter()
                .any(|value| sql_literal_for_row_lock(value).is_none())
            {
                return Err(Error::with_sqlstate(
                    "40001",
                    "row identity cannot be rendered after a concurrent update",
                ));
            }
            refreshed_identity_values.insert(*row_id, row.clone());
            refreshed.insert(vec![CascadeValueKey::TransactionRowId(*row_id)], row);
        }
        table_targets.rows = refreshed;
        table_targets.row_id_values = refreshed_identity_values;
    }
    Ok(())
}

#[cfg(test)]
fn row_write_lock_targets(snapshot_dir: &Path, database_dir: &Path, sql: &str) -> RowWriteTargets {
    row_write_lock_targets_at(snapshot_dir, database_dir, sql, None)
}

#[cfg(test)]
fn row_write_lock_targets_at(
    snapshot_dir: &Path,
    database_dir: &Path,
    sql: &str,
    transaction_timestamp: Option<i64>,
) -> RowWriteTargets {
    row_write_lock_targets_at_with_ids(snapshot_dir, database_dir, sql, transaction_timestamp, None)
}

fn row_write_lock_targets_at_with_ids(
    snapshot_dir: &Path,
    database_dir: &Path,
    sql: &str,
    transaction_timestamp: Option<i64>,
    transaction_row_ids: Option<&HashMap<OsString, Vec<u64>>>,
) -> RowWriteTargets {
    let Ok(statements) = split_statements(sql) else {
        return RowWriteTargets::default();
    };
    if statements.len() != 1 {
        return RowWriteTargets::default();
    }
    let database = transaction_database_key(database_dir);
    let mut targets = RowWriteTargets::default();
    for statement in statements {
        let Ok(mutation) = parse_mutation_at(statement, transaction_timestamp) else {
            continue;
        };
        let Ok(table) = open_table(snapshot_dir, &mutation.table_name) else {
            continue;
        };
        if table.meta.partition_by != qdb_types::PARTITION_BY_NONE
            || table.meta.wal_enabled
            || table.meta.timestamp_index != -1
        {
            continue;
        }
        let Ok(options) = load_schema_options(snapshot_dir, &mutation.table_name, &table) else {
            continue;
        };
        let mut primary_key_indexes = options
            .iter()
            .enumerate()
            .filter_map(|(index, option)| {
                (option.primary_key && !option.primary_key_deferred).then_some(index)
            })
            .collect::<Vec<_>>();
        let mut unique_constraints = HashMap::<String, Vec<usize>>::new();
        for (index, option) in options.iter().enumerate() {
            let immediate = if option.primary_key {
                !option.primary_key_deferred
            } else {
                option.unique && !option.unique_deferred
            };
            if immediate {
                let name = option
                    .unique_name
                    .clone()
                    .or_else(|| option.primary_key_name.clone())
                    .unwrap_or_else(|| {
                        format!(
                            "{}_{}_key",
                            mutation.table_name, table.meta.columns[index].name
                        )
                    });
                unique_constraints.entry(name).or_default().push(index);
            }
        }
        let identity_is_primary = !primary_key_indexes.is_empty();
        if primary_key_indexes.is_empty() {
            let mut candidates = unique_constraints.iter().collect::<Vec<_>>();
            candidates.sort_by(|left, right| left.0.cmp(right.0));
            if let Some((_, indexes)) = candidates.first() {
                primary_key_indexes.clone_from(indexes);
            }
        }
        let uses_transaction_row_ids = primary_key_indexes.is_empty();
        if primary_key_indexes.is_empty() {
            let Some(row_ids) = transaction_row_ids.and_then(|row_ids| {
                row_ids.iter().find_map(|(name, ids)| {
                    (name.to_string_lossy() == mutation.table_name).then_some(ids)
                })
            }) else {
                continue;
            };
            if row_ids.len() != table.row_count() {
                continue;
            }
            primary_key_indexes.extend(0..table.meta.columns.len());
        }
        let query = if mutation.predicate.is_empty() {
            format!("SELECT * FROM {}", mutation.table_name)
        } else {
            format!(
                "SELECT * FROM {} WHERE {}",
                mutation.table_name, mutation.predicate
            )
        };
        let Ok(selected) = execute_sql(snapshot_dir, &query) else {
            continue;
        };
        if selected.rows.len() > 4096 {
            continue;
        }
        if !identity_is_primary
            && !uses_transaction_row_ids
            && selected.rows.iter().any(|row| {
                primary_key_indexes
                    .iter()
                    .any(|index| row[*index].is_null())
            })
        {
            continue;
        }
        let assignment_values = mutation
            .assignments
            .iter()
            .filter_map(|(name, value)| {
                table.column_index(name).map(|index| (index, value.clone()))
            })
            .collect::<HashMap<_, _>>();
        let mut table_targets = RowWriteTableTargets {
            identity_columns: primary_key_indexes
                .iter()
                .map(|index| table.meta.columns[*index].name.clone())
                .collect(),
            rows: HashMap::new(),
            row_ids: HashSet::new(),
            row_id_values: HashMap::new(),
            uses_transaction_row_ids,
        };
        let mut table_locks = HashSet::new();
        let source_rows = table_rows(&table);
        let mut selected_source_rows = HashSet::new();
        for row in selected.rows {
            let Some(source_row_index) = source_rows
                .iter()
                .enumerate()
                .find(|(index, source_row)| {
                    !selected_source_rows.contains(index) && rows_equal(source_row, &row)
                })
                .map(|(index, _)| index)
            else {
                table_targets.rows.clear();
                table_targets.row_ids.clear();
                break;
            };
            selected_source_rows.insert(source_row_index);
            for indexes in unique_constraints.values() {
                let old_key = indexes
                    .iter()
                    .map(|index| {
                        let value = &row[*index];
                        (!value.is_null()).then(|| CascadeValueKey::from(value))
                    })
                    .collect::<Option<Vec<_>>>();
                let new_key = (!mutation.delete)
                    .then(|| {
                        indexes
                            .iter()
                            .map(|index| {
                                let value = if let Some(value) = assignment_values.get(index) {
                                    coerce_value(
                                        value.clone(),
                                        table.meta.columns[*index].tag,
                                        &table.meta.columns[*index].name,
                                    )
                                    .ok()?
                                } else {
                                    row[*index].clone()
                                };
                                (!value.is_null()).then(|| CascadeValueKey::from(&value))
                            })
                            .collect::<Option<Vec<_>>>()
                    })
                    .flatten();
                if let Some(old_key) = old_key {
                    table_locks.insert((database.clone(), mutation.table_name.clone(), old_key));
                }
                if let Some(new_key) = new_key {
                    table_locks.insert((database.clone(), mutation.table_name.clone(), new_key));
                }
            }
            let values = primary_key_indexes
                .iter()
                .map(|index| row[*index].clone())
                .collect::<Vec<_>>();
            if values
                .iter()
                .any(|value| sql_literal_for_row_lock(value).is_none())
            {
                table_targets.rows.clear();
                break;
            }
            let transaction_row_id = transaction_row_ids.and_then(|row_ids| {
                row_ids.iter().find_map(|(name, ids)| {
                    (name.to_string_lossy() == mutation.table_name)
                        .then(|| ids.get(source_row_index).copied())
                        .flatten()
                })
            });
            if uses_transaction_row_ids && transaction_row_id.is_none() {
                table_targets.rows.clear();
                table_targets.row_ids.clear();
                break;
            }
            if let Some(row_id) = transaction_row_id {
                table_targets.row_ids.insert(row_id);
                table_targets.row_id_values.insert(row_id, values.clone());
            }
            let key = if uses_transaction_row_ids {
                let Some(row_id) = transaction_row_id else {
                    table_targets.rows.clear();
                    table_targets.row_ids.clear();
                    break;
                };
                vec![CascadeValueKey::TransactionRowId(row_id)]
            } else {
                values.iter().map(CascadeValueKey::from).collect::<Vec<_>>()
            };
            let new_identity = if mutation.delete || uses_transaction_row_ids {
                None
            } else {
                primary_key_indexes
                    .iter()
                    .map(|index| {
                        let value = if let Some(value) = assignment_values.get(index) {
                            coerce_value(
                                value.clone(),
                                table.meta.columns[*index].tag,
                                &table.meta.columns[*index].name,
                            )
                            .ok()?
                        } else {
                            row[*index].clone()
                        };
                        Some(CascadeValueKey::from(&value))
                    })
                    .collect::<Option<Vec<_>>>()
            };
            if let Some(new_key) = new_identity {
                if new_key != key {
                    table_locks.insert((database.clone(), mutation.table_name.clone(), new_key));
                }
            }
            if uses_transaction_row_ids {
                table_locks.insert((database.clone(), mutation.table_name.clone(), key.clone()));
            }
            table_targets.rows.insert(key, values);
        }
        if row_write_target_predicate(&table_targets).is_none() {
            continue;
        }
        targets.locks.extend(table_locks);
        targets.locks.extend(
            table_targets
                .rows
                .keys()
                .cloned()
                .map(|key| (database.clone(), mutation.table_name.clone(), key)),
        );
        targets
            .tables
            .insert(mutation.table_name.clone(), table_targets);
    }
    targets
}

fn committed_row_target_changed(
    snapshot_dir: &Path,
    data_dir: &Path,
    targets: &RowWriteTargets,
    transaction_row_ids: &HashMap<OsString, Vec<u64>>,
) -> Result<bool, Error> {
    for (table_name, table_targets) in &targets.tables {
        let snapshot = open_table(snapshot_dir, table_name)?;
        let committed = open_table(data_dir, table_name)?;
        if snapshot.meta.columns.len() != committed.meta.columns.len()
            || snapshot
                .meta
                .columns
                .iter()
                .zip(&committed.meta.columns)
                .any(|(before, after)| before.name != after.name || before.tag != after.tag)
        {
            return Ok(true);
        }
        if !table_targets.row_ids.is_empty() {
            let Some(snapshot_ids) = transaction_row_ids
                .iter()
                .find_map(|(name, ids)| (name.to_string_lossy() == *table_name).then_some(ids))
            else {
                return Ok(true);
            };
            let snapshot_rows = table_rows(&snapshot);
            let committed_rows = table_rows(&committed);
            if snapshot_ids.len() != snapshot_rows.len() {
                return Ok(true);
            }
            let Some(committed_ids) =
                transaction_row_identity_ids(data_dir, data_dir, table_name, &committed_rows)
            else {
                return Ok(true);
            };
            if committed_ids.len() != committed_rows.len() {
                return Ok(true);
            }
            for row_id in &table_targets.row_ids {
                let Some(snapshot_index) = snapshot_ids
                    .iter()
                    .position(|candidate| candidate == row_id)
                else {
                    return Ok(true);
                };
                let Some(committed_index) = committed_ids
                    .iter()
                    .position(|candidate| candidate == row_id)
                else {
                    return Ok(true);
                };
                if !rows_equal(
                    &snapshot_rows[snapshot_index],
                    &committed_rows[committed_index],
                ) {
                    return Ok(true);
                }
            }
            continue;
        }
        let identity_indexes = table_targets
            .identity_columns
            .iter()
            .map(|column| {
                snapshot
                    .column_index(column)
                    .ok_or_else(|| Error::new("row lock identity column disappeared"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        for expected_identity in table_targets.rows.values() {
            let locate = |table: &Table| {
                (0..table.row_count()).find(|row_index| {
                    identity_indexes.iter().zip(expected_identity).all(
                        |(column_index, expected)| {
                            table.columns[*column_index][*row_index] == *expected
                        },
                    )
                })
            };
            let Some(snapshot_row) = locate(&snapshot) else {
                return Ok(true);
            };
            let Some(committed_row) = locate(&committed) else {
                return Ok(true);
            };
            let unchanged = snapshot
                .columns
                .iter()
                .zip(&committed.columns)
                .all(|(before, after)| before[snapshot_row] == after[committed_row]);
            if !unchanged {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn restrict_mutation_to_row_targets(sql: &str, targets: &RowWriteTargets) -> Option<String> {
    let statements = split_statements(sql).ok()?;
    if statements.len() != 1 {
        return None;
    }
    let statement = statements[0];
    let mutation = parse_mutation(statement).ok()?;
    let table_targets = targets.tables.get(&mutation.table_name)?;
    let target_predicate = row_write_target_predicate(table_targets)?;
    let returning_at = find_keyword_outside(statement, 0, "returning");
    let statement_end = returning_at.unwrap_or(statement.len());
    let where_at = find_keyword_outside(statement, 0, "where");
    let prefix_end = where_at.unwrap_or(statement_end);
    let mut restricted = statement[..prefix_end].trim_end().to_string();
    if let Some(where_at) = where_at {
        let predicate_start = skip_space(statement, where_at + "where".len());
        let predicate = statement[predicate_start..statement_end].trim();
        restricted.push_str(" WHERE (");
        restricted.push_str(predicate);
        restricted.push_str(") AND ");
        restricted.push_str(&target_predicate);
    } else {
        restricted.push_str(" WHERE ");
        restricted.push_str(&target_predicate);
    }
    if let Some(returning_at) = returning_at {
        restricted.push(' ');
        restricted.push_str(statement[returning_at..].trim());
    }
    Some(restricted)
}

fn serializable_row_state(data_dir: &Path, table_name: &str) -> Option<SerializableRowState> {
    let table = open_table(data_dir, table_name).ok()?;
    let options = load_schema_options(data_dir, table_name, &table).ok()?;
    let primary_keys = options
        .iter()
        .enumerate()
        .filter_map(|(index, option)| option.primary_key.then_some(index))
        .collect::<Vec<_>>();
    if primary_keys.is_empty() {
        return None;
    }
    let mut rows = HashMap::new();
    for row_index in 0..table.row_count() {
        let row = table
            .columns
            .iter()
            .map(|column| column[row_index].clone())
            .collect::<Vec<_>>();
        let key = primary_keys
            .iter()
            .map(|index| CascadeValueKey::from(&row[*index]))
            .collect();
        rows.insert(key, row);
    }
    Some(rows)
}

fn serializable_transaction_row_state(
    data_dir: &Path,
    table_name: &str,
    transaction_row_ids: &HashMap<OsString, Vec<u64>>,
) -> Option<SerializableRowState> {
    if let Some(rows) = serializable_row_state(data_dir, table_name) {
        return Some(rows);
    }
    let ids = transaction_row_ids
        .iter()
        .find_map(|(name, ids)| (name.to_string_lossy() == table_name).then_some(ids))?;
    let table = open_table(data_dir, table_name).ok()?;
    if ids.len() != table.row_count() {
        return None;
    }
    let mut rows = HashMap::with_capacity(ids.len());
    for (row_id, row_index) in ids.iter().zip(0..table.row_count()) {
        let row = table
            .columns
            .iter()
            .map(|column| column[row_index].clone())
            .collect::<Vec<_>>();
        if rows
            .insert(vec![CascadeValueKey::TransactionRowId(*row_id)], row)
            .is_some()
        {
            return None;
        }
    }
    Some(rows)
}

fn table_rows(table: &Table) -> Vec<Vec<Scalar>> {
    (0..table.row_count())
        .map(|row_index| {
            table
                .columns
                .iter()
                .map(|column| column[row_index].clone())
                .collect()
        })
        .collect()
}

fn cache_transaction_row_identity_ids(
    cache: &mut RowIdentityVersionCache,
    version_key: RowIdentityVersionKey,
    rows: Vec<Vec<Scalar>>,
    ids: Vec<u64>,
) -> bool {
    let estimated_bytes = rows
        .iter()
        .map(|row| {
            std::mem::size_of::<Vec<Scalar>>()
                + row
                    .iter()
                    .map(|value| {
                        std::mem::size_of::<Scalar>()
                            + match value {
                                Scalar::Text(text) => text.len(),
                                _ => 0,
                            }
                    })
                    .sum::<usize>()
        })
        .sum::<usize>();
    if ids.len() > MAX_CACHED_TRANSACTION_ROW_IDS
        || estimated_bytes > MAX_CACHED_TRANSACTION_ROW_BYTES
    {
        return false;
    }
    if cache.versions.contains_key(&version_key) {
        let old_ids = cache.versions[&version_key].ids.len();
        let old_bytes = cache.versions[&version_key].estimated_bytes;
        if cache.retained_ids - old_ids + ids.len() > MAX_CACHED_TRANSACTION_ROW_IDS
            || cache.retained_bytes - old_bytes + estimated_bytes > MAX_CACHED_TRANSACTION_ROW_BYTES
        {
            let old = cache.versions.remove(&version_key).unwrap();
            cache.retained_ids -= old.ids.len();
            cache.retained_bytes -= old.estimated_bytes;
            cache.insertion_order.retain(|key| key != &version_key);
            return false;
        }
        let version = cache.versions.get_mut(&version_key).unwrap();
        cache.retained_ids = cache.retained_ids - version.ids.len() + ids.len();
        cache.retained_bytes = cache.retained_bytes - version.estimated_bytes + estimated_bytes;
        version.rows = rows;
        version.ids = ids;
        version.estimated_bytes = estimated_bytes;
        return true;
    }
    while cache.versions.len() >= MAX_CACHED_TRANSACTION_ROW_VERSIONS
        || cache.retained_ids + ids.len() > MAX_CACHED_TRANSACTION_ROW_IDS
        || cache.retained_bytes + estimated_bytes > MAX_CACHED_TRANSACTION_ROW_BYTES
    {
        let Some(oldest_key) = cache.insertion_order.pop_front() else {
            break;
        };
        if let Some(oldest) = cache.versions.remove(&oldest_key) {
            cache.retained_ids -= oldest.ids.len();
            cache.retained_bytes -= oldest.estimated_bytes;
        }
    }
    if cache.versions.len() >= MAX_CACHED_TRANSACTION_ROW_VERSIONS
        || cache.retained_ids + ids.len() > MAX_CACHED_TRANSACTION_ROW_IDS
        || cache.retained_bytes + estimated_bytes > MAX_CACHED_TRANSACTION_ROW_BYTES
    {
        return false;
    }
    cache.retained_ids += ids.len();
    cache.retained_bytes += estimated_bytes;
    cache.insertion_order.push_back(version_key.clone());
    cache.versions.insert(
        version_key,
        RowIdentityVersion {
            rows,
            ids,
            estimated_bytes,
        },
    );
    true
}

fn transaction_row_identity_ids(
    snapshot_dir: &Path,
    database_dir: &Path,
    table_name: &str,
    rows: &[Vec<Scalar>],
) -> Option<Vec<u64>> {
    let snapshot_path = snapshot_dir.join("db").join(table_name);
    let database_path = database_dir.join("db").join(table_name);
    let snapshot_fingerprint = fingerprint_tree(&snapshot_path).ok()?;
    let version_key = (
        transaction_database_key(database_dir),
        table_name.to_owned(),
        snapshot_fingerprint,
    );
    let mut cache = ROW_IDENTITY_VERSIONS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(version) = cache.versions.get(&version_key) {
        return (version.ids.len() == rows.len()
            && version
                .rows
                .iter()
                .zip(rows)
                .all(|(known, current)| rows_equal(known, current)))
        .then(|| version.ids.clone());
    }
    if fingerprint_tree(&database_path).ok()? != snapshot_fingerprint {
        return None;
    }
    let ids = (0..rows.len())
        .map(|_| NEXT_TRANSACTION_ROW_ID.fetch_add(1, Ordering::Relaxed))
        .collect::<Vec<_>>();
    cache_transaction_row_identity_ids(&mut cache, version_key, rows.to_vec(), ids.clone())
        .then_some(ids)
}

fn publish_transaction_row_identity_ids(database_dir: &Path, table_name: &str, ids: &[u64]) {
    let Ok(table) = open_table(database_dir, table_name) else {
        return;
    };
    if table.row_count() != ids.len() {
        return;
    }
    let Ok(fingerprint) = fingerprint_tree(&database_dir.join("db").join(table_name)) else {
        return;
    };
    let version_key = (
        transaction_database_key(database_dir),
        table_name.to_owned(),
        fingerprint,
    );
    let mut cache = ROW_IDENTITY_VERSIONS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache_transaction_row_identity_ids(&mut cache, version_key, table_rows(&table), ids.to_vec());
}

enum ConcurrentRowMerge {
    Merged,
    Conflict,
    UniqueConflict(String),
}

#[derive(Clone)]
enum TransactionRowSnapshot {
    PrimaryKey(SerializableRowState),
    Ordered {
        rows: Vec<Vec<Scalar>>,
        ids: Option<Vec<u64>>,
    },
}

fn transaction_row_snapshot(
    snapshot_dir: &Path,
    database_dir: &Path,
    table_name: &str,
) -> Option<TransactionRowSnapshot> {
    let table = open_table(snapshot_dir, table_name).ok()?;
    let options = load_schema_options(snapshot_dir, table_name, &table).ok()?;
    if options.iter().any(|option| option.primary_key) {
        serializable_row_state(snapshot_dir, table_name).map(TransactionRowSnapshot::PrimaryKey)
    } else {
        let rows = table_rows(&table);
        let ids = transaction_row_identity_ids(snapshot_dir, database_dir, table_name, &rows);
        Some(TransactionRowSnapshot::Ordered { rows, ids })
    }
}

enum TransactionRowIdentityMutation {
    Insert {
        table_name: String,
        before_count: usize,
    },
    Delete {
        table_name: String,
        removed: Vec<usize>,
    },
}

fn prepare_transaction_row_identity_mutation(
    snapshot_dir: &Path,
    sql: &str,
    row_ids: &HashMap<OsString, Vec<u64>>,
) -> Option<TransactionRowIdentityMutation> {
    if let Ok(mutation) = parse_mutation(sql) {
        let ids = row_ids.iter().find_map(|(name, ids)| {
            (name.to_string_lossy() == mutation.table_name).then_some(ids)
        })?;
        let table = open_table(snapshot_dir, &mutation.table_name).ok()?;
        if table.row_count() != ids.len() {
            return None;
        }
        if !mutation.delete {
            return None;
        }
        let query = if mutation.predicate.is_empty() {
            format!("SELECT * FROM {}", mutation.table_name)
        } else {
            format!(
                "SELECT * FROM {} WHERE {}",
                mutation.table_name, mutation.predicate
            )
        };
        let selected = execute_sql(snapshot_dir, &query).ok()?;
        let rows = table_rows(&table);
        let mut selected_rows = vec![false; rows.len()];
        let mut removed = Vec::with_capacity(selected.rows.len());
        for selected_row in selected.rows {
            let index = rows
                .iter()
                .enumerate()
                .find(|(index, row)| !selected_rows[*index] && rows_equal(row, &selected_row))
                .map(|(index, _)| index)?;
            selected_rows[index] = true;
            removed.push(index);
        }
        return Some(TransactionRowIdentityMutation::Delete {
            table_name: mutation.table_name,
            removed,
        });
    }
    let insert = parse_insert(sql).ok()?;
    let ids = row_ids
        .iter()
        .find_map(|(name, ids)| (name.to_string_lossy() == insert.table_name).then_some(ids))?;
    let table = open_table(snapshot_dir, &insert.table_name).ok()?;
    (table.row_count() == ids.len()).then_some(TransactionRowIdentityMutation::Insert {
        table_name: insert.table_name,
        before_count: table.row_count(),
    })
}

fn apply_transaction_row_identity_mutation(
    snapshot_dir: &Path,
    mutation: TransactionRowIdentityMutation,
    row_ids: &mut HashMap<OsString, Vec<u64>>,
) -> Result<(), Error> {
    match mutation {
        TransactionRowIdentityMutation::Insert {
            table_name,
            before_count,
        } => {
            let table = open_table(snapshot_dir, &table_name)?;
            let ids = row_ids
                .iter_mut()
                .find_map(|(name, ids)| (name.to_string_lossy() == table_name).then_some(ids))
                .ok_or_else(|| Error::with_sqlstate("40001", "row identity history was lost"))?;
            if table.row_count() < before_count || ids.len() != before_count {
                return Err(Error::with_sqlstate(
                    "40001",
                    "insert could not be reconciled with row identity history",
                ));
            }
            ids.extend(
                (before_count..table.row_count())
                    .map(|_| NEXT_TRANSACTION_ROW_ID.fetch_add(1, Ordering::Relaxed)),
            );
            if ids.len() != table.row_count() {
                return Err(Error::with_sqlstate(
                    "40001",
                    "insert changed native rows outside the tracked append",
                ));
            }
        }
        TransactionRowIdentityMutation::Delete {
            table_name,
            mut removed,
        } => {
            let ids = row_ids
                .iter_mut()
                .find_map(|(name, ids)| (name.to_string_lossy() == table_name).then_some(ids))
                .ok_or_else(|| Error::with_sqlstate("40001", "row identity history was lost"))?;
            removed.sort_unstable();
            for index in removed.into_iter().rev() {
                if index >= ids.len() {
                    return Err(Error::with_sqlstate(
                        "40001",
                        "delete could not be reconciled with row identity history",
                    ));
                }
                ids.remove(index);
            }
            let table = open_table(snapshot_dir, &table_name)?;
            if ids.len() != table.row_count() {
                return Err(Error::with_sqlstate(
                    "40001",
                    "delete changed native rows outside the tracked selection",
                ));
            }
        }
    }
    Ok(())
}

fn invalidate_unaligned_transaction_row_ids(
    snapshot_dir: &Path,
    row_ids: &mut HashMap<OsString, Vec<u64>>,
) {
    let invalid = row_ids
        .iter()
        .filter_map(|(name, ids)| {
            let table = open_table(snapshot_dir, &name.to_string_lossy()).ok()?;
            (table.row_count() != ids.len()).then_some(name.clone())
        })
        .collect::<Vec<_>>();
    for name in invalid {
        row_ids.remove(&name);
    }
}

fn merge_concurrent_rows(
    transaction_root: &Path,
    data_dir: &Path,
    table_name: &str,
    base_snapshot: &TransactionRowSnapshot,
    staged_row_ids: Option<&mut Vec<u64>>,
) -> Result<ConcurrentRowMerge, Error> {
    let staged = match open_table(transaction_root, table_name) {
        Ok(table) => table,
        Err(_) => return Ok(ConcurrentRowMerge::Conflict),
    };
    let committed = match open_table(data_dir, table_name) {
        Ok(table) => table,
        Err(_) => return Ok(ConcurrentRowMerge::Conflict),
    };
    if staged.meta != committed.meta
        || staged.meta.partition_by != qdb_types::PARTITION_BY_NONE
        || staged.meta.wal_enabled
        || staged.meta.timestamp_index != -1
    {
        return Ok(ConcurrentRowMerge::Conflict);
    }
    let staged_options = load_schema_options(transaction_root, table_name, &staged)?;
    let committed_options = load_schema_options(data_dir, table_name, &committed)?;
    if staged_options != committed_options {
        return Ok(ConcurrentRowMerge::Conflict);
    }
    if let TransactionRowSnapshot::Ordered {
        rows: base_rows,
        ids: Some(base_ids),
    } = base_snapshot
    {
        if let Some(staged_ids) = staged_row_ids.as_deref() {
            let staged_rows = table_rows(&staged);
            let committed_rows = table_rows(&committed);
            let Some(committed_ids) =
                transaction_row_identity_ids(data_dir, data_dir, table_name, &committed_rows)
            else {
                return Ok(ConcurrentRowMerge::Conflict);
            };
            if base_ids.len() != base_rows.len()
                || staged_ids.len() != staged_rows.len()
                || committed_ids.len() != committed_rows.len()
            {
                return Ok(ConcurrentRowMerge::Conflict);
            }
            let row_map = |ids: &[u64], rows: &[Vec<Scalar>]| {
                let mut mapped = HashMap::with_capacity(ids.len());
                for (id, row) in ids.iter().zip(rows) {
                    if mapped.insert(*id, row.clone()).is_some() {
                        return None;
                    }
                }
                Some(mapped)
            };
            let Some(base_by_id) = row_map(base_ids, base_rows) else {
                return Ok(ConcurrentRowMerge::Conflict);
            };
            let Some(staged_by_id) = row_map(staged_ids, &staged_rows) else {
                return Ok(ConcurrentRowMerge::Conflict);
            };
            let Some(committed_by_id) = row_map(&committed_ids, &committed_rows) else {
                return Ok(ConcurrentRowMerge::Conflict);
            };
            let changed_ids = base_by_id
                .keys()
                .chain(staged_by_id.keys())
                .filter(|id| base_by_id.get(*id) != staged_by_id.get(*id))
                .copied()
                .collect::<HashSet<_>>();
            if changed_ids
                .iter()
                .any(|id| base_by_id.get(id) != committed_by_id.get(id))
            {
                return Ok(ConcurrentRowMerge::Conflict);
            }
            if staged_by_id
                .keys()
                .any(|id| !base_by_id.contains_key(id) && committed_by_id.contains_key(id))
            {
                return Ok(ConcurrentRowMerge::Conflict);
            }
            let mut merged_rows = Vec::with_capacity(
                committed_rows.len() + staged_rows.len().saturating_sub(base_rows.len()),
            );
            let mut merged_ids = Vec::with_capacity(merged_rows.capacity());
            for (id, row) in committed_ids.iter().zip(&committed_rows) {
                if changed_ids.contains(id) {
                    if let Some(staged_row) = staged_by_id.get(id) {
                        merged_ids.push(*id);
                        merged_rows.push(staged_row.clone());
                    }
                } else {
                    merged_ids.push(*id);
                    merged_rows.push(row.clone());
                }
            }
            for (id, row) in staged_ids.iter().zip(&staged_rows) {
                if !base_by_id.contains_key(id) {
                    merged_ids.push(*id);
                    merged_rows.push(row.clone());
                }
            }
            replace_table_rows(transaction_root, table_name, &merged_rows)?;
            if let Some(staged_ids) = staged_row_ids {
                *staged_ids = merged_ids;
            }
            return Ok(ConcurrentRowMerge::Merged);
        }
    }
    if let TransactionRowSnapshot::Ordered {
        rows: base_rows, ..
    } = base_snapshot
    {
        let staged_rows = table_rows(&staged);
        let committed_rows = table_rows(&committed);
        let starts_with = |rows: &[Vec<Scalar>], prefix: &[Vec<Scalar>]| {
            rows.len() >= prefix.len()
                && rows
                    .iter()
                    .zip(prefix)
                    .all(|(row, expected)| rows_equal(row, expected))
        };
        if !starts_with(&staged_rows, base_rows) || !starts_with(&committed_rows, base_rows) {
            return Ok(ConcurrentRowMerge::Conflict);
        }
        let mut merged = committed_rows;
        merged.extend(staged_rows.into_iter().skip(base_rows.len()));
        replace_table_rows(transaction_root, table_name, &merged)?;
        return Ok(ConcurrentRowMerge::Merged);
    }
    let TransactionRowSnapshot::PrimaryKey(base_rows) = base_snapshot else {
        unreachable!("all transaction row snapshot variants are handled")
    };
    let Some(staged_rows) = serializable_row_state(transaction_root, table_name) else {
        return Ok(ConcurrentRowMerge::Conflict);
    };
    let Some(committed_rows) = serializable_row_state(data_dir, table_name) else {
        return Ok(ConcurrentRowMerge::Conflict);
    };
    let changed_keys = base_rows
        .keys()
        .chain(staged_rows.keys())
        .filter(|key| base_rows.get(*key) != staged_rows.get(*key))
        .cloned()
        .collect::<HashSet<_>>();
    if changed_keys
        .iter()
        .any(|key| base_rows.get(key) != committed_rows.get(key))
    {
        for key in &changed_keys {
            if base_rows.get(key).is_none()
                && staged_rows.contains_key(key)
                && committed_rows.contains_key(key)
            {
                let constraint = committed_options
                    .iter()
                    .find(|option| option.primary_key)
                    .and_then(|option| option.primary_key_name.clone())
                    .unwrap_or_else(|| format!("{table_name}_pkey"));
                return Ok(ConcurrentRowMerge::UniqueConflict(constraint));
            }
        }
        return Ok(ConcurrentRowMerge::Conflict);
    }

    let staged_order = table_rows(&staged);
    let committed_order = table_rows(&committed);
    let primary_keys = staged_options
        .iter()
        .enumerate()
        .filter_map(|(index, option)| option.primary_key.then_some(index))
        .collect::<Vec<_>>();
    let row_key = |row: &[Scalar]| {
        primary_keys
            .iter()
            .map(|index| CascadeValueKey::from(&row[*index]))
            .collect::<SerializableRowKey>()
    };
    let row_ids_by_key = if let Some(staged_ids) = staged_row_ids.as_deref() {
        if staged_ids.len() != staged_order.len() {
            return Ok(ConcurrentRowMerge::Conflict);
        }
        let Some(committed_ids) =
            transaction_row_identity_ids(data_dir, data_dir, table_name, &committed_order)
        else {
            return Ok(ConcurrentRowMerge::Conflict);
        };
        if committed_ids.len() != committed_order.len() {
            return Ok(ConcurrentRowMerge::Conflict);
        }
        let id_by_key = |rows: &[Vec<Scalar>], ids: &[u64]| {
            rows.iter()
                .zip(ids)
                .map(|(row, id)| (row_key(row), *id))
                .collect::<HashMap<_, _>>()
        };
        Some((
            id_by_key(&staged_order, staged_ids),
            id_by_key(&committed_order, &committed_ids),
        ))
    } else {
        None
    };
    let staged_order = staged_order
        .into_iter()
        .map(|row| (row_key(&row), row))
        .collect::<Vec<_>>();
    let mut merged = Vec::with_capacity(committed.row_count() + staged.row_count());
    let mut merged_ids = Vec::with_capacity(merged.capacity());
    for row in committed_order {
        let key = row_key(&row);
        if changed_keys.contains(&key) {
            if let Some(updated) = staged_rows.get(&key) {
                if let Some((staged_id_by_key, _)) = &row_ids_by_key {
                    let Some(id) = staged_id_by_key.get(&key) else {
                        return Ok(ConcurrentRowMerge::Conflict);
                    };
                    merged_ids.push(*id);
                }
                merged.push(updated.clone());
            }
        } else {
            if let Some((_, committed_id_by_key)) = &row_ids_by_key {
                let Some(id) = committed_id_by_key.get(&key) else {
                    return Ok(ConcurrentRowMerge::Conflict);
                };
                merged_ids.push(*id);
            }
            merged.push(row);
        }
    }
    for (key, row) in staged_order {
        if changed_keys.contains(&key) && !base_rows.contains_key(&key) {
            if let Some((staged_id_by_key, _)) = &row_ids_by_key {
                let Some(id) = staged_id_by_key.get(&key) else {
                    return Ok(ConcurrentRowMerge::Conflict);
                };
                merged_ids.push(*id);
            }
            merged.push(row);
        }
    }
    replace_table_rows(transaction_root, table_name, &merged)?;
    if let Some(staged_ids) = staged_row_ids {
        *staged_ids = merged_ids;
    }
    Ok(ConcurrentRowMerge::Merged)
}

fn serializable_write_candidates(sql: &str) -> HashSet<OsString> {
    let mut candidates = HashSet::new();
    let Ok(statements) = split_statements(sql) else {
        return candidates;
    };
    for statement in statements {
        let statement = statement.trim();
        let lower = statement.to_ascii_lowercase();
        let table = if lower.starts_with("insert") {
            parse_insert(statement).ok().map(|insert| insert.table_name)
        } else if lower.starts_with("update") || lower.starts_with("delete") {
            parse_mutation(statement)
                .ok()
                .map(|mutation| mutation.table_name)
        } else {
            None
        };
        if let Some(table) = table {
            candidates.insert(OsString::from(table.to_ascii_lowercase()));
        }
    }
    candidates
}

fn serializable_has_untracked_write(sql: &str) -> bool {
    let Ok(statements) = split_statements(sql) else {
        return true;
    };
    statements.into_iter().any(|statement| {
        if !is_transactional_write(statement) {
            return false;
        }
        let trimmed = statement.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("insert") {
            parse_insert(trimmed).is_err()
        } else if lower.starts_with("update") || lower.starts_with("delete") {
            parse_mutation(trimmed).is_err()
        } else {
            true
        }
    })
}

fn serializable_changed_row_keys(
    before: &SerializableRowState,
    after: &SerializableRowState,
) -> HashSet<SerializableRowKey> {
    before
        .iter()
        .filter_map(|(key, row)| (after.get(key) != Some(row)).then_some(key.clone()))
        .chain(
            after
                .iter()
                .filter_map(|(key, row)| (before.get(key) != Some(row)).then_some(key.clone())),
        )
        .collect()
}

fn serializable_broad_writes(
    changed_tables: &HashSet<OsString>,
    row_writes: &SerializableRowSets,
    force_broad: bool,
) -> HashSet<OsString> {
    if force_broad {
        return changed_tables.clone();
    }
    changed_tables
        .iter()
        .filter(|table| !row_writes.contains_key(*table))
        .cloned()
        .collect()
}

fn serializable_constraint_read_targets(
    data_dir: &Path,
    sql: &str,
) -> Result<(HashSet<OsString>, bool), Error> {
    let mut touched = HashSet::new();
    for statement in split_statements(sql)? {
        let statement = statement.trim();
        if statement
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("insert"))
        {
            touched.insert(parse_insert(statement)?.table_name.to_ascii_lowercase());
        } else if statement
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("update"))
            || statement
                .get(..6)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("delete"))
        {
            touched.insert(parse_mutation(statement)?.table_name);
        } else if is_transactional_write(statement) {
            // Unknown writes may consult arbitrary catalog or constraint state.
            return Ok((HashSet::new(), true));
        }
    }
    if touched.is_empty() {
        return Ok((HashSet::new(), false));
    }

    // DML evaluates its target rows and immediate PK/UNIQUE constraints. FK
    // validation also reads the referenced table, while parent mutations read
    // dependent child tables to prevent orphaning. Track both endpoints of
    // every FK incident to a table this statement changes.
    let mut reads = touched
        .iter()
        .cloned()
        .map(OsString::from)
        .collect::<HashSet<_>>();
    for table_name in native_constraint_table_names(data_dir)? {
        let table = open_table(data_dir, &table_name)?;
        for option in load_schema_options(data_dir, &table_name, &table)? {
            let Some(reference) = option.reference else {
                continue;
            };
            let Some((parent, _)) = reference.split_once('.') else {
                continue;
            };
            let parent = parent.to_ascii_lowercase();
            let child = table_name.to_ascii_lowercase();
            if touched.contains(&child) || touched.contains(&parent) {
                reads.insert(OsString::from(child));
                reads.insert(OsString::from(parent));
            }
        }
    }
    Ok((reads, false))
}

fn select_one_from_position(sql: &str) -> Option<usize> {
    sql.get(..6)
        .filter(|prefix| prefix.eq_ignore_ascii_case("select"))?;
    let from_at = find_keyword_outside(sql, 6, "from")?;
    (sql[6..from_at].trim() == "1").then_some(from_at)
}

fn normalize_quoted_identifiers(sql: &str) -> Result<String, Error> {
    let bytes = sql.as_bytes();
    let mut normalized = String::with_capacity(sql.len());
    let mut index = 0;
    let mut in_string = false;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' => {
                normalized.push('\'');
                if in_string && bytes.get(index + 1) == Some(&b'\'') {
                    normalized.push('\'');
                    index += 2;
                    continue;
                }
                in_string = !in_string;
                index += 1;
            }
            b'"' if !in_string => {
                index += 1;
                let mut identifier = String::new();
                let mut closed = false;
                while index < bytes.len() {
                    if bytes[index] == b'"' {
                        if bytes.get(index + 1) == Some(&b'"') {
                            identifier.push('"');
                            index += 2;
                        } else {
                            index += 1;
                            closed = true;
                            break;
                        }
                    } else {
                        let ch = sql[index..]
                            .chars()
                            .next()
                            .ok_or_else(|| Error::new("invalid quoted identifier"))?;
                        identifier.push(ch);
                        index += ch.len_utf8();
                    }
                }
                if !closed {
                    return Err(Error::new("unterminated quoted identifier"));
                }
                let mut chars = identifier.chars();
                let first = chars.next();
                if !first.is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
                    || chars.any(|ch| !ch.is_ascii_alphanumeric() && ch != '_')
                {
                    return Err(Error::new(
                        "quoted SQL identifiers must use ASCII letters, digits, and underscores",
                    ));
                }
                normalized.push_str(&identifier.to_ascii_lowercase());
            }
            _ => {
                let ch = sql[index..]
                    .chars()
                    .next()
                    .ok_or_else(|| Error::new("invalid SQL text"))?;
                normalized.push(ch);
                index += ch.len_utf8();
            }
        }
    }
    let leading = normalized.len() - normalized.trim_start().len();
    let lower = normalized[leading..].to_ascii_lowercase();
    if lower.starts_with("select t.* from ") {
        let star = leading + "select ".len();
        normalized.replace_range(star..star + "t.*".len(), "*");
    }
    Ok(normalize_limit_offset(&normalized))
}

fn normalize_limit_offset(sql: &str) -> String {
    let Some(limit_at) = find_keyword_outside(sql, 0, "limit") else {
        return sql.to_string();
    };
    let Some(offset_at) = find_keyword_outside(sql, limit_at + "limit".len(), "offset") else {
        return sql.to_string();
    };
    let Ok(limit) = sql[limit_at + "limit".len()..offset_at]
        .trim()
        .parse::<i64>()
    else {
        return sql.to_string();
    };
    let suffix = sql[offset_at + "offset".len()..].trim();
    let has_semicolon = suffix.ends_with(';');
    let offset = suffix.trim_end_matches(';').trim().parse::<i64>();
    let Ok(offset) = offset else {
        return sql.to_string();
    };
    if limit < 0 || offset < 0 {
        return sql.to_string();
    }
    let Some(end) = offset.checked_add(limit) else {
        return sql.to_string();
    };
    format!(
        "{} LIMIT {offset}, {end}{}",
        sql[..limit_at].trim_end(),
        if has_semicolon { ";" } else { "" }
    )
}

fn copy_native_tree(source: &Path, target: &Path) -> Result<(), Error> {
    fs::create_dir_all(target)
        .map_err(|error| Error::new(format!("cannot create native staging directory: {error}")))?;
    for entry in fs::read_dir(source)
        .map_err(|error| Error::new(format!("cannot read native database directory: {error}")))?
    {
        let entry = entry
            .map_err(|error| Error::new(format!("cannot read native database entry: {error}")))?;
        let file_type = entry.file_type().map_err(|error| {
            Error::new(format!("cannot inspect native database entry: {error}"))
        })?;
        let destination = target.join(entry.file_name());
        if file_type.is_dir() {
            copy_native_tree(&entry.path(), &destination)?;
        } else if file_type.is_file() {
            fs::copy(entry.path(), &destination)
                .and_then(|_| fs::File::open(&destination)?.sync_all())
                .map_err(|error| {
                    Error::new(format!("cannot copy native database file: {error}"))
                })?;
        } else {
            return Err(Error::new(
                "transaction snapshot refuses non-regular database entries",
            ));
        }
    }
    sync_directory(target)
}

fn fingerprint_tree(root: &Path) -> Result<u64, Error> {
    fn collect(root: &Path, current: &Path, entries: &mut Vec<PathBuf>) -> Result<(), Error> {
        for item in fs::read_dir(current)
            .map_err(|error| Error::new(format!("cannot scan transaction database: {error}")))?
        {
            let item = item.map_err(|error| {
                Error::new(format!("cannot inspect transaction database: {error}"))
            })?;
            let path = item.path();
            entries.push(path.strip_prefix(root).unwrap().to_path_buf());
            if item
                .file_type()
                .map_err(|error| {
                    Error::new(format!("cannot inspect transaction entry type: {error}"))
                })?
                .is_dir()
            {
                collect(root, &path, entries)?;
            }
        }
        Ok(())
    }
    if root.is_file() {
        let mut hasher = DefaultHasher::new();
        let mut file = fs::File::open(root)
            .map_err(|error| Error::new(format!("cannot read transaction entry: {error}")))?;
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let count = file.read(&mut buffer).map_err(|error| {
                Error::new(format!("cannot fingerprint transaction entry: {error}"))
            })?;
            if count == 0 {
                break;
            }
            hasher.write(&buffer[..count]);
        }
        return Ok(hasher.finish());
    }
    let mut entries = Vec::new();
    if root.exists() {
        collect(root, root, &mut entries)?;
    }
    entries.sort();
    let mut hasher = DefaultHasher::new();
    for relative in entries {
        relative.hash(&mut hasher);
        let path = root.join(&relative);
        let metadata = fs::metadata(&path).map_err(|error| {
            Error::new(format!("cannot read transaction entry metadata: {error}"))
        })?;
        metadata.is_dir().hash(&mut hasher);
        if metadata.is_file() {
            let mut file = fs::File::open(path)
                .map_err(|error| Error::new(format!("cannot read transaction entry: {error}")))?;
            let mut buffer = [0_u8; 64 * 1024];
            loop {
                let count = file.read(&mut buffer).map_err(|error| {
                    Error::new(format!("cannot fingerprint transaction entry: {error}"))
                })?;
                if count == 0 {
                    break;
                }
                hasher.write(&buffer[..count]);
            }
        }
    }
    Ok(hasher.finish())
}

fn native_database_fingerprints(data_dir: &Path) -> Result<HashMap<OsString, u64>, Error> {
    let root = data_dir.join("db");
    let mut fingerprints = HashMap::new();
    if !root.exists() {
        return Ok(fingerprints);
    }
    for entry in fs::read_dir(&root)
        .map_err(|error| Error::new(format!("cannot scan transaction database: {error}")))?
    {
        let entry = entry
            .map_err(|error| Error::new(format!("cannot inspect transaction database: {error}")))?;
        fingerprints.insert(entry.file_name(), fingerprint_tree(&entry.path())?);
    }
    Ok(fingerprints)
}

fn copy_native_entry(source: &Path, destination: &Path) -> Result<(), Error> {
    let file_type = fs::symlink_metadata(source)
        .map_err(|error| Error::new(format!("cannot inspect transaction entry: {error}")))?
        .file_type();
    if file_type.is_dir() {
        copy_native_tree(source, destination)
    } else if file_type.is_file() {
        fs::copy(source, destination)
            .and_then(|_| fs::File::open(destination)?.sync_all())
            .map(|_| ())
            .map_err(|error| Error::new(format!("cannot copy transaction entry: {error}")))
    } else {
        Err(Error::new(
            "transaction snapshot refuses non-regular database entries",
        ))
    }
}

fn changed_database_entries(
    staged: &HashMap<OsString, u64>,
    base: &HashMap<OsString, u64>,
) -> HashSet<OsString> {
    staged
        .keys()
        .chain(base.keys())
        .filter(|name| staged.get(*name) != base.get(*name))
        .cloned()
        .collect()
}

fn merge_read_committed_snapshot(
    transaction_root: &Path,
    data_dir: &Path,
    base_entries: &mut HashMap<OsString, u64>,
    base_row_states: &mut HashMap<OsString, TransactionRowSnapshot>,
    transaction_row_ids: &mut HashMap<OsString, Vec<u64>>,
) -> Result<(), Error> {
    let committed_entries = native_database_fingerprints(data_dir)?;
    let staged_db = transaction_root.join("db");
    let staged_entries = native_database_fingerprints(transaction_root)?;
    let local_changes = changed_database_entries(&staged_entries, base_entries);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::new(format!("system clock before Unix epoch: {error}")))?
        .as_nanos();
    let refresh = transaction_root.join(format!(".qdb-rust-refresh-{nonce}"));
    let next_db = refresh.join("db");
    fs::create_dir_all(&refresh).map_err(|error| {
        Error::new(format!("cannot prepare transaction read snapshot: {error}"))
    })?;
    let committed_db = data_dir.join("db");
    if committed_db.exists() {
        if let Err(error) = copy_native_tree(&committed_db, &next_db) {
            let _ = fs::remove_dir_all(&refresh);
            return Err(error);
        }
    } else if let Err(error) = fs::create_dir_all(&next_db) {
        let _ = fs::remove_dir_all(&refresh);
        return Err(Error::new(format!(
            "cannot create empty transaction read snapshot: {error}"
        )));
    }

    let mut merged_concurrent_tables = HashSet::new();
    for name in &local_changes {
        if committed_entries.get(name) != base_entries.get(name) {
            let Some(base_rows) = base_row_states.get(name) else {
                let _ = fs::remove_dir_all(&refresh);
                return Err(Error::with_sqlstate(
                    "40001",
                    "could not serialize transaction because the database changed concurrently",
                ));
            };
            let table_name = name.to_string_lossy();
            let staged_ids = transaction_row_ids.get_mut(name);
            match merge_concurrent_rows(
                transaction_root,
                data_dir,
                &table_name,
                base_rows,
                staged_ids,
            ) {
                Ok(ConcurrentRowMerge::Merged) => {
                    let Some(current_rows) =
                        transaction_row_snapshot(data_dir, data_dir, &table_name)
                    else {
                        let _ = fs::remove_dir_all(&refresh);
                        return Err(Error::with_sqlstate(
                            "40001",
                            "could not serialize transaction because the table schema changed concurrently",
                        ));
                    };
                    base_row_states.insert(name.clone(), current_rows);
                    merged_concurrent_tables.insert(name.clone());
                }
                Ok(ConcurrentRowMerge::UniqueConflict(constraint)) => {
                    let _ = fs::remove_dir_all(&refresh);
                    return Err(Error::with_sqlstate(
                        "23505",
                        format!("duplicate key value violates unique constraint \"{constraint}\""),
                    ));
                }
                Ok(ConcurrentRowMerge::Conflict) => {
                    let _ = fs::remove_dir_all(&refresh);
                    return Err(Error::with_sqlstate(
                        "40001",
                        "could not serialize transaction because the database changed concurrently",
                    ));
                }
                Err(error) => {
                    let _ = fs::remove_dir_all(&refresh);
                    return Err(error);
                }
            }
        }
        let source = staged_db.join(name);
        let destination = next_db.join(name);
        if destination.exists() {
            let remove = if destination.is_dir() {
                fs::remove_dir_all(&destination)
            } else {
                fs::remove_file(&destination)
            };
            if let Err(error) = remove {
                let _ = fs::remove_dir_all(&refresh);
                return Err(Error::new(format!(
                    "cannot merge transaction snapshot: {error}"
                )));
            }
        }
        if source.exists() {
            if let Err(error) = copy_native_entry(&source, &destination) {
                let _ = fs::remove_dir_all(&refresh);
                return Err(error);
            }
        }
    }

    let previous = transaction_root.join(format!(".qdb-rust-refresh-old-{nonce}"));
    fs::rename(&staged_db, &previous)
        .map_err(|error| Error::new(format!("cannot preserve transaction snapshot: {error}")))?;
    if let Err(error) = fs::rename(&next_db, &staged_db) {
        let _ = fs::rename(&previous, &staged_db);
        let _ = fs::remove_dir_all(&refresh);
        return Err(Error::new(format!(
            "cannot refresh transaction snapshot: {error}"
        )));
    }
    fs::remove_dir_all(&previous)
        .and_then(|_| fs::remove_dir_all(&refresh))
        .map_err(|error| {
            Error::new(format!(
                "cannot clean refreshed transaction snapshot: {error}"
            ))
        })?;

    let tracked_tables = base_row_states.keys().cloned().collect::<Vec<_>>();
    for name in tracked_tables {
        if local_changes.contains(&name) {
            continue;
        }
        let table_name = name.to_string_lossy();
        if let Ok(table) = open_table(data_dir, &table_name) {
            let rows = table_rows(&table);
            if let Some(ids) = transaction_row_identity_ids(data_dir, data_dir, &table_name, &rows)
            {
                transaction_row_ids.insert(name.clone(), ids);
            } else {
                transaction_row_ids.remove(&name);
            }
        } else {
            transaction_row_ids.remove(&name);
        }
        if let Some(snapshot) = transaction_row_snapshot(data_dir, data_dir, &table_name) {
            base_row_states.insert(name, snapshot);
        }
    }

    for name in committed_entries.keys() {
        if !local_changes.contains(name) || merged_concurrent_tables.contains(name) {
            base_entries.insert(name.clone(), committed_entries[name]);
        }
    }
    base_entries
        .retain(|name, _| local_changes.contains(name) || committed_entries.contains_key(name));
    Ok(())
}

fn sync_directory(path: &Path) -> Result<(), Error> {
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| Error::new(format!("cannot sync {}: {error}", path.display())))
}

pub(crate) fn recover_server_state(data_dir: &Path) -> Result<(), Error> {
    qdb_storage::recover_data_directory(data_dir)?;
    let mut removed_staging = false;
    for entry in fs::read_dir(data_dir)
        .map_err(|error| Error::new(format!("cannot scan data directory: {error}")))?
    {
        let entry =
            entry.map_err(|error| Error::new(format!("cannot inspect data directory: {error}")))?;
        if entry
            .file_type()
            .map_err(|error| Error::new(format!("cannot inspect data directory entry: {error}")))?
            .is_dir()
            && entry
                .file_name()
                .to_string_lossy()
                .starts_with(".qdb-rust-txn-stage-")
        {
            let Some(_stage_lock) = qdb_storage::DatabaseLock::try_exclusive(&entry.path())? else {
                continue;
            };
            fs::remove_dir_all(entry.path()).map_err(|error| {
                Error::new(format!(
                    "cannot remove abandoned transaction snapshot: {error}"
                ))
            })?;
            removed_staging = true;
        }
    }
    if removed_staging {
        sync_directory(data_dir)?;
    }
    Ok(())
}

fn create_staging_database(data_dir: &Path) -> Result<PathBuf, Error> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::new(format!("system clock before Unix epoch: {error}")))?
        .as_nanos();
    let staging_root = data_dir.join(format!(
        ".qdb-rust-txn-stage-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&staging_root)
        .map_err(|error| Error::new(format!("cannot create transaction staging root: {error}")))?;
    let database = data_dir.join("db");
    let staging_db = staging_root.join("db");
    let result = if database.exists() {
        copy_native_tree(&database, &staging_db)
    } else {
        fs::create_dir_all(&staging_db)
            .map_err(|error| Error::new(format!("cannot create staged database: {error}")))
    };
    if let Err(error) = result {
        let _ = fs::remove_dir_all(&staging_root);
        return Err(error);
    }
    Ok(staging_root)
}

fn publish_staged_database(data_dir: &Path, staging_root: &Path) -> Result<(), Error> {
    let database = data_dir.join("db");
    let stage_db = staging_root.join("db");
    let stage_new = data_dir.join(".qdb-rust-db-new");
    let old = data_dir.join(".qdb-rust-db-old");
    if let Err(error) = sync_directory(staging_root)
        .and_then(|_| {
            fs::create_dir_all(&database)
                .map_err(|e| Error::new(format!("cannot prepare database publication: {e}")))
        })
        .and_then(|_| sync_directory(data_dir))
        .and_then(|_| {
            fs::rename(&stage_db, &stage_new)
                .map_err(|e| Error::new(format!("cannot stage database publication: {e}")))
        })
        .and_then(|_| sync_directory(staging_root))
        .and_then(|_| sync_directory(data_dir))
    {
        let _ = fs::remove_dir_all(staging_root);
        return Err(error);
    }
    fs::remove_dir_all(staging_root)
        .map_err(|error| Error::new(format!("cannot remove transaction staging root: {error}")))?;
    if let Err(error) = fs::rename(&database, &old)
        .map_err(|e| Error::new(format!("cannot preserve committed database: {e}")))
        .and_then(|_| sync_directory(data_dir))
    {
        let _ = qdb_storage::recover_data_directory(data_dir);
        return Err(error);
    }
    if let Err(error) = fs::rename(&stage_new, &database)
        .map_err(|e| Error::new(format!("cannot publish transaction database: {e}")))
        .and_then(|_| sync_directory(data_dir))
    {
        let _ = qdb_storage::recover_data_directory(data_dir);
        return Err(error);
    }
    fs::remove_dir_all(&old).map_err(|error| {
        Error::new(format!("cannot remove previous database snapshot: {error}"))
    })?;
    sync_directory(data_dir)
}

pub struct Session {
    transaction_root: Option<PathBuf>,
    stage_lock: Option<qdb_storage::DatabaseLock>,
    savepoints: Vec<Savepoint>,
    base_entries: Option<HashMap<OsString, u64>>,
    isolation: TransactionIsolation,
    read_only: bool,
    deferrable: bool,
    safe_snapshot_acquired: bool,
    active_transaction_registered: bool,
    active_transaction_database: Option<PathBuf>,
    serializable_transaction_id: Option<u64>,
    serializable_reads: HashSet<OsString>,
    serializable_read_rows: SerializableRowSets,
    serializable_reads_all: bool,
    serializable_write_tables: HashSet<OsString>,
    serializable_write_rows: SerializableRowSets,
    transaction_base_row_states: HashMap<OsString, TransactionRowSnapshot>,
    transaction_row_ids: HashMap<OsString, Vec<u64>>,
    row_write_locks: HashSet<RowWriteLockKey>,
    transaction_timestamp_micros: Option<i64>,
    lock_timeout: Duration,
    lock_timeout_local: Option<Duration>,
    transaction_lock_timeout_base: Option<Duration>,
    default_transaction: TransactionDefaults,
    pending_default_transaction: Option<TransactionDefaults>,
    local_default_transaction: Option<TransactionDefaults>,
    transaction_started: bool,
    dirty: bool,
    failed: bool,
}

struct Savepoint {
    name: String,
    snapshot: PathBuf,
    dirty: bool,
    base_entries: HashMap<OsString, u64>,
    pending_default_transaction: Option<TransactionDefaults>,
    local_default_transaction: Option<TransactionDefaults>,
    serializable_reads: HashSet<OsString>,
    serializable_read_rows: SerializableRowSets,
    serializable_reads_all: bool,
    serializable_write_tables: HashSet<OsString>,
    serializable_write_rows: SerializableRowSets,
    transaction_base_row_states: HashMap<OsString, TransactionRowSnapshot>,
    transaction_row_ids: HashMap<OsString, Vec<u64>>,
    row_write_locks: HashSet<RowWriteLockKey>,
    lock_timeout: Duration,
    lock_timeout_local: Option<Duration>,
}

impl Session {
    fn effective_lock_timeout(&self) -> Duration {
        self.lock_timeout_local.unwrap_or(self.lock_timeout)
    }

    fn current_setting_value(&self, setting: &str) -> Option<String> {
        let defaults = self.effective_default_transaction();
        let (isolation, read_only, deferrable) = if self.transaction_root.is_some() {
            (self.isolation, self.read_only, self.deferrable)
        } else {
            (defaults.isolation, defaults.read_only, defaults.deferrable)
        };
        match setting {
            "lock_timeout" => Some(format_lock_timeout(self.effective_lock_timeout())),
            "transaction_isolation" => Some(transaction_isolation_name(isolation).to_owned()),
            "transaction_read_only" => Some(if read_only { "on" } else { "off" }.to_owned()),
            "transaction_deferrable" => Some(if deferrable { "on" } else { "off" }.to_owned()),
            "default_transaction_isolation" => {
                Some(transaction_isolation_name(defaults.isolation).to_owned())
            }
            "default_transaction_read_only" => {
                Some(if defaults.read_only { "on" } else { "off" }.to_owned())
            }
            "default_transaction_deferrable" => {
                Some(if defaults.deferrable { "on" } else { "off" }.to_owned())
            }
            _ => None,
        }
    }

    fn current_setting_value_for_sql(&self, sql: &str) -> Option<String> {
        current_setting_projection(sql)
            .and_then(|projection| self.current_setting_value(&projection.setting))
    }

    fn effective_default_transaction(&self) -> TransactionDefaults {
        self.local_default_transaction
            .or(self.pending_default_transaction)
            .unwrap_or(self.default_transaction)
    }

    pub fn new() -> Self {
        Self {
            transaction_root: None,
            stage_lock: None,
            savepoints: Vec::new(),
            base_entries: None,
            isolation: TransactionIsolation::ReadCommitted,
            read_only: false,
            deferrable: false,
            safe_snapshot_acquired: false,
            active_transaction_registered: false,
            active_transaction_database: None,
            serializable_transaction_id: None,
            serializable_reads: HashSet::new(),
            serializable_read_rows: HashMap::new(),
            serializable_reads_all: false,
            serializable_write_tables: HashSet::new(),
            serializable_write_rows: HashMap::new(),
            transaction_base_row_states: HashMap::new(),
            transaction_row_ids: HashMap::new(),
            row_write_locks: HashSet::new(),
            transaction_timestamp_micros: None,
            lock_timeout: Duration::ZERO,
            lock_timeout_local: None,
            transaction_lock_timeout_base: None,
            default_transaction: TransactionDefaults {
                isolation: TransactionIsolation::ReadCommitted,
                read_only: false,
                deferrable: false,
            },
            pending_default_transaction: None,
            local_default_transaction: None,
            transaction_started: false,
            dirty: false,
            failed: false,
        }
    }

    pub fn status(&self) -> u8 {
        if self.transaction_root.is_some() {
            if self.failed {
                b'E'
            } else {
                b'T'
            }
        } else {
            b'I'
        }
    }

    pub fn fail_transaction(&mut self) {
        if self.transaction_root.is_some() {
            self.failed = true;
        }
    }

    /// Executes one PostgreSQL simple-query message, whose statements share
    /// implicit transaction blocks until an explicit boundary is reached.
    pub fn execute_simple_query_message(
        &mut self,
        data_dir: &Path,
        sql: &str,
    ) -> Result<SimpleQueryMessageResult, Error> {
        let statements = split_statements(sql)?;
        if statements.is_empty() {
            return Ok(SimpleQueryMessageResult {
                completed: Vec::new(),
                error: None,
            });
        }
        if statements.len() == 1 {
            let aborted_commit = is_transaction_commit(statements[0]) && self.failed;
            return match self.execute(data_dir, sql) {
                Ok(result) => Ok(SimpleQueryMessageResult {
                    completed: vec![(
                        if aborted_commit {
                            "ROLLBACK".to_owned()
                        } else {
                            statements[0].to_owned()
                        },
                        result,
                    )],
                    error: None,
                }),
                Err(error) => Ok(SimpleQueryMessageResult {
                    completed: Vec::new(),
                    error: Some(error),
                }),
            };
        }

        let mut implicit_block = false;
        let mut completed = Vec::new();
        for statement in statements {
            if is_transaction_begin(statement) {
                if implicit_block {
                    // PostgreSQL treats a BEGIN in the message as making the
                    // already-open implicit block explicit retroactively.
                    implicit_block = false;
                    if let Some(options) = parse_transaction_begin(statement) {
                        if !self.transaction_started {
                            if let Some(isolation) = options.isolation {
                                self.isolation = isolation;
                            }
                            if let Some(read_only) = options.read_only {
                                self.read_only = read_only;
                            }
                            if let Some(deferrable) = options.deferrable {
                                self.deferrable = deferrable;
                            }
                        }
                    }
                    completed.push((statement.to_owned(), empty_result()));
                    continue;
                }
                let result = if self.transaction_root.is_none() {
                    match self.execute(data_dir, statement) {
                        Ok(result) => result,
                        Err(error) => {
                            return Ok(SimpleQueryMessageResult {
                                completed,
                                error: Some(error),
                            })
                        }
                    }
                } else {
                    empty_result()
                };
                // BEGIN in an already explicit transaction is a no-op.
                completed.push((statement.to_owned(), result));
                continue;
            }

            if is_transaction_commit(statement) || is_transaction_rollback(statement) {
                let aborted_commit = is_transaction_commit(statement) && self.failed;
                let result = match self.execute(data_dir, statement) {
                    Ok(result) => result,
                    Err(error) => {
                        if implicit_block && self.transaction_root.is_some() {
                            let _ = self.execute(data_dir, "ROLLBACK");
                        }
                        return Ok(SimpleQueryMessageResult {
                            completed,
                            error: Some(error),
                        });
                    }
                };
                if implicit_block {
                    implicit_block = false;
                }
                completed.push((
                    if aborted_commit {
                        "ROLLBACK".to_owned()
                    } else {
                        statement.to_owned()
                    },
                    result,
                ));
                continue;
            }

            if self.transaction_root.is_none()
                && (!is_transaction_control(statement)
                    || is_set_session_characteristics(statement)
                    || is_set_transaction(statement)
                    || is_set_constraints(statement))
            {
                if let Err(error) = self.execute(data_dir, "BEGIN") {
                    return Ok(SimpleQueryMessageResult {
                        completed,
                        error: Some(error),
                    });
                }
                implicit_block = true;
            }

            match self.execute(data_dir, statement) {
                Ok(result) => completed.push((statement.to_owned(), result)),
                Err(error) => {
                    if implicit_block {
                        let _ = self.execute(data_dir, "ROLLBACK");
                    }
                    return Ok(SimpleQueryMessageResult {
                        completed,
                        error: Some(error),
                    });
                }
            }
        }

        if implicit_block {
            if let Err(error) = self.execute(data_dir, "COMMIT") {
                if self.transaction_root.is_some() {
                    let _ = self.execute(data_dir, "ROLLBACK");
                }
                return Ok(SimpleQueryMessageResult {
                    completed,
                    error: Some(error),
                });
            }
        }
        Ok(SimpleQueryMessageResult {
            completed,
            error: None,
        })
    }

    pub fn execute(&mut self, data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
        let statements = split_statements(sql)?;
        if statements.is_empty() {
            return Ok(empty_result());
        }
        if statements.len() == 1
            && parse_transaction_chain(statements[0]).is_some_and(|(_, chain)| chain)
        {
            if self.transaction_root.is_none() {
                return Err(Error::with_sqlstate(
                    "25P01",
                    "and-chain transaction boundary requires an active transaction",
                ));
            }
            let (rollback, _) = parse_transaction_chain(statements[0]).unwrap();
            let isolation = match self.isolation {
                TransactionIsolation::ReadCommitted => "READ COMMITTED",
                TransactionIsolation::RepeatableRead => "REPEATABLE READ",
                TransactionIsolation::Serializable => "SERIALIZABLE",
            };
            let access = if self.read_only {
                "READ ONLY"
            } else {
                "READ WRITE"
            };
            let deferrable = if self.deferrable {
                "DEFERRABLE"
            } else {
                "NOT DEFERRABLE"
            };
            self.execute(data_dir, if rollback { "ROLLBACK" } else { "COMMIT" })?;
            self.execute(
                data_dir,
                &format!("BEGIN ISOLATION LEVEL {isolation} {access} {deferrable}"),
            )?;
            return Ok(empty_result());
        }
        if self.transaction_root.is_none()
            && is_transaction_batch(&statements)
            && !parse_transaction_chain(statements[statements.len() - 1])
                .is_some_and(|(_, chain)| chain)
            && !statements
                .iter()
                .any(|statement| parse_lock_timeout_setting(statement).is_some())
        {
            return execute_transaction_batch(data_dir, &statements);
        }
        if self.transaction_root.is_none()
            && statements.len() > 1
            && !statements.iter().any(|statement| {
                is_transaction_control(statement) && !is_set_session_characteristics(statement)
            })
        {
            self.execute(data_dir, "BEGIN")?;
            let mut result = empty_result();
            for statement in statements {
                match self.execute(data_dir, statement) {
                    Ok(next) => result = next,
                    Err(error) => {
                        let _ = self.execute(data_dir, "ROLLBACK");
                        return Err(error);
                    }
                }
            }
            return match self.execute(data_dir, "COMMIT") {
                Ok(_) => Ok(result),
                Err(error) => {
                    if self.transaction_root.is_some() {
                        let _ = self.execute(data_dir, "ROLLBACK");
                    }
                    Err(error)
                }
            };
        }
        if self.transaction_root.is_none()
            && statements.len() > 1
            && statements
                .iter()
                .any(|statement| is_transaction_control(statement))
        {
            let mut result = empty_result();
            for statement in statements {
                result = self.execute(data_dir, statement)?;
            }
            return Ok(result);
        }
        if self.transaction_root.is_none() && is_transaction_begin(statements[0]) {
            let transaction_timestamp_micros = current_timestamp_micros()?;
            let options = parse_transaction_begin(statements[0]).unwrap();
            let isolation = options
                .isolation
                .unwrap_or(self.default_transaction.isolation);
            let read_only = options
                .read_only
                .unwrap_or(self.default_transaction.read_only);
            let deferrable = options
                .deferrable
                .unwrap_or(self.default_transaction.deferrable);
            let wait_for_safe_snapshot =
                deferrable && isolation == TransactionIsolation::Serializable && read_only;
            let database_key = transaction_database_key(data_dir);
            let serializable_id = (isolation == TransactionIsolation::Serializable
                && !wait_for_safe_snapshot)
                .then(|| serializable_begin(database_key.clone()));
            let mut active_transactions = ACTIVE_TRANSACTIONS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if wait_for_safe_snapshot {
                while active_transaction_count(&active_transactions, &database_key) != 0
                    || safe_snapshot_is_reserved(&active_transactions, &database_key)
                {
                    active_transactions = ACTIVE_TRANSACTIONS_CHANGED
                        .wait(active_transactions)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
                reserve_safe_snapshot(&mut active_transactions, database_key.clone());
                drop(active_transactions);
            } else {
                while safe_snapshot_is_reserved(&active_transactions, &database_key) {
                    active_transactions = ACTIVE_TRANSACTIONS_CHANGED
                        .wait(active_transactions)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
                register_active_transaction(&mut active_transactions, database_key.clone());
                self.active_transaction_registered = true;
                self.active_transaction_database = Some(database_key.clone());
                drop(active_transactions);
            }
            let staged = (|| {
                let _guard = TABLE_LOCK
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let _database_guard = qdb_storage::DatabaseLock::exclusive(data_dir)?;
                recover_server_state(data_dir)?;
                let fingerprints = native_database_fingerprints(data_dir)?;
                let root = create_staging_database(data_dir)?;
                let stage_lock = qdb_storage::DatabaseLock::exclusive(&root)?;
                Ok((root, stage_lock, fingerprints))
            })();
            let (root, stage_lock, base_entries) = match staged {
                Ok(staged) => staged,
                Err(error) => {
                    if self.active_transaction_registered {
                        self.release_active_transaction();
                    }
                    if let Some(id) = serializable_id {
                        serializable_abort(id);
                    }
                    if wait_for_safe_snapshot {
                        let mut active_transactions = ACTIVE_TRANSACTIONS
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        release_safe_snapshot(&mut active_transactions, &database_key);
                        ACTIVE_TRANSACTIONS_CHANGED.notify_all();
                    }
                    return Err(error);
                }
            };
            if wait_for_safe_snapshot {
                let mut active_transactions = ACTIVE_TRANSACTIONS
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                release_safe_snapshot(&mut active_transactions, &database_key);
                register_active_transaction(&mut active_transactions, database_key.clone());
                self.active_transaction_registered = true;
                self.active_transaction_database = Some(database_key.clone());
                ACTIVE_TRANSACTIONS_CHANGED.notify_all();
            }
            self.transaction_root = Some(root);
            self.transaction_lock_timeout_base = Some(self.lock_timeout);
            self.lock_timeout_local = None;
            self.stage_lock = Some(stage_lock);
            self.savepoints.clear();
            self.base_entries = Some(base_entries);
            self.isolation = isolation;
            self.read_only = read_only;
            self.deferrable = deferrable;
            self.safe_snapshot_acquired = wait_for_safe_snapshot;
            self.serializable_transaction_id = serializable_id;
            self.serializable_reads.clear();
            self.serializable_read_rows.clear();
            self.serializable_reads_all = false;
            self.serializable_write_tables.clear();
            self.serializable_write_rows.clear();
            self.transaction_base_row_states.clear();
            self.transaction_row_ids.clear();
            self.row_write_locks.clear();
            self.transaction_timestamp_micros = Some(transaction_timestamp_micros);
            self.pending_default_transaction = None;
            self.local_default_transaction = None;
            self.transaction_started = false;
            self.dirty = false;
            self.failed = false;
            if statements.len() == 1 {
                return Ok(empty_result());
            }
            let mut result = empty_result();
            for statement in &statements[1..] {
                if is_outer_transaction_boundary(statement) {
                    self.failed = true;
                    return Err(Error::new(
                        "transaction controls must be sent as separate commands",
                    ));
                }
                match self.execute(data_dir, statement) {
                    Ok(next) => result = next,
                    Err(error) => {
                        self.failed = true;
                        return Err(error);
                    }
                }
            }
            return Ok(result);
        }
        if statements.len() == 1 {
            if let Some(parsed) = parse_lock_timeout_setting(statements[0]) {
                if self.failed {
                    return Err(Error::with_sqlstate(
                        "25P02",
                        "current transaction is aborted; issue ROLLBACK",
                    ));
                }
                match parsed {
                    Ok((timeout, local)) => {
                        if local {
                            if self.transaction_root.is_some() {
                                self.lock_timeout_local = Some(timeout);
                            }
                        } else {
                            self.lock_timeout = timeout;
                            self.lock_timeout_local = None;
                        }
                        return Ok(empty_result());
                    }
                    Err(error) => {
                        if self.transaction_root.is_some() {
                            self.failed = true;
                        }
                        return Err(error);
                    }
                }
            }
            if let Some(parsed) = parse_default_transaction_setting(statements[0]) {
                if self.failed {
                    return Err(Error::with_sqlstate(
                        "25P02",
                        "current transaction is aborted; issue ROLLBACK",
                    ));
                }
                let parsed = match parsed {
                    Ok(parsed) => parsed,
                    Err(error) => {
                        if self.transaction_root.is_some() {
                            self.failed = true;
                        }
                        return Err(error);
                    }
                };
                if self.transaction_root.is_none() && parsed.local {
                    return Ok(empty_result());
                }
                let session_defaults = self
                    .pending_default_transaction
                    .unwrap_or(self.default_transaction);
                if parsed.local {
                    let current = self.local_default_transaction.unwrap_or(session_defaults);
                    self.local_default_transaction = Some(apply_default_transaction_value(
                        current,
                        parsed.parameter,
                        parsed.value,
                        session_defaults,
                    ));
                } else {
                    let reset_defaults = TransactionDefaults {
                        isolation: TransactionIsolation::ReadCommitted,
                        read_only: false,
                        deferrable: false,
                    };
                    let updated = apply_default_transaction_value(
                        session_defaults,
                        parsed.parameter,
                        parsed.value,
                        reset_defaults,
                    );
                    if self.transaction_root.is_some() {
                        self.pending_default_transaction = Some(updated);
                    } else {
                        self.default_transaction = updated;
                    }
                }
                return Ok(empty_result());
            }
            if is_show_lock_timeout(statements[0]) {
                if self.failed {
                    return Err(Error::with_sqlstate(
                        "25P02",
                        "current transaction is aborted; issue ROLLBACK",
                    ));
                }
                let value = format_lock_timeout(self.effective_lock_timeout());
                if self.transaction_root.is_some() {
                    self.transaction_started = true;
                }
                return Ok(QueryResult {
                    columns: vec!["lock_timeout".to_owned()],
                    column_types: vec![qdb_types::TAG_STRING],
                    timestamp_index: -1,
                    rows: vec![vec![Scalar::Text(value)]],
                });
            }
            if let Some(setting) = show_transaction_setting(statements[0]) {
                if self.failed {
                    return Err(Error::with_sqlstate(
                        "25P02",
                        "current transaction is aborted; issue ROLLBACK",
                    ));
                }
                let defaults = self.effective_default_transaction();
                let (isolation, read_only, deferrable) = if self.transaction_root.is_some() {
                    (self.isolation, self.read_only, self.deferrable)
                } else {
                    (defaults.isolation, defaults.read_only, defaults.deferrable)
                };
                let value = match setting {
                    "transaction_isolation" => transaction_isolation_name(isolation).to_owned(),
                    "transaction_read_only" => if read_only { "on" } else { "off" }.to_owned(),
                    "transaction_deferrable" => if deferrable { "on" } else { "off" }.to_owned(),
                    "default_transaction_isolation" => {
                        transaction_isolation_name(defaults.isolation).to_owned()
                    }
                    "default_transaction_read_only" => {
                        if defaults.read_only { "on" } else { "off" }.to_owned()
                    }
                    "default_transaction_deferrable" => {
                        if defaults.deferrable { "on" } else { "off" }.to_owned()
                    }
                    _ => unreachable!(),
                };
                return Ok(QueryResult {
                    columns: vec![setting.to_owned()],
                    column_types: vec![qdb_types::TAG_STRING],
                    timestamp_index: -1,
                    rows: vec![vec![Scalar::Text(value)]],
                });
            }
            if let Some(projection) =
                current_setting_projection(statements[0]).filter(|projection| !projection.has_from)
            {
                if self.failed {
                    return Err(Error::with_sqlstate(
                        "25P02",
                        "current transaction is aborted; issue ROLLBACK",
                    ));
                }
                if self.transaction_root.is_some() {
                    self.transaction_started = true;
                }
                return execute_session_query(
                    data_dir,
                    statements[0],
                    self.effective_lock_timeout(),
                    self.current_setting_value(&projection.setting),
                );
            }
        }
        if self.transaction_root.is_none() {
            if parse_savepoint_command(statements[0])?.is_some() {
                return Err(Error::with_sqlstate(
                    "25P01",
                    "SAVEPOINT requires an active transaction",
                ));
            }
            if is_set_transaction(statements[0]) {
                return Err(Error::with_sqlstate(
                    "25P01",
                    "SET TRANSACTION requires an active transaction",
                ));
            }
            if is_set_constraints(statements[0]) {
                parse_set_constraints(statements[0])?;
                return Ok(empty_result());
            }
            if is_set_session_characteristics(statements[0]) {
                let Some(options) = parse_set_session_characteristics(statements[0]) else {
                    return Err(Error::new(
                        "invalid SET SESSION CHARACTERISTICS characteristics",
                    ));
                };
                if let Some(isolation) = options.isolation {
                    self.default_transaction.isolation = isolation;
                }
                if let Some(read_only) = options.read_only {
                    self.default_transaction.read_only = read_only;
                }
                if let Some(deferrable) = options.deferrable {
                    self.default_transaction.deferrable = deferrable;
                }
                return Ok(empty_result());
            }
            if is_transaction_control(statements[0]) {
                return execute_session_query(data_dir, sql, self.effective_lock_timeout(), None);
            }
            if !is_transactional_write(statements[0]) {
                if self.default_transaction.isolation == TransactionIsolation::Serializable
                    && self.default_transaction.read_only
                    && self.default_transaction.deferrable
                {
                    let database_key = transaction_database_key(data_dir);
                    let mut active_transactions = ACTIVE_TRANSACTIONS
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    while active_transaction_count(&active_transactions, &database_key) != 0
                        || safe_snapshot_is_reserved(&active_transactions, &database_key)
                    {
                        active_transactions = ACTIVE_TRANSACTIONS_CHANGED
                            .wait(active_transactions)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                    }
                    reserve_safe_snapshot(&mut active_transactions, database_key.clone());
                    register_active_transaction(&mut active_transactions, database_key.clone());
                    self.active_transaction_registered = true;
                    self.active_transaction_database = Some(database_key.clone());
                    drop(active_transactions);
                    let result = execute_session_query(
                        data_dir,
                        sql,
                        self.effective_lock_timeout(),
                        self.current_setting_value_for_sql(sql),
                    );
                    let mut active_transactions = ACTIVE_TRANSACTIONS
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    unregister_active_transaction(&mut active_transactions, &database_key);
                    release_safe_snapshot(&mut active_transactions, &database_key);
                    self.active_transaction_registered = false;
                    self.active_transaction_database = None;
                    ACTIVE_TRANSACTIONS_CHANGED.notify_all();
                    return result;
                }
                return execute_session_query(
                    data_dir,
                    sql,
                    self.effective_lock_timeout(),
                    self.current_setting_value_for_sql(sql),
                );
            }
            if self.default_transaction.read_only {
                return Err(Error::with_sqlstate(
                    "25006",
                    "cannot execute write in a read-only transaction",
                ));
            }
            self.execute(data_dir, "BEGIN")?;
            return match self.execute(data_dir, sql) {
                Ok(result) => match self.execute(data_dir, "COMMIT") {
                    Ok(_) => Ok(result),
                    Err(error) => {
                        if self.transaction_root.is_some() {
                            let _ = self.execute(data_dir, "ROLLBACK");
                        }
                        Err(error)
                    }
                },
                Err(error) => {
                    let _ = self.execute(data_dir, "ROLLBACK");
                    Err(error)
                }
            };
        }
        if statements.len() == 1 && is_transaction_rollback(statements[0]) {
            self.discard_transaction()?;
            return Ok(empty_result());
        }
        if statements.len() == 1 && is_transaction_commit(statements[0]) {
            if self.failed {
                self.discard_transaction()?;
                return Ok(empty_result());
            }
            if !self.dirty {
                if let Some(id) = self.serializable_transaction_id {
                    let no_writes = HashSet::new();
                    if serializable_would_cycle(id, &no_writes, &SerializableRowSets::new()) {
                        self.discard_transaction()?;
                        return Err(Error::with_sqlstate(
                            "40001",
                            "could not serialize access due to read/write dependencies among transactions",
                        ));
                    }
                    serializable_finish_commit(id, no_writes, SerializableRowSets::new());
                    self.serializable_transaction_id = None;
                }
                if let Some(defaults) = self.pending_default_transaction.take() {
                    self.default_transaction = defaults;
                }
                self.local_default_transaction = None;
                self.transaction_lock_timeout_base = Some(self.lock_timeout);
                self.lock_timeout_local = None;
                self.discard_transaction()?;
                return Ok(empty_result());
            }
            let guard = TABLE_LOCK
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let database_guard = match qdb_storage::DatabaseLock::exclusive(data_dir) {
                Ok(lock) => lock,
                Err(error) => {
                    self.failed = true;
                    return Err(error);
                }
            };
            if let Err(error) = recover_server_state(data_dir) {
                self.failed = true;
                return Err(error);
            }
            let root = self.transaction_root.as_ref().unwrap();
            if let Err(error) = merge_read_committed_snapshot(
                root,
                data_dir,
                self.base_entries.as_mut().unwrap(),
                &mut self.transaction_base_row_states,
                &mut self.transaction_row_ids,
            ) {
                self.failed = true;
                return Err(error);
            }
            if let Err(error) = reset_constraint_modes(self.transaction_root.as_ref().unwrap()) {
                self.failed = true;
                return Err(error);
            }
            if self.serializable_transaction_id.is_none() {
                if let Err(error) =
                    validate_database_constraints(self.transaction_root.as_ref().unwrap(), None)
                {
                    self.discard_transaction()?;
                    drop(database_guard);
                    drop(guard);
                    return Err(error);
                }
            }
            let current_entries = match native_database_fingerprints(data_dir) {
                Ok(entries) => entries,
                Err(error) => {
                    self.failed = true;
                    return Err(error);
                }
            };
            let staged_entries =
                match native_database_fingerprints(self.transaction_root.as_ref().unwrap()) {
                    Ok(entries) => entries,
                    Err(error) => {
                        self.failed = true;
                        return Err(error);
                    }
                };
            let base_entries = self.base_entries.as_ref().unwrap();
            let local_changes = changed_database_entries(&staged_entries, base_entries);
            let concurrent_local_changes = local_changes
                .iter()
                .filter(|name| current_entries.get(*name) != base_entries.get(*name))
                .cloned()
                .collect::<Vec<_>>();
            let mut merge_conflict = false;
            for name in &concurrent_local_changes {
                let Some(base_rows) = self.transaction_base_row_states.get(name) else {
                    merge_conflict = true;
                    break;
                };
                let table_name = name.to_string_lossy();
                let staged_ids = self.transaction_row_ids.get_mut(name);
                match merge_concurrent_rows(
                    self.transaction_root.as_ref().unwrap(),
                    data_dir,
                    &table_name,
                    base_rows,
                    staged_ids,
                ) {
                    Ok(ConcurrentRowMerge::Merged) => {}
                    Ok(ConcurrentRowMerge::UniqueConflict(_))
                    | Ok(ConcurrentRowMerge::Conflict) => {
                        merge_conflict = true;
                        break;
                    }
                    Err(error) => {
                        self.failed = true;
                        return Err(error);
                    }
                }
            }
            if merge_conflict {
                self.discard_transaction()?;
                drop(database_guard);
                drop(guard);
                return Err(Error::with_sqlstate(
                    "40001",
                    "could not serialize transaction because the database changed concurrently",
                ));
            }
            if !concurrent_local_changes.is_empty() {
                if let Err(error) =
                    validate_database_constraints(self.transaction_root.as_ref().unwrap(), None)
                {
                    self.discard_transaction()?;
                    drop(database_guard);
                    drop(guard);
                    return Err(error);
                }
            }
            let serializable_writes = serializable_broad_writes(
                &local_changes,
                &self.serializable_write_rows,
                self.serializable_write_tables
                    .contains(&OsString::from("*")),
            );
            if local_changes.is_empty() {
                if let Some(id) = self.serializable_transaction_id {
                    if serializable_would_cycle(
                        id,
                        &serializable_writes,
                        &self.serializable_write_rows,
                    ) {
                        self.discard_transaction()?;
                        drop(database_guard);
                        drop(guard);
                        return Err(Error::with_sqlstate(
                            "40001",
                            "could not serialize access due to read/write dependencies among transactions",
                        ));
                    }
                    if let Err(error) =
                        validate_database_constraints(self.transaction_root.as_ref().unwrap(), None)
                    {
                        self.discard_transaction()?;
                        drop(database_guard);
                        drop(guard);
                        return Err(error);
                    }
                    serializable_finish_commit(
                        id,
                        serializable_writes.clone(),
                        self.serializable_write_rows.clone(),
                    );
                    self.serializable_transaction_id = None;
                }
                self.discard_transaction()?;
                drop(database_guard);
                drop(guard);
                return Ok(empty_result());
            }
            if let Some(id) = self.serializable_transaction_id {
                if serializable_would_cycle(id, &serializable_writes, &self.serializable_write_rows)
                {
                    self.discard_transaction()?;
                    drop(database_guard);
                    drop(guard);
                    return Err(Error::with_sqlstate(
                        "40001",
                        "could not serialize access due to read/write dependencies among transactions",
                    ));
                }
            }
            if self.serializable_transaction_id.is_some() {
                if let Err(error) =
                    validate_database_constraints(self.transaction_root.as_ref().unwrap(), None)
                {
                    self.discard_transaction()?;
                    drop(database_guard);
                    drop(guard);
                    return Err(error);
                }
            }
            let root = self.transaction_root.take().unwrap();
            self.release_active_transaction();
            self.stage_lock.take();
            let result = publish_staged_database(data_dir, &root);
            if result.is_ok() {
                for (table_name, ids) in &self.transaction_row_ids {
                    publish_transaction_row_identity_ids(
                        data_dir,
                        &table_name.to_string_lossy(),
                        ids,
                    );
                }
            }
            release_row_write_locks(&root);
            self.row_write_locks.clear();
            if let Some(id) = self.serializable_transaction_id.take() {
                if result.is_ok() {
                    serializable_finish_commit(
                        id,
                        serializable_writes.clone(),
                        self.serializable_write_rows.clone(),
                    );
                } else {
                    serializable_abort(id);
                }
            }
            self.serializable_reads.clear();
            self.serializable_reads_all = false;
            drop(database_guard);
            drop(guard);
            self.base_entries = None;
            self.transaction_base_row_states.clear();
            self.transaction_row_ids.clear();
            self.failed = false;
            self.savepoints.clear();
            if result.is_ok() {
                self.transaction_lock_timeout_base = None;
                self.lock_timeout_local = None;
                if let Some(defaults) = self.pending_default_transaction.take() {
                    self.default_transaction = defaults;
                }
                self.local_default_transaction = None;
            } else {
                if let Some(timeout) = self.transaction_lock_timeout_base.take() {
                    self.lock_timeout = timeout;
                }
                self.lock_timeout_local = None;
                self.pending_default_transaction = None;
                self.local_default_transaction = None;
            }
            return result.map(|()| empty_result());
        }
        if statements.len() == 1 && is_set_session_characteristics(statements[0]) {
            if self.failed {
                return Err(Error::with_sqlstate(
                    "25P02",
                    "current transaction is aborted; issue ROLLBACK",
                ));
            }
            let Some(options) = parse_set_session_characteristics(statements[0]) else {
                self.failed = true;
                return Err(Error::new(
                    "invalid SET SESSION CHARACTERISTICS characteristics",
                ));
            };
            let mut defaults = self
                .pending_default_transaction
                .unwrap_or(self.default_transaction);
            if let Some(isolation) = options.isolation {
                defaults.isolation = isolation;
            }
            if let Some(read_only) = options.read_only {
                defaults.read_only = read_only;
            }
            if let Some(deferrable) = options.deferrable {
                defaults.deferrable = deferrable;
            }
            self.pending_default_transaction = Some(defaults);
            return Ok(empty_result());
        }
        if statements.len() == 1 && is_set_constraints(statements[0]) {
            if self.failed {
                return Err(Error::with_sqlstate(
                    "25P02",
                    "current transaction is aborted; issue ROLLBACK",
                ));
            }
            let constraints = match parse_set_constraints(statements[0]) {
                Ok(Some(constraints)) => constraints,
                Ok(None) => {
                    self.failed = true;
                    return Err(Error::new("invalid SET CONSTRAINTS command"));
                }
                Err(error) => {
                    self.failed = true;
                    return Err(error);
                }
            };
            let transaction_data_dir = self.transaction_root.as_deref().unwrap();
            if let Err(error) = set_constraint_timing(
                transaction_data_dir,
                constraints.targets.as_deref(),
                constraints.timing,
            ) {
                self.failed = true;
                return Err(error);
            }
            return Ok(empty_result());
        }
        if statements.len() == 1 && is_set_transaction(statements[0]) {
            if self.failed {
                return Err(Error::with_sqlstate(
                    "25P02",
                    "current transaction is aborted; issue ROLLBACK",
                ));
            }
            if self.transaction_started {
                self.failed = true;
                return Err(Error::with_sqlstate(
                    "25001",
                    "SET TRANSACTION must be called before the first query or data modification",
                ));
            }
            let Some(options) = parse_set_transaction(statements[0]) else {
                self.failed = true;
                return Err(Error::new("invalid SET TRANSACTION characteristics"));
            };
            let next_isolation = options.isolation.unwrap_or(self.isolation);
            let next_read_only = options.read_only.unwrap_or(self.read_only);
            let next_deferrable = options.deferrable.unwrap_or(self.deferrable);
            if next_isolation == TransactionIsolation::Serializable
                && next_read_only
                && next_deferrable
                && !self.safe_snapshot_acquired
            {
                if let Err(error) = self.establish_safe_snapshot(data_dir) {
                    self.failed = true;
                    return Err(error);
                }
            }
            let track_serializable = next_isolation == TransactionIsolation::Serializable
                && !(next_read_only && next_deferrable);
            if track_serializable && self.serializable_transaction_id.is_none() {
                self.serializable_transaction_id =
                    Some(serializable_begin(transaction_database_key(data_dir)));
            } else if !track_serializable {
                if let Some(id) = self.serializable_transaction_id.take() {
                    serializable_abort(id);
                }
                self.serializable_reads.clear();
                self.serializable_read_rows.clear();
                self.serializable_reads_all = false;
                self.serializable_write_tables.clear();
                self.serializable_write_rows.clear();
            }
            if let Some(isolation) = options.isolation {
                self.isolation = isolation;
            }
            if let Some(read_only) = options.read_only {
                self.read_only = read_only;
            }
            if let Some(deferrable) = options.deferrable {
                self.deferrable = deferrable;
            }
            return Ok(empty_result());
        }
        if statements.len() == 1 {
            match parse_savepoint_command(statements[0]) {
                Ok(Some(SavepointCommand::RollbackTo(name))) => {
                    let index = self
                        .savepoints
                        .iter()
                        .rposition(|savepoint| savepoint.name == name)
                        .ok_or_else(|| Error::new(format!("savepoint `{name}` does not exist")));
                    let index = match index {
                        Ok(index) => index,
                        Err(error) => {
                            self.failed = true;
                            return Err(error);
                        }
                    };
                    let root = self.transaction_root.as_ref().unwrap().clone();
                    let saved_dirty = self.savepoints[index].dirty;
                    let saved_base = self.savepoints[index].base_entries.clone();
                    let saved_reads = self.savepoints[index].serializable_reads.clone();
                    let saved_read_rows = self.savepoints[index].serializable_read_rows.clone();
                    let saved_reads_all = self.savepoints[index].serializable_reads_all;
                    let saved_write_tables =
                        self.savepoints[index].serializable_write_tables.clone();
                    let saved_write_rows = self.savepoints[index].serializable_write_rows.clone();
                    let saved_base_row_states =
                        self.savepoints[index].transaction_base_row_states.clone();
                    let saved_row_ids = self.savepoints[index].transaction_row_ids.clone();
                    let saved_row_write_locks = self.savepoints[index].row_write_locks.clone();
                    if let Err(error) =
                        restore_savepoint_snapshot(&root, &self.savepoints[index].snapshot)
                    {
                        self.failed = true;
                        return Err(error);
                    }
                    self.base_entries = Some(saved_base);
                    self.serializable_reads = saved_reads;
                    self.serializable_read_rows = saved_read_rows;
                    self.serializable_reads_all = saved_reads_all;
                    self.serializable_write_tables = saved_write_tables;
                    self.serializable_write_rows = saved_write_rows;
                    self.transaction_base_row_states = saved_base_row_states;
                    self.transaction_row_ids = saved_row_ids;
                    restore_row_write_locks(&root, &saved_row_write_locks);
                    self.row_write_locks = saved_row_write_locks;
                    if let Some(id) = self.serializable_transaction_id {
                        serializable_set_reads(
                            id,
                            &self.serializable_reads,
                            &self.serializable_read_rows,
                            self.serializable_reads_all,
                        );
                    }
                    self.pending_default_transaction =
                        self.savepoints[index].pending_default_transaction;
                    self.local_default_transaction =
                        self.savepoints[index].local_default_transaction;
                    self.lock_timeout = self.savepoints[index].lock_timeout;
                    self.lock_timeout_local = self.savepoints[index].lock_timeout_local;
                    let refresh = if !saved_dirty
                        && self.isolation == TransactionIsolation::ReadCommitted
                    {
                        let _guard = TABLE_LOCK
                            .read()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        let _database_guard = match qdb_storage::DatabaseLock::shared(data_dir) {
                            Ok(lock) => lock,
                            Err(error) => {
                                self.failed = true;
                                return Err(error);
                            }
                        };
                        merge_read_committed_snapshot(
                            &root,
                            data_dir,
                            self.base_entries.as_mut().unwrap(),
                            &mut self.transaction_base_row_states,
                            &mut self.transaction_row_ids,
                        )
                    } else {
                        Ok(())
                    };
                    if let Err(error) = refresh {
                        self.failed = true;
                        return Err(error);
                    }
                    for savepoint in self.savepoints.drain(index + 1..) {
                        if let Err(error) = fs::remove_dir_all(savepoint.snapshot) {
                            self.failed = true;
                            return Err(Error::new(format!(
                                "cannot discard later SAVEPOINT snapshot: {error}"
                            )));
                        }
                    }
                    self.dirty = saved_dirty;
                    self.failed = false;
                    return Ok(empty_result());
                }
                Ok(Some(SavepointCommand::Create(name))) => {
                    if self.failed {
                        return Err(Error::with_sqlstate(
                            "25P02",
                            "current transaction is aborted; issue ROLLBACK",
                        ));
                    }
                    let snapshot =
                        match create_savepoint_snapshot(self.transaction_root.as_ref().unwrap()) {
                            Ok(snapshot) => snapshot,
                            Err(error) => {
                                self.failed = true;
                                return Err(error);
                            }
                        };
                    self.savepoints.push(Savepoint {
                        name,
                        snapshot,
                        dirty: self.dirty,
                        base_entries: self.base_entries.as_ref().unwrap().clone(),
                        pending_default_transaction: self.pending_default_transaction,
                        local_default_transaction: self.local_default_transaction,
                        serializable_reads: self.serializable_reads.clone(),
                        serializable_read_rows: self.serializable_read_rows.clone(),
                        serializable_reads_all: self.serializable_reads_all,
                        serializable_write_tables: self.serializable_write_tables.clone(),
                        serializable_write_rows: self.serializable_write_rows.clone(),
                        transaction_base_row_states: self.transaction_base_row_states.clone(),
                        transaction_row_ids: self.transaction_row_ids.clone(),
                        row_write_locks: self.row_write_locks.clone(),
                        lock_timeout: self.lock_timeout,
                        lock_timeout_local: self.lock_timeout_local,
                    });
                    return Ok(empty_result());
                }
                Ok(Some(SavepointCommand::Release(name))) => {
                    if self.failed {
                        return Err(Error::with_sqlstate(
                            "25P02",
                            "current transaction is aborted; issue ROLLBACK",
                        ));
                    }
                    let Some(index) = self
                        .savepoints
                        .iter()
                        .rposition(|savepoint| savepoint.name == name)
                    else {
                        self.failed = true;
                        return Err(Error::new(format!("savepoint `{name}` does not exist")));
                    };
                    for savepoint in self.savepoints.drain(index..) {
                        if let Err(error) = fs::remove_dir_all(savepoint.snapshot) {
                            self.failed = true;
                            return Err(Error::new(format!(
                                "cannot release SAVEPOINT snapshot: {error}"
                            )));
                        }
                    }
                    return Ok(empty_result());
                }
                Ok(None) => {}
                Err(error) => {
                    self.failed = true;
                    return Err(error);
                }
            }
        }
        if statements.len() > 1
            && statements
                .iter()
                .any(|statement| is_transaction_control(statement))
        {
            let mut result = empty_result();
            for statement in statements {
                result = self.execute(data_dir, statement)?;
            }
            return Ok(result);
        }
        if self.failed {
            return Err(Error::with_sqlstate(
                "25P02",
                "current transaction is aborted; issue ROLLBACK",
            ));
        }
        if statements
            .iter()
            .any(|statement| is_transaction_control(statement))
        {
            self.failed = true;
            return Err(Error::new(
                "transaction controls must be sent as separate commands",
            ));
        }
        let root = self.transaction_root.as_ref().unwrap().clone();
        if self.isolation == TransactionIsolation::ReadCommitted
            || (!self.transaction_started && !self.safe_snapshot_acquired)
        {
            let _guard = TABLE_LOCK
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let _database_guard = match qdb_storage::DatabaseLock::shared(data_dir) {
                Ok(lock) => lock,
                Err(error) => {
                    self.failed = true;
                    return Err(error);
                }
            };
            let refresh = merge_read_committed_snapshot(
                &root,
                data_dir,
                self.base_entries.as_mut().unwrap(),
                &mut self.transaction_base_row_states,
                &mut self.transaction_row_ids,
            );
            if let Err(error) = refresh {
                self.failed = true;
                return Err(error);
            }
        }
        if self.read_only && is_transactional_write(sql) {
            self.failed = true;
            return Err(Error::with_sqlstate(
                "25006",
                "cannot execute write in a read-only transaction",
            ));
        }
        if is_transactional_write(sql) {
            for table in serializable_write_candidates(sql) {
                let name = table.to_string_lossy().into_owned();
                if !self.transaction_row_ids.contains_key(&table) {
                    if let Ok(native_table) = open_table(&root, &name) {
                        let rows = table_rows(&native_table);
                        if let Some(ids) =
                            transaction_row_identity_ids(&root, data_dir, &name, &rows)
                        {
                            self.transaction_row_ids.insert(table.clone(), ids);
                        }
                    }
                }
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    self.transaction_base_row_states.entry(table)
                {
                    if let Some(snapshot) = transaction_row_snapshot(&root, data_dir, &name) {
                        entry.insert(snapshot);
                    }
                }
            }
        }
        let mut execution_sql = None;
        if self.isolation == TransactionIsolation::ReadCommitted && is_transactional_write(sql) {
            let mut targets = row_write_lock_targets_at_with_ids(
                &root,
                data_dir,
                sql,
                self.transaction_timestamp_micros,
                Some(&self.transaction_row_ids),
            );
            let mut lock_keys = targets.locks.clone();
            lock_keys.extend(insert_row_write_lock_targets_at(
                &root,
                data_dir,
                sql,
                self.transaction_timestamp_micros,
            ));
            if let Err(error) =
                acquire_row_write_locks(&root, &lock_keys, self.effective_lock_timeout())
            {
                self.failed = true;
                if error.sqlstate.as_deref() == Some("40P01") {
                    release_row_write_locks(&root);
                    self.row_write_locks.clear();
                }
                return Err(error);
            }
            self.row_write_locks.extend(lock_keys.iter().cloned());
            if !lock_keys.is_empty() {
                loop {
                    {
                        let _guard = TABLE_LOCK
                            .read()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        let _database_guard = match qdb_storage::DatabaseLock::shared(data_dir) {
                            Ok(lock) => lock,
                            Err(error) => {
                                self.failed = true;
                                return Err(error);
                            }
                        };
                        if let Err(error) = merge_read_committed_snapshot(
                            &root,
                            data_dir,
                            self.base_entries.as_mut().unwrap(),
                            &mut self.transaction_base_row_states,
                            &mut self.transaction_row_ids,
                        ) {
                            self.failed = true;
                            return Err(error);
                        }
                    }
                    let refreshed_insert_locks = insert_row_write_lock_targets_at(
                        &root,
                        data_dir,
                        sql,
                        self.transaction_timestamp_micros,
                    );
                    let additional_locks = refreshed_insert_locks
                        .difference(&self.row_write_locks)
                        .cloned()
                        .collect::<HashSet<_>>();
                    if additional_locks.is_empty() {
                        break;
                    }
                    if let Err(error) = acquire_row_write_locks(
                        &root,
                        &additional_locks,
                        self.effective_lock_timeout(),
                    ) {
                        self.failed = true;
                        if error.sqlstate.as_deref() == Some("40P01") {
                            release_row_write_locks(&root);
                            self.row_write_locks.clear();
                        }
                        return Err(error);
                    }
                    self.row_write_locks
                        .extend(additional_locks.iter().cloned());
                    lock_keys.extend(additional_locks);
                }
                if !targets.locks.is_empty() {
                    if let Err(error) =
                        refresh_row_write_targets(&root, &mut targets, &self.transaction_row_ids)
                    {
                        self.failed = true;
                        return Err(error);
                    }
                    let restricted = restrict_mutation_to_row_targets(sql, &targets);
                    let Some(restricted) = restricted else {
                        self.failed = true;
                        return Err(Error::new(
                            "could not preserve READ COMMITTED row targets after waiting for a lock",
                        ));
                    };
                    execution_sql = Some(restricted);
                }
            }
        } else if is_transactional_write(sql) && parse_mutation(sql).is_ok() {
            let targets = row_write_lock_targets_at_with_ids(
                &root,
                data_dir,
                sql,
                self.transaction_timestamp_micros,
                Some(&self.transaction_row_ids),
            );
            if !targets.locks.is_empty() {
                let waited = match acquire_row_write_locks(
                    &root,
                    &targets.locks,
                    self.effective_lock_timeout(),
                ) {
                    Ok(waited) => waited,
                    Err(error) => {
                        self.failed = true;
                        if error.sqlstate.as_deref() == Some("40P01") {
                            release_row_write_locks(&root);
                            self.row_write_locks.clear();
                        }
                        return Err(error);
                    }
                };
                self.row_write_locks.extend(targets.locks.iter().cloned());
                if waited {
                    let _guard = TABLE_LOCK
                        .read()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let _database_guard = match qdb_storage::DatabaseLock::shared(data_dir) {
                        Ok(lock) => lock,
                        Err(error) => {
                            self.failed = true;
                            return Err(error);
                        }
                    };
                    match committed_row_target_changed(
                        &root,
                        data_dir,
                        &targets,
                        &self.transaction_row_ids,
                    ) {
                        Ok(true) => {
                            self.failed = true;
                            return Err(Error::with_sqlstate(
                                "40001",
                                "could not serialize access due to concurrent update",
                            ));
                        }
                        Ok(false) => {}
                        Err(error) => {
                            self.failed = true;
                            return Err(error);
                        }
                    }
                }
            }
        } else if is_transactional_write(sql) {
            let constraint_targets =
                insert_row_write_constraint_targets(&root, sql, self.transaction_timestamp_micros);
            let database = transaction_database_key(data_dir);
            let lock_keys = constraint_targets
                .iter()
                .map(|target| {
                    (
                        database.clone(),
                        target.table_name.clone(),
                        target.key.clone(),
                    )
                })
                .collect::<HashSet<_>>();
            if !lock_keys.is_empty() {
                let waited =
                    match acquire_row_write_locks(&root, &lock_keys, self.effective_lock_timeout())
                    {
                        Ok(waited) => waited,
                        Err(error) => {
                            self.failed = true;
                            if error.sqlstate.as_deref() == Some("40P01") {
                                release_row_write_locks(&root);
                                self.row_write_locks.clear();
                            }
                            return Err(error);
                        }
                    };
                self.row_write_locks.extend(lock_keys);
                if waited {
                    let _guard = TABLE_LOCK
                        .read()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let _database_guard = match qdb_storage::DatabaseLock::shared(data_dir) {
                        Ok(lock) => lock,
                        Err(error) => {
                            self.failed = true;
                            return Err(error);
                        }
                    };
                    match committed_insert_constraint_conflict(data_dir, &constraint_targets) {
                        Ok(Some(error)) => {
                            self.failed = true;
                            return Err(error);
                        }
                        Ok(None) => {}
                        Err(error) => {
                            self.failed = true;
                            return Err(error);
                        }
                    }
                }
            }
        }
        let serializable_before_rows = if is_transactional_write(sql) {
            let mut rows_by_table = HashMap::new();
            for table_name in serializable_write_candidates(sql) {
                let name = table_name.to_string_lossy().into_owned();
                if serializable_row_state(&root, &name).is_none()
                    && !self
                        .transaction_row_ids
                        .keys()
                        .any(|table| table.to_string_lossy() == name)
                {
                    if let Ok(table) = open_table(&root, &name) {
                        let rows = table_rows(&table);
                        if let Some(ids) =
                            transaction_row_identity_ids(&root, data_dir, &name, &rows)
                        {
                            self.transaction_row_ids.insert(OsString::from(&name), ids);
                        }
                    }
                }
                if let Some(rows) =
                    serializable_transaction_row_state(&root, &name, &self.transaction_row_ids)
                {
                    rows_by_table.insert(table_name, rows);
                }
            }
            rows_by_table
        } else {
            HashMap::new()
        };
        let row_identity_mutation = if is_transactional_write(sql) {
            prepare_transaction_row_identity_mutation(&root, sql, &self.transaction_row_ids)
        } else {
            None
        };
        let normalized_current_setting = normalize_current_setting(sql);
        let execution_sql = execution_sql
            .as_deref()
            .or(normalized_current_setting.as_deref())
            .unwrap_or(sql);
        match execute_unlocked_at(&root, execution_sql, self.transaction_timestamp_micros) {
            Ok(mut result) => {
                if let Some(mutation) = row_identity_mutation {
                    if let Err(error) = apply_transaction_row_identity_mutation(
                        &root,
                        mutation,
                        &mut self.transaction_row_ids,
                    ) {
                        self.failed = true;
                        return Err(error);
                    }
                }
                if is_transactional_write(sql) {
                    invalidate_unaligned_transaction_row_ids(&root, &mut self.transaction_row_ids);
                }
                if let Some(projection) = current_setting_projection(sql) {
                    if projection.has_from {
                        if let Some(value) = self.current_setting_value(&projection.setting) {
                            apply_current_setting_value(&mut result, &value);
                        }
                    }
                }
                self.transaction_started = true;
                self.dirty |= is_transactional_write(sql);
                if let Some(id) = self.serializable_transaction_id {
                    let (reads, read_rows, reads_all) = serializable_read_targets(&root, sql);
                    self.serializable_reads.extend(reads);
                    for (table, keys) in read_rows {
                        self.serializable_read_rows
                            .entry(table)
                            .or_default()
                            .extend(keys);
                    }
                    self.serializable_reads_all |= reads_all;
                    if is_transactional_write(sql) {
                        for (table, before) in &serializable_before_rows {
                            let name = table.to_string_lossy();
                            let after_state = serializable_transaction_row_state(
                                &root,
                                &name,
                                &self.transaction_row_ids,
                            );
                            if let Some(after) = after_state {
                                match serializable_changed_access_keys(&root, &name, before, &after)
                                {
                                    Some(changed) if !changed.is_empty() => {
                                        self.serializable_write_rows
                                            .entry(table.clone())
                                            .or_default()
                                            .extend(changed);
                                    }
                                    Some(_) => {}
                                    None => {
                                        self.serializable_write_tables.insert(OsString::from("*"));
                                    }
                                }
                            }
                        }
                        if serializable_has_untracked_write(sql) {
                            self.serializable_write_tables.insert(OsString::from("*"));
                        }
                        let dml_point_reads = serializable_dml_point_targets(&root, sql);
                        match serializable_constraint_read_targets(&root, sql) {
                            Ok((mut reads, reads_all)) => {
                                for (table, keys) in dml_point_reads {
                                    reads.remove(&table);
                                    self.serializable_read_rows
                                        .entry(table)
                                        .or_default()
                                        .extend(keys);
                                }
                                self.serializable_reads.extend(reads);
                                self.serializable_reads_all |= reads_all;
                            }
                            Err(_) => self.serializable_reads_all = true,
                        }
                    }
                    serializable_set_reads(
                        id,
                        &self.serializable_reads,
                        &self.serializable_read_rows,
                        self.serializable_reads_all,
                    );
                }
                Ok(result)
            }
            Err(error) => {
                self.failed = true;
                Err(error)
            }
        }
    }

    pub fn describe(&mut self, data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
        if self.failed {
            return Err(Error::with_sqlstate(
                "25P02",
                "current transaction is aborted; issue ROLLBACK",
            ));
        }
        if let Some(root) = self.transaction_root.clone() {
            if self.isolation == TransactionIsolation::ReadCommitted {
                let _guard = TABLE_LOCK
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let _database_guard = qdb_storage::DatabaseLock::shared(data_dir)?;
                if let Err(error) = merge_read_committed_snapshot(
                    &root,
                    data_dir,
                    self.base_entries.as_mut().unwrap(),
                    &mut self.transaction_base_row_states,
                    &mut self.transaction_row_ids,
                ) {
                    self.failed = true;
                    return Err(error);
                }
            }
            match describe_unlocked(&root, sql) {
                Ok(result) => {
                    self.transaction_started = true;
                    Ok(result)
                }
                Err(error) => {
                    self.failed = true;
                    Err(error)
                }
            }
        } else {
            describe(data_dir, sql)
        }
    }

    fn establish_safe_snapshot(&mut self, data_dir: &Path) -> Result<(), Error> {
        if self.transaction_started || self.dirty || !self.savepoints.is_empty() {
            return Err(Error::new(
                "DEFERRABLE must be selected before transaction statements",
            ));
        }
        self.release_active_transaction();
        let database_key = transaction_database_key(data_dir);
        let mut active_transactions = ACTIVE_TRANSACTIONS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while active_transaction_count(&active_transactions, &database_key) != 0
            || safe_snapshot_is_reserved(&active_transactions, &database_key)
        {
            active_transactions = ACTIVE_TRANSACTIONS_CHANGED
                .wait(active_transactions)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        reserve_safe_snapshot(&mut active_transactions, database_key.clone());
        drop(active_transactions);
        let staged = (|| {
            let _guard = TABLE_LOCK
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let _database_guard = qdb_storage::DatabaseLock::exclusive(data_dir)?;
            recover_server_state(data_dir)?;
            let fingerprints = native_database_fingerprints(data_dir)?;
            let root = create_staging_database(data_dir)?;
            let stage_lock = match qdb_storage::DatabaseLock::exclusive(&root) {
                Ok(lock) => lock,
                Err(error) => {
                    let _ = fs::remove_dir_all(root);
                    return Err(error);
                }
            };
            Ok((root, stage_lock, fingerprints))
        })();
        let (root, stage_lock, fingerprints) = match staged {
            Ok(staged) => staged,
            Err(error) => {
                let mut active_transactions = ACTIVE_TRANSACTIONS
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                release_safe_snapshot(&mut active_transactions, &database_key);
                register_active_transaction(&mut active_transactions, database_key.clone());
                self.active_transaction_registered = true;
                self.active_transaction_database = Some(database_key);
                ACTIVE_TRANSACTIONS_CHANGED.notify_all();
                return Err(error);
            }
        };
        self.stage_lock.take();
        if let Some(previous_root) = self.transaction_root.replace(root) {
            let _ = fs::remove_dir_all(previous_root);
        }
        self.stage_lock = Some(stage_lock);
        self.base_entries = Some(fingerprints);
        self.dirty = false;
        let mut active_transactions = ACTIVE_TRANSACTIONS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        release_safe_snapshot(&mut active_transactions, &database_key);
        register_active_transaction(&mut active_transactions, database_key.clone());
        self.active_transaction_registered = true;
        self.active_transaction_database = Some(database_key);
        ACTIVE_TRANSACTIONS_CHANGED.notify_all();
        drop(active_transactions);
        self.safe_snapshot_acquired = true;
        Ok(())
    }

    fn release_active_transaction(&mut self) {
        if !self.active_transaction_registered {
            return;
        }
        let mut active_transactions = ACTIVE_TRANSACTIONS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(database_key) = self.active_transaction_database.take() {
            unregister_active_transaction(&mut active_transactions, &database_key);
        }
        self.active_transaction_registered = false;
        ACTIVE_TRANSACTIONS_CHANGED.notify_all();
    }

    fn discard_transaction(&mut self) -> Result<(), Error> {
        if let Some(root) = self.transaction_root.as_deref() {
            release_row_write_locks(root);
        }
        self.row_write_locks.clear();
        self.transaction_timestamp_micros = None;
        if let Some(timeout) = self.transaction_lock_timeout_base.take() {
            self.lock_timeout = timeout;
        }
        self.lock_timeout_local = None;
        let cleanup = self
            .transaction_root
            .take()
            .map(fs::remove_dir_all)
            .transpose()
            .map_err(|error| Error::new(format!("cannot discard transaction snapshot: {error}")));
        self.release_active_transaction();
        if let Some(id) = self.serializable_transaction_id.take() {
            serializable_abort(id);
        }
        self.serializable_reads.clear();
        self.serializable_read_rows.clear();
        self.serializable_reads_all = false;
        self.serializable_write_tables.clear();
        self.serializable_write_rows.clear();
        self.transaction_base_row_states.clear();
        self.transaction_row_ids.clear();
        self.stage_lock.take();
        self.base_entries = None;
        self.dirty = false;
        self.isolation = TransactionIsolation::ReadCommitted;
        self.read_only = false;
        self.deferrable = false;
        self.safe_snapshot_acquired = false;
        self.transaction_started = false;
        self.pending_default_transaction = None;
        self.local_default_transaction = None;
        self.failed = false;
        self.savepoints.clear();
        cleanup.map(|_| ())
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(root) = self.transaction_root.take() {
            release_row_write_locks(&root);
            let _ = fs::remove_dir_all(root);
        }
        self.row_write_locks.clear();
        self.release_active_transaction();
        if let Some(id) = self.serializable_transaction_id.take() {
            serializable_abort(id);
        }
        self.stage_lock.take();
        self.base_entries = None;
        self.savepoints.clear();
    }
}

pub fn execute(data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
    let statements = split_statements(sql)?;
    if statements.is_empty() {
        return Ok(empty_result());
    }
    if is_transaction_batch(&statements) {
        return execute_transaction_batch(data_dir, &statements);
    }
    if statements
        .iter()
        .any(|statement| parse_savepoint_command(statement).ok().flatten().is_some())
    {
        return Err(Error::with_sqlstate(
            "25P01",
            "SAVEPOINT requires an active transaction",
        ));
    }
    {
        let _guard = TABLE_LOCK
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _database_guard = qdb_storage::DatabaseLock::exclusive(data_dir)?;
        recover_server_state(data_dir)?;
    }
    let mut result = empty_result();
    for statement in statements {
        let mutating = is_create(statement)
            || is_alter(statement)
            || is_insert(statement)
            || is_update(statement)
            || is_delete(statement)
            || is_drop(statement)
            || is_json_returning_wrapper(statement)
            || is_transaction_control(statement);
        let _write_guard = if mutating {
            Some(
                TABLE_LOCK
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            )
        } else {
            None
        };
        let _read_guard = if !mutating {
            Some(
                TABLE_LOCK
                    .read()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            )
        } else {
            None
        };
        let _database_guard = if mutating {
            Some(qdb_storage::DatabaseLock::exclusive(data_dir)?)
        } else {
            None
        };
        let _database_read_guard = if !mutating {
            Some(qdb_storage::DatabaseLock::shared(data_dir)?)
        } else {
            None
        };
        result = execute_one(data_dir, statement)?;
    }
    Ok(result)
}

pub fn describe(data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
    {
        let _guard = TABLE_LOCK
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _database_guard = qdb_storage::DatabaseLock::exclusive(data_dir)?;
        recover_server_state(data_dir)?;
    }
    let _guard = TABLE_LOCK
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _database_guard = qdb_storage::DatabaseLock::shared(data_dir)?;
    describe_unlocked(data_dir, sql)
}

fn describe_unlocked(data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
    if is_schema_columns_query(sql) {
        let mut result = schema_columns(data_dir, sql)?;
        result.rows.clear();
        return Ok(result);
    }
    if is_json_returning_wrapper(sql) || is_json_select_wrapper(sql) {
        return Ok(QueryResult {
            columns: vec![if is_json_pluck_wrapper(sql) {
                "coalesce".into()
            } else {
                "to_jsonb".into()
            }],
            column_types: vec![qdb_types::TAG_STRING],
            timestamp_index: -1,
            rows: Vec::new(),
        });
    }
    if is_create(sql) || is_transaction_control(sql) {
        return Ok(empty_result());
    }
    if is_alter(sql) {
        return Ok(empty_result());
    }
    if is_drop(sql) {
        return Ok(empty_result());
    }
    if is_insert(sql) {
        return describe_insert(data_dir, sql);
    }
    if is_update(sql) || is_delete(sql) {
        let parsed = parse_mutation(sql)?;
        return describe_returning(data_dir, &parsed.table_name, parsed.returning.as_deref());
    }
    execute_select(data_dir, sql)
}

fn execute_one(data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
    execute_one_at(data_dir, sql, None)
}

fn execute_one_at(
    data_dir: &Path,
    sql: &str,
    transaction_timestamp: Option<i64>,
) -> Result<QueryResult, Error> {
    let sql = sql.trim();
    if sql.is_empty() || is_transaction_control(sql) {
        return Ok(empty_result());
    }
    if is_create(sql) {
        return execute_create(data_dir, sql);
    }
    if is_alter(sql) {
        return execute_alter(data_dir, sql);
    }
    if is_drop(sql) {
        return execute_drop(data_dir, sql);
    }
    if is_schema_columns_query(sql) {
        return schema_columns(data_dir, sql);
    }
    if is_json_insert_wrapper(sql) {
        let insert = json_wrapper_insert(sql)?;
        let result = execute_insert_at(data_dir, insert, transaction_timestamp)?;
        return Ok(QueryResult {
            columns: vec!["to_jsonb".into()],
            column_types: vec![qdb_types::TAG_STRING],
            timestamp_index: -1,
            rows: result
                .rows
                .iter()
                .map(|row| vec![Scalar::Text(row_json(&result.columns, row))])
                .collect(),
        });
    }
    if is_json_mutation_wrapper(sql) {
        let inner = json_wrapper_mutation(sql)?;
        let result = execute_mutation_at(data_dir, inner, transaction_timestamp)?;
        let Some(row) = result.rows.first() else {
            return Ok(QueryResult {
                columns: vec!["to_jsonb".into()],
                column_types: vec![qdb_types::TAG_STRING],
                timestamp_index: -1,
                rows: Vec::new(),
            });
        };
        return Ok(QueryResult {
            columns: vec!["to_jsonb".into()],
            column_types: vec![qdb_types::TAG_STRING],
            timestamp_index: -1,
            rows: vec![vec![Scalar::Text(row_json(&result.columns, row))]],
        });
    }
    if is_json_select_wrapper(sql) {
        if is_json_pluck_wrapper(sql) {
            return execute_json_pluck(data_dir, sql);
        }
        let (inner, aggregate) = json_select_inner(sql)?;
        let lower_inner = inner.to_ascii_lowercase();
        if lower_inner.trim_start().starts_with("select t.*,")
            && lower_inner.contains("jsonb_agg(c)")
        {
            let Some(text) = execute_json_with_many(data_dir, inner, aggregate)? else {
                return Ok(empty_result());
            };
            return Ok(QueryResult {
                columns: vec!["to_jsonb".into()],
                column_types: vec![qdb_types::TAG_STRING],
                timestamp_index: -1,
                rows: vec![vec![Scalar::Text(text)]],
            });
        }
        if lower_inner.trim_start().starts_with("select t.*,")
            && lower_inner.contains("select to_jsonb(p)")
        {
            let Some(text) = execute_json_with_one(data_dir, inner, aggregate)? else {
                return Ok(empty_result());
            };
            return Ok(QueryResult {
                columns: vec!["to_jsonb".into()],
                column_types: vec![qdb_types::TAG_STRING],
                timestamp_index: -1,
                rows: vec![vec![Scalar::Text(text)]],
            });
        }
        let selected = execute_unlocked_at(data_dir, inner, transaction_timestamp)?;
        let text = if aggregate {
            let rows = selected
                .rows
                .iter()
                .map(|row| row_json(&selected.columns, row))
                .collect::<Vec<_>>();
            format!("[{}]", rows.join(","))
        } else {
            match selected.rows.first() {
                Some(row) => row_json(&selected.columns, row),
                None => return Ok(empty_result()),
            }
        };
        return Ok(QueryResult {
            columns: vec!["to_jsonb".into()],
            column_types: vec![qdb_types::TAG_STRING],
            timestamp_index: -1,
            rows: vec![vec![Scalar::Text(text)]],
        });
    }
    if is_insert(sql) {
        return execute_insert_at(data_dir, sql, transaction_timestamp);
    }
    if is_update(sql) || is_delete(sql) {
        return execute_mutation_at(data_dir, sql, transaction_timestamp);
    }
    if let Some((default_label, alias, precision)) = parse_clock_select_without_from(sql) {
        let timestamp = match transaction_timestamp {
            Some(timestamp) => timestamp,
            None => current_timestamp_micros()?,
        };
        let timestamp = precision.map_or(timestamp, |precision| {
            round_timestamp_precision(timestamp, precision)
        });
        return Ok(QueryResult {
            columns: vec![alias.unwrap_or(default_label)],
            column_types: vec![qdb_types::TAG_TIMESTAMP],
            timestamp_index: -1,
            rows: vec![vec![Scalar::Timestamp(timestamp)]],
        });
    }
    let timestamp_sql =
        transaction_timestamp.map(|timestamp| rewrite_transaction_timestamp(sql, timestamp));
    execute_select(data_dir, timestamp_sql.as_deref().unwrap_or(sql))
}

fn parse_clock_select_without_from(sql: &str) -> Option<(String, Option<String>, Option<u32>)> {
    let statement = sql.trim().trim_end_matches(';').trim();
    let lower = statement.to_ascii_lowercase();
    let select_end = skip_keyword(&lower, 0, "select").ok()?;
    let projection = skip_space(statement, select_end);
    let lower_projection = statement[projection..].to_ascii_lowercase();
    let (default_label, mut expression_end, precision) = if lower_projection
        .starts_with("current_timestamp")
        && lower_projection
            .as_bytes()
            .get("current_timestamp".len())
            .is_none_or(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')))
    {
        (
            "current_timestamp",
            projection + "current_timestamp".len(),
            None,
        )
    } else if lower_projection.starts_with("now")
        && lower_projection
            .as_bytes()
            .get(3)
            .is_none_or(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')))
    {
        let mut open = projection + 3;
        while statement
            .as_bytes()
            .get(open)
            .is_some_and(u8::is_ascii_whitespace)
        {
            open += 1;
        }
        if statement.as_bytes().get(open) != Some(&b'(') {
            return None;
        }
        let mut close = open + 1;
        while statement
            .as_bytes()
            .get(close)
            .is_some_and(u8::is_ascii_whitespace)
        {
            close += 1;
        }
        if statement.as_bytes().get(close) != Some(&b')') {
            return None;
        }
        ("now", close + 1, None)
    } else {
        return None;
    };
    if default_label == "current_timestamp" {
        let open = skip_space(statement, expression_end);
        if statement.as_bytes().get(open) == Some(&b'(') {
            let close = statement[open + 1..].find(')')? + open + 1;
            let digits = statement[open + 1..close].trim();
            let value = digits.parse::<u32>().ok()?;
            expression_end = close + 1;
            // PostgreSQL accepts precision above its microsecond resolution, clamping it to 6.
            let precision = value.min(6);
            let alias_start = skip_space(statement, expression_end);
            return parse_clock_alias(statement, default_label, alias_start, Some(precision));
        }
    }
    let alias_start = skip_space(statement, expression_end);
    if alias_start == statement.len() {
        return Some((default_label.to_string(), None, precision));
    }
    parse_clock_alias(statement, default_label, alias_start, precision)
}

fn parse_clock_alias(
    statement: &str,
    default_label: &str,
    alias_start: usize,
    precision: Option<u32>,
) -> Option<(String, Option<String>, Option<u32>)> {
    if alias_start == statement.len() {
        return Some((default_label.to_string(), None, precision));
    }
    let rest = &statement[alias_start..];
    let rest_lower = rest.to_ascii_lowercase();
    let alias_sql = if rest_lower.starts_with("as ")
        || rest_lower.starts_with("as\t")
        || rest_lower.starts_with("as\n")
    {
        &rest[2..]
    } else {
        rest
    };
    let (alias, end) = read_identifier(alias_sql, 0).ok()?;
    if !alias_sql[end..].trim().is_empty()
        || matches!(
            alias.to_ascii_lowercase().as_str(),
            "from" | "where" | "limit"
        )
    {
        return None;
    }
    Some((default_label.to_string(), Some(alias), precision))
}

fn round_timestamp_precision(timestamp_micros: i64, precision: u32) -> i64 {
    let scale = 10_i128.pow(6 - precision.min(6));
    let value = i128::from(timestamp_micros);
    let offset = scale / 2;
    let rounded = if value < 0 {
        -(((-value + offset) / scale) * scale)
    } else {
        ((value + offset) / scale) * scale
    };
    rounded as i64
}

fn rewrite_transaction_timestamp(sql: &str, timestamp_micros: i64) -> String {
    let bytes = sql.as_bytes();
    let mut rewritten = String::with_capacity(sql.len());
    let mut index = 0;
    let mut copied_until = 0;
    let mut block_comment_depth = 0usize;
    let mut single_quoted = false;
    let mut double_quoted = false;
    let mut line_comment = false;

    while index < bytes.len() {
        if line_comment {
            if bytes[index] == b'\n' {
                line_comment = false;
            }
            index += 1;
            continue;
        }
        if block_comment_depth > 0 {
            if bytes[index..].starts_with(b"/*") {
                block_comment_depth += 1;
                index += 2;
            } else if bytes[index..].starts_with(b"*/") {
                block_comment_depth -= 1;
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if single_quoted {
            if bytes[index] == b'\'' {
                if bytes.get(index + 1) == Some(&b'\'') {
                    index += 2;
                } else {
                    single_quoted = false;
                    index += 1;
                }
            } else {
                index += 1;
            }
            continue;
        }
        if double_quoted {
            if bytes[index] == b'"' {
                if bytes.get(index + 1) == Some(&b'"') {
                    index += 2;
                } else {
                    double_quoted = false;
                    index += 1;
                }
            } else {
                index += 1;
            }
            continue;
        }
        if bytes[index..].starts_with(b"--") {
            line_comment = true;
            index += 2;
            continue;
        }
        if bytes[index..].starts_with(b"/*") {
            block_comment_depth = 1;
            index += 2;
            continue;
        }
        match bytes[index] {
            b'\'' => {
                single_quoted = true;
                index += 1;
                continue;
            }
            b'"' => {
                double_quoted = true;
                index += 1;
                continue;
            }
            _ => {}
        }

        let previous_is_identifier = index > 0
            && (bytes[index - 1].is_ascii_alphanumeric()
                || matches!(bytes[index - 1], b'_' | b'$' | b'.'));
        if previous_is_identifier {
            index += 1;
            continue;
        }
        let current_timestamp_end = index + "current_timestamp".len();
        let current_timestamp = bytes
            .get(index..current_timestamp_end)
            .is_some_and(|token| token.eq_ignore_ascii_case(b"current_timestamp"))
            && bytes
                .get(current_timestamp_end)
                .is_none_or(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')));
        let now_end = index + 3;
        let is_now = bytes
            .get(index..now_end)
            .is_some_and(|token| token.eq_ignore_ascii_case(b"now"))
            && bytes
                .get(now_end)
                .is_none_or(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')));
        let mut token_end = if current_timestamp {
            current_timestamp_end
        } else if is_now {
            let mut open = now_end;
            while bytes.get(open).is_some_and(u8::is_ascii_whitespace) {
                open += 1;
            }
            if bytes.get(open) == Some(&b'(') {
                let mut close = open + 1;
                while bytes.get(close).is_some_and(u8::is_ascii_whitespace) {
                    close += 1;
                }
                if bytes.get(close) == Some(&b')') {
                    close + 1
                } else {
                    index += 1;
                    continue;
                }
            } else {
                index += 1;
                continue;
            }
        } else {
            index += 1;
            continue;
        };
        let mut precision = None;
        if current_timestamp {
            let mut after = token_end;
            while bytes.get(after).is_some_and(u8::is_ascii_whitespace) {
                after += 1;
            }
            if bytes.get(after) == Some(&b'(') {
                let mut close = after + 1;
                while bytes.get(close).is_some_and(u8::is_ascii_whitespace) {
                    close += 1;
                }
                if bytes.get(close) == Some(&b')') {
                    token_end = close + 1;
                } else if let Some(relative_close) =
                    bytes[after + 1..].iter().position(|byte| *byte == b')')
                {
                    let close = after + 1 + relative_close;
                    let digits = sql[after + 1..close].trim();
                    if !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) {
                        precision = digits.parse::<u32>().ok();
                        if precision.is_some() {
                            precision = precision.map(|value| value.min(6));
                            token_end = close + 1;
                        }
                    }
                }
            }
        }
        rewritten.push_str(&sql[copied_until..index]);
        let timestamp = precision.map_or(timestamp_micros, |precision| {
            round_timestamp_precision(timestamp_micros, precision)
        });
        rewritten.push_str(&format!("to_timestamp('{timestamp}')"));
        index = token_end;
        copied_until = token_end;
    }
    rewritten.push_str(&sql[copied_until..]);
    rewritten
}

fn execute_create(data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
    let lower = sql.to_ascii_lowercase();
    let mut at = skip_keyword(&lower, 0, "create")?;
    at = skip_keyword(&lower, at, "table")?;
    let if_not_exists = lower[at..].starts_with("if not exists");
    if if_not_exists {
        at += "if not exists".len();
    }
    at = skip_space(sql, at);
    let (name, name_end) = read_identifier(sql, at)?;
    let table_name = name.to_ascii_lowercase();
    if table_name == SCHEMA_DEFAULTS_TABLE {
        return Err(Error::new(
            "table name is reserved for native schema defaults",
        ));
    }
    let open = skip_space(sql, name_end);
    if sql.as_bytes().get(open) != Some(&b'(') {
        return Err(Error::new("CREATE TABLE requires a column list"));
    }
    let (body, end) = parenthesized(sql, open)?;
    if !sql[end..].trim().is_empty() {
        return Err(Error::new("unsupported CREATE TABLE clause"));
    }
    let mut columns = Vec::new();
    let mut schema_options = Vec::new();
    let mut primary_key_columns = Vec::<(Vec<String>, Option<String>, (bool, bool))>::new();
    let mut unique_columns = Vec::<(Vec<String>, Option<String>, (bool, bool))>::new();
    let mut foreign_keys = Vec::<(Vec<String>, ReferenceDefinition, Option<String>)>::new();
    for definition in split_top_level(body, b',')? {
        let definition = definition.trim();
        let lower_definition = definition.to_ascii_lowercase();
        if lower_definition.starts_with("primary ")
            || lower_definition.starts_with("unique ")
            || lower_definition.starts_with("foreign ")
            || lower_definition.starts_with("constraint ")
        {
            let (constraint_name, body) = strip_constraint_name(definition)?;
            let mut recognized = false;
            if let Some(columns) = constraint_columns(body, "primary key")? {
                let timing = parse_key_deferrability(body, "primary key")?;
                primary_key_columns.push((columns, constraint_name.clone(), timing));
                recognized = true;
            }
            if let Some(columns) = constraint_columns(body, "unique")? {
                let timing = parse_key_deferrability(body, "unique")?;
                unique_columns.push((columns, constraint_name.clone(), timing));
                recognized = true;
            }
            if let Some(columns) = constraint_columns(body, "foreign key")? {
                let reference = parse_references_clause(body)?
                    .ok_or_else(|| Error::new("FOREIGN KEY requires REFERENCES"))?;
                foreign_keys.push((columns, reference, constraint_name.clone()));
                recognized = true;
            }
            if !recognized {
                return Err(Error::new("unsupported CREATE TABLE constraint"));
            }
            continue;
        }
        let (column_name, column_end) = read_identifier(definition, 0)?;
        let type_start = skip_space(definition, column_end);
        let type_end = definition[type_start..]
            .find(|ch: char| ch.is_whitespace() || ch == '(')
            .map_or(definition.len(), |relative| type_start + relative);
        let type_name = definition[type_start..type_end].to_ascii_lowercase();
        let type_tag = postgres_type_tag(&type_name)?;
        let default_expr = if let Some(default_at) = find_keyword_outside(definition, 0, "default")
        {
            let value_start = skip_space(definition, default_at + "default".len());
            let value_end = ["not null", "unique", "primary key", "references", "check"]
                .iter()
                .filter_map(|keyword| find_keyword_outside(&definition[value_start..], 0, keyword))
                .map(|offset| value_start + offset)
                .min()
                .unwrap_or(definition.len());
            let expression = definition[value_start..value_end].trim();
            if expression.is_empty() {
                return Err(Error::new(
                    "DEFAULT requires a supported literal expression",
                ));
            }
            parse_literal(expression)?;
            Some(expression.to_string())
        } else {
            None
        };
        let primary_key = find_keyword_outside(definition, 0, "primary key").is_some();
        let unique = find_keyword_outside(definition, 0, "unique").is_some();
        let reference = parse_references_clause(definition)?;
        let primary_key_timing = parse_key_deferrability(definition, "primary key")?;
        let unique_timing = parse_key_deferrability(definition, "unique")?;
        let not_null = find_keyword_outside(definition, 0, "not null").is_some();
        let primary_key_name = named_inline_constraint(definition, "primary key")?;
        let unique_name = if primary_key {
            None
        } else {
            named_inline_constraint(definition, "unique")?
        };
        let reference_name = named_inline_constraint(definition, "references")?;
        schema_options.push(SchemaOptions {
            default_expr,
            not_null,
            primary_key,
            primary_key_name,
            primary_key_deferrable: primary_key_timing.0,
            primary_key_initially_deferred: primary_key_timing.1,
            primary_key_deferred: primary_key_timing.1,
            unique: unique || primary_key,
            unique_name,
            unique_deferrable: !primary_key && unique_timing.0,
            unique_initially_deferred: !primary_key && unique_timing.1,
            unique_deferred: !primary_key && unique_timing.1,
            reference: reference.as_ref().map(|reference| reference.target.clone()),
            reference_name,
            on_delete_cascade: reference
                .as_ref()
                .is_some_and(|reference| reference.on_delete_cascade),
            on_update_cascade: reference
                .as_ref()
                .is_some_and(|reference| reference.on_update_cascade),
            reference_deferrable: reference
                .as_ref()
                .is_some_and(|reference| reference.deferrable),
            reference_initially_deferred: reference
                .as_ref()
                .is_some_and(|reference| reference.initially_deferred),
            reference_deferred: reference
                .as_ref()
                .is_some_and(|reference| reference.initially_deferred),
        });
        columns.push(ColumnDefinition {
            name: column_name.to_ascii_lowercase(),
            type_tag,
        });
    }
    for (names, constraint_name, (deferrable, initially_deferred)) in unique_columns {
        let name = names.join("_");
        let constraint_name =
            constraint_name.unwrap_or_else(|| format!("{}_{}_key", table_name, name));
        for name in names {
            let index = columns
                .iter()
                .position(|column| column.name.eq_ignore_ascii_case(&name))
                .ok_or_else(|| Error::new(format!("UNIQUE column `{name}` does not exist")))?;
            schema_options[index].unique = true;
            schema_options[index].unique_name = Some(constraint_name.clone());
            schema_options[index].unique_deferrable = deferrable;
            schema_options[index].unique_initially_deferred = initially_deferred;
            schema_options[index].unique_deferred = initially_deferred;
        }
    }
    for (names, constraint_name, (deferrable, initially_deferred)) in primary_key_columns {
        let constraint_name = constraint_name.unwrap_or_else(|| format!("{}_pkey", table_name));
        for name in names {
            let index = columns
                .iter()
                .position(|column| column.name.eq_ignore_ascii_case(&name))
                .ok_or_else(|| Error::new(format!("PRIMARY KEY column `{name}` does not exist")))?;
            schema_options[index].primary_key = true;
            schema_options[index].unique = true;
            schema_options[index].primary_key_name = Some(constraint_name.clone());
            schema_options[index].primary_key_deferrable = deferrable;
            schema_options[index].primary_key_initially_deferred = initially_deferred;
            schema_options[index].primary_key_deferred = initially_deferred;
        }
    }
    for (names, reference, constraint_name) in foreign_keys {
        let default_name = format!("{}_{}_fkey", table_name, names.join("_"));
        let constraint_name = constraint_name.unwrap_or(default_name);
        let (parent, target_cols) = reference
            .target
            .split_once('.')
            .ok_or_else(|| Error::new("invalid native foreign-key reference"))?;
        let targets = target_cols.split(',').collect::<Vec<_>>();
        if names.len() != targets.len() {
            return Err(Error::new(
                "foreign-key column count does not match referenced column count",
            ));
        }
        for (name, target) in names.iter().zip(targets) {
            let index = columns
                .iter()
                .position(|column| column.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| Error::new(format!("FOREIGN KEY column `{name}` does not exist")))?;
            schema_options[index].reference = Some(format!("{parent}.{target}"));
            schema_options[index].on_delete_cascade = reference.on_delete_cascade;
            schema_options[index].on_update_cascade = reference.on_update_cascade;
            schema_options[index].reference_deferrable = reference.deferrable;
            schema_options[index].reference_initially_deferred = reference.initially_deferred;
            schema_options[index].reference_deferred = reference.initially_deferred;
            schema_options[index].reference_name = Some(constraint_name.clone());
        }
    }
    for (column, options) in columns.iter().zip(&mut schema_options) {
        if options.primary_key && options.primary_key_name.is_none() {
            options.primary_key_name = Some(format!("{}_pkey", table_name));
        }
        if options.unique && !options.primary_key && options.unique_name.is_none() {
            options.unique_name = Some(format!("{}_{}_key", table_name, column.name));
        }
        if options.reference.is_some() && options.reference_name.is_none() {
            options.reference_name = Some(format!("{}_{}_fkey", table_name, column.name));
        }
    }
    let mut fk_groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, option) in schema_options.iter().enumerate() {
        if option.reference.is_some() {
            fk_groups
                .entry(
                    option
                        .reference_name
                        .clone()
                        .unwrap_or_else(|| format!("column:{index}")),
                )
                .or_default()
                .push(index);
        }
    }
    for members in fk_groups.values() {
        let first = schema_options[members[0]].reference.clone().unwrap();
        let (parent_name, target_columns) = first
            .split_once('.')
            .ok_or_else(|| Error::new("invalid native foreign-key reference"))?;
        let parent_name = parent_name.to_string();
        let mut targets = if target_columns == "*" {
            vec!["*".to_string()]
        } else if members.len() == 1 {
            target_columns
                .split(',')
                .map(str::to_string)
                .collect::<Vec<_>>()
        } else {
            members
                .iter()
                .map(|member| {
                    let reference = schema_options[*member].reference.as_deref().unwrap();
                    reference
                        .split_once('.')
                        .map(|(_, col)| col.to_string())
                        .ok_or_else(|| Error::new("invalid native foreign-key reference"))
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        if targets == ["*"] {
            if parent_name == table_name {
                targets = schema_options
                    .iter()
                    .enumerate()
                    .filter(|(_, option)| option.primary_key)
                    .map(|(idx, _)| columns[idx].name.clone())
                    .collect();
            } else {
                let parent = open_table(data_dir, &parent_name)?;
                let parent_options = load_schema_options(data_dir, &parent_name, &parent)?;
                targets = parent_options
                    .iter()
                    .enumerate()
                    .filter(|(_, option)| option.primary_key)
                    .map(|(idx, _)| parent.meta.columns[idx].name.clone())
                    .collect();
            }
        }
        if targets.len() != members.len() {
            return Err(Error::new(
                "foreign-key column count does not match referenced candidate key",
            ));
        }
        if parent_name != table_name {
            let child_types = members
                .iter()
                .map(|i| columns[*i].type_tag)
                .collect::<Vec<_>>();
            targets = validate_reference_columns(data_dir, &parent_name, &targets, &child_types)?;
        }
        for (member, target) in members.iter().zip(targets) {
            let parent_index = columns.iter().position(|column| column.name == target);
            let parent_type = if parent_name == table_name {
                let parent_index = parent_index.ok_or_else(|| {
                    Error::new(format!("referenced column `{target}` does not exist"))
                })?;
                parent_index
            } else {
                let parent = open_table(data_dir, &parent_name)?;
                parent
                    .column_index(&target)
                    .ok_or_else(|| Error::new("referenced column does not exist"))?
            };
            let type_tag = if parent_name == table_name {
                columns[parent_type].type_tag
            } else {
                open_table(data_dir, &parent_name)?.meta.columns[parent_type].tag
            };
            if columns[*member].type_tag != type_tag {
                return Err(Error::new(
                    "foreign-key columns must have the same QuestDB type",
                ));
            }
            schema_options[*member].reference = Some(format!("{parent_name}.{target}"));
        }
    }
    let metadata = columns
        .iter()
        .zip(schema_options)
        .filter(|(_, options)| !options.is_empty())
        .map(|(column, options)| (column.name.clone(), options))
        .collect::<Vec<_>>();
    if !metadata.is_empty() {
        if if_not_exists && open_table(data_dir, &table_name).is_ok() {
            return Ok(empty_result());
        }
        let staging_root = create_staging_database(data_dir)?;
        let staged_result = create_table(&staging_root, &table_name, &columns)
            .and_then(|()| persist_schema_options(&staging_root, &table_name, &metadata));
        if let Err(error) = staged_result {
            let _ = fs::remove_dir_all(&staging_root);
            return Err(error);
        }
        publish_staged_database(data_dir, &staging_root)?;
        return Ok(empty_result());
    }
    match create_table(data_dir, &table_name, &columns) {
        Ok(()) => Ok(empty_result()),
        Err(error) if if_not_exists && open_table(data_dir, &table_name).is_ok() => {
            let _ = error;
            Ok(empty_result())
        }
        Err(error) => Err(error),
    }
}

fn execute_alter(data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    let lower = trimmed.to_ascii_lowercase();
    let mut at = skip_keyword(&lower, 0, "alter")?;
    at = skip_keyword(&lower, at, "table")?;
    at = skip_space(trimmed, at);
    let (table_name, table_end) = read_identifier(trimmed, at)?;
    let table_name = table_name.to_ascii_lowercase();
    at = skip_space(trimmed, table_end);
    if lower[at..].starts_with("drop")
        && lower[at + "drop".len()..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    {
        return execute_alter_drop_constraint(data_dir, &table_name, &trimmed[at..]);
    }
    at = skip_keyword(&lower, at, "add")?;
    at = skip_space(trimmed, at);
    if lower[at..].starts_with("constraint")
        && lower[at + "constraint".len()..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    {
        return execute_alter_add_constraint(data_dir, &table_name, &trimmed[at..]);
    }
    if lower[at..].starts_with("column")
        && lower[at + "column".len()..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    {
        at += "column".len();
    }
    at = skip_space(trimmed, at);
    let if_not_exists = lower[at..].starts_with("if not exists");
    if if_not_exists {
        at += "if not exists".len();
    }
    let definition = trimmed[skip_space(trimmed, at)..].trim();
    if definition.is_empty() {
        return Err(Error::new("ALTER TABLE ADD COLUMN requires a definition"));
    }

    let table = open_table(data_dir, &table_name)?;
    let (column, mut option) = parse_column_definition(definition)?;
    if option.primary_key && option.primary_key_name.is_none() {
        option.primary_key_name = Some(format!("{table_name}_pkey"));
    }
    if option.unique && !option.primary_key && option.unique_name.is_none() {
        option.unique_name = Some(format!("{table_name}_{}_key", column.name));
    }
    if option.reference.is_some() && option.reference_name.is_none() {
        option.reference_name = Some(format!("{table_name}_{}_fkey", column.name));
    }
    if table.column_index(&column.name).is_some() {
        if if_not_exists {
            return Ok(empty_result());
        }
        return Err(Error::new(format!(
            "column `{}` already exists in `{table_name}`",
            column.name
        )));
    }
    if let Some(reference) = &option.reference {
        validate_reference_target(data_dir, reference, column.type_tag)?;
    }

    let mut definitions = table
        .meta
        .columns
        .iter()
        .map(|existing| ColumnDefinition {
            name: existing.name.clone(),
            type_tag: existing.raw_type,
        })
        .collect::<Vec<_>>();
    definitions.push(column.clone());
    let existing_options = load_schema_options(data_dir, &table_name, &table)?;
    let mut options = existing_options;
    options.push(option.clone());
    let mut rows = (0..table.row_count())
        .map(|row_index| {
            table
                .columns
                .iter()
                .map(|values| values[row_index].clone())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut validation_table = table.clone();
    validation_table.meta.column_count += 1;
    validation_table.meta.columns.push(ColumnMeta {
        name: column.name.clone(),
        raw_type: column.type_tag,
        tag: column.type_tag,
        symbol_index: None,
    });
    let default_value = option
        .default_expr
        .as_deref()
        .map(parse_literal)
        .transpose()?
        .map(|value| coerce_value(value, column.type_tag, &column.name))
        .transpose()?;
    for row in &mut rows {
        row.push(default_value.clone().unwrap_or(Scalar::Null));
    }
    validation_table.columns.push(
        rows.iter()
            .map(|row| row[table.meta.columns.len()].clone())
            .collect(),
    );
    validate_schema_rows_immediate(data_dir, &table_name, &validation_table, &options, &rows)?;

    let staging_root = create_staging_database(data_dir)?;
    let staged_result = replace_table_schema(&staging_root, &table_name, &definitions, &rows)
        .and_then(|()| {
            if option.is_empty() {
                Ok(())
            } else {
                persist_schema_options(&staging_root, &table_name, &[(column.name.clone(), option)])
            }
        });
    if let Err(error) = staged_result {
        let _ = fs::remove_dir_all(&staging_root);
        return Err(error);
    }
    publish_staged_database(data_dir, &staging_root)?;
    Ok(empty_result())
}

fn execute_alter_add_constraint(
    data_dir: &Path,
    table_name: &str,
    definition: &str,
) -> Result<QueryResult, Error> {
    let after_keyword = skip_space(definition, "constraint".len());
    let (constraint_name, constraint_end) = read_identifier(definition, after_keyword)?;
    let constraint_name = constraint_name.to_ascii_lowercase();
    let constraint = definition[skip_space(definition, constraint_end)..].trim();
    let constraint_lower = constraint.to_ascii_lowercase();
    let table = open_table(data_dir, table_name)?;
    let mut options = load_schema_options(data_dir, table_name, &table)?;

    let (column_names, kind) = if constraint_lower.starts_with("primary key") {
        ensure_constraint_has_no_tail(constraint, "primary key")?;
        (
            constraint_columns(constraint, "primary key")?
                .ok_or_else(|| Error::new("unsupported ALTER TABLE constraint"))?,
            "primary key",
        )
    } else if constraint_lower.starts_with("unique") {
        ensure_constraint_has_no_tail(constraint, "unique")?;
        (
            constraint_columns(constraint, "unique")?
                .ok_or_else(|| Error::new("unsupported ALTER TABLE constraint"))?,
            "unique",
        )
    } else if constraint_lower.starts_with("foreign key") {
        (
            constraint_columns(constraint, "foreign key")?
                .ok_or_else(|| Error::new("unsupported ALTER TABLE constraint"))?,
            "foreign key",
        )
    } else {
        return Err(Error::new("unsupported ALTER TABLE constraint"));
    };
    let key_timing = if kind == "foreign key" {
        (false, false)
    } else {
        parse_key_deferrability(constraint, kind)?
    };
    let column_indexes = column_names
        .iter()
        .map(|name| {
            table
                .column_index(name)
                .ok_or_else(|| Error::new(format!("column `{name}` does not exist")))
        })
        .collect::<Result<Vec<_>, _>>()?;

    match kind {
        "primary key" => {
            for (index, name) in column_indexes.iter().zip(&column_names) {
                if options[*index].primary_key {
                    return Err(Error::new(format!(
                        "column `{name}` already has a PRIMARY KEY constraint"
                    )));
                }
                options[*index].primary_key = true;
                options[*index].unique = true;
                options[*index].primary_key_name = Some(constraint_name.clone());
                options[*index].primary_key_deferrable = key_timing.0;
                options[*index].primary_key_initially_deferred = key_timing.1;
                options[*index].primary_key_deferred = key_timing.1;
            }
        }
        "unique" => {
            for (index, name) in column_indexes.iter().zip(&column_names) {
                if options[*index].unique_name.is_some() {
                    return Err(Error::new(format!(
                        "column `{name}` already has a UNIQUE constraint"
                    )));
                }
                options[*index].unique = true;
                options[*index].unique_name = Some(constraint_name.clone());
                options[*index].unique_deferrable = key_timing.0;
                options[*index].unique_initially_deferred = key_timing.1;
                options[*index].unique_deferred = key_timing.1;
            }
        }
        "foreign key" => {
            for (index, name) in column_indexes.iter().zip(&column_names) {
                if options[*index].reference.is_some() {
                    return Err(Error::new(format!(
                        "column `{name}` already has a FOREIGN KEY constraint"
                    )));
                }
            }
            let reference = parse_references_clause(constraint)?
                .ok_or_else(|| Error::new("FOREIGN KEY requires REFERENCES"))?;
            let (parent_name, target_names) = reference
                .target
                .split_once('.')
                .ok_or_else(|| Error::new("invalid foreign-key reference"))?;
            let mut target_names = target_names
                .split(',')
                .map(str::to_string)
                .collect::<Vec<_>>();
            if target_names == ["*"] {
                let parent = open_table(data_dir, parent_name)?;
                let parent_options = load_schema_options(data_dir, parent_name, &parent)?;
                target_names = parent_options
                    .iter()
                    .enumerate()
                    .filter(|(_, option)| option.primary_key)
                    .map(|(index, _)| parent.meta.columns[index].name.clone())
                    .collect();
            }
            if target_names.len() != column_indexes.len() {
                return Err(Error::new(
                    "foreign-key column count does not match referenced column count",
                ));
            }
            let types = column_indexes
                .iter()
                .map(|index| table.meta.columns[*index].tag)
                .collect::<Vec<_>>();
            let normalized =
                validate_reference_columns(data_dir, parent_name, &target_names, &types)?;
            for ((index, target), name) in column_indexes.iter().zip(normalized).zip(&column_names)
            {
                options[*index].reference = Some(format!("{parent_name}.{target}"));
                options[*index].reference_name = Some(constraint_name.clone());
                options[*index].on_delete_cascade = reference.on_delete_cascade;
                options[*index].on_update_cascade = reference.on_update_cascade;
                options[*index].reference_deferrable = reference.deferrable;
                options[*index].reference_initially_deferred = reference.initially_deferred;
                options[*index].reference_deferred = reference.initially_deferred;
                let _ = name;
            }
        }
        _ => unreachable!(),
    }

    let rows = (0..table.row_count())
        .map(|row_index| {
            table
                .columns
                .iter()
                .map(|column| column[row_index].clone())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    validate_schema_rows_immediate(data_dir, table_name, &table, &options, &rows)?;

    let staging_root = create_staging_database(data_dir)?;
    let metadata = table
        .meta
        .columns
        .iter()
        .zip(&options)
        .filter(|(_, option)| !option.is_empty())
        .map(|(column, option)| (column.name.clone(), option.clone()))
        .collect::<Vec<_>>();
    let staged_result = persist_schema_options(&staging_root, table_name, &metadata)
        .and_then(|()| replace_schema_catalog_options(&staging_root, table_name, &metadata));
    if let Err(error) = staged_result {
        let _ = fs::remove_dir_all(&staging_root);
        return Err(error);
    }
    publish_staged_database(data_dir, &staging_root)?;
    Ok(empty_result())
}

fn ensure_constraint_has_no_tail(definition: &str, constraint: &str) -> Result<(), Error> {
    let at = find_keyword_outside(definition, 0, constraint)
        .ok_or_else(|| Error::new("unsupported ALTER TABLE constraint"))?;
    let open = skip_space(definition, at + constraint.len());
    let _ = parenthesized(definition, open)?;
    parse_key_deferrability(definition, constraint)?;
    Ok(())
}

fn replace_schema_catalog_options(
    data_dir: &Path,
    table_name: &str,
    metadata: &[(String, SchemaOptions)],
) -> Result<(), Error> {
    let catalog = open_table(data_dir, SCHEMA_DEFAULTS_TABLE)?;
    let table_index = catalog
        .column_index("table_name")
        .ok_or_else(|| Error::new("native schema catalog is missing table_name"))?;
    let mut rows = (0..catalog.row_count())
        .filter_map(|row_index| {
            if catalog.columns[table_index][row_index] == Scalar::Text(table_name.to_string()) {
                None
            } else {
                Some(
                    catalog
                        .columns
                        .iter()
                        .map(|column| column[row_index].clone())
                        .collect::<Vec<_>>(),
                )
            }
        })
        .collect::<Vec<_>>();
    rows.extend(metadata.iter().map(|(column_name, option)| {
        vec![
            Scalar::Text(table_name.to_string()),
            Scalar::Text(column_name.clone()),
            Scalar::Text(encode_schema_options(option)),
            Scalar::Boolean(option.not_null),
            Scalar::Boolean(option.primary_key),
            Scalar::Boolean(option.unique),
            Scalar::Text(option.reference.clone().unwrap_or_default()),
        ]
    }));
    replace_table_rows(data_dir, SCHEMA_DEFAULTS_TABLE, &rows)
}

fn parse_column_definition(definition: &str) -> Result<(ColumnDefinition, SchemaOptions), Error> {
    let (column_name, column_end) = read_identifier(definition, 0)?;
    let type_start = skip_space(definition, column_end);
    let type_end = definition[type_start..]
        .find(|ch: char| ch.is_whitespace() || ch == '(')
        .map_or(definition.len(), |relative| type_start + relative);
    let type_name = definition[type_start..type_end].to_ascii_lowercase();
    let type_tag = postgres_type_tag(&type_name)?;
    let default_expr = if let Some(default_at) = find_keyword_outside(definition, 0, "default") {
        let value_start = skip_space(definition, default_at + "default".len());
        let value_end = ["not null", "unique", "primary key", "references", "check"]
            .iter()
            .filter_map(|keyword| find_keyword_outside(&definition[value_start..], 0, keyword))
            .map(|offset| value_start + offset)
            .min()
            .unwrap_or(definition.len());
        let expression = definition[value_start..value_end].trim();
        if expression.is_empty() {
            return Err(Error::new(
                "DEFAULT requires a supported literal expression",
            ));
        }
        parse_literal(expression)?;
        Some(expression.to_string())
    } else {
        None
    };
    let primary_key = find_keyword_outside(definition, 0, "primary key").is_some();
    let unique = find_keyword_outside(definition, 0, "unique").is_some();
    let not_null = find_keyword_outside(definition, 0, "not null").is_some();
    let reference = parse_references_clause(definition)?;
    let primary_key_timing = parse_key_deferrability(definition, "primary key")?;
    let unique_timing = parse_key_deferrability(definition, "unique")?;
    Ok((
        ColumnDefinition {
            name: column_name.to_ascii_lowercase(),
            type_tag,
        },
        SchemaOptions {
            default_expr,
            not_null,
            primary_key,
            primary_key_name: named_inline_constraint(definition, "primary key")?,
            primary_key_deferrable: primary_key_timing.0,
            primary_key_initially_deferred: primary_key_timing.1,
            primary_key_deferred: primary_key_timing.1,
            unique: unique || primary_key,
            unique_name: if primary_key {
                None
            } else {
                named_inline_constraint(definition, "unique")?
            },
            unique_deferrable: !primary_key && unique_timing.0,
            unique_initially_deferred: !primary_key && unique_timing.1,
            unique_deferred: !primary_key && unique_timing.1,
            reference: reference.as_ref().map(|reference| reference.target.clone()),
            reference_name: named_inline_constraint(definition, "references")?,
            on_delete_cascade: reference
                .as_ref()
                .is_some_and(|reference| reference.on_delete_cascade),
            on_update_cascade: reference
                .as_ref()
                .is_some_and(|reference| reference.on_update_cascade),
            reference_deferrable: reference
                .as_ref()
                .is_some_and(|reference| reference.deferrable),
            reference_initially_deferred: reference
                .as_ref()
                .is_some_and(|reference| reference.initially_deferred),
            reference_deferred: reference
                .as_ref()
                .is_some_and(|reference| reference.initially_deferred),
        },
    ))
}

fn constraint_columns(definition: &str, constraint: &str) -> Result<Option<Vec<String>>, Error> {
    let Some(constraint_at) = find_keyword_outside(definition, 0, constraint) else {
        return Ok(None);
    };
    let open = skip_space(definition, constraint_at + constraint.len());
    if definition.as_bytes().get(open) != Some(&b'(') {
        return Err(Error::new(format!("{constraint} requires a column list")));
    }
    let (columns, _close) = parenthesized(definition, open)?;
    if constraint != "foreign key" {
        parse_key_deferrability(definition, constraint)?;
    }
    let names = split_top_level(columns, b',')?
        .into_iter()
        .map(|part| {
            let part = part.trim();
            let (name, end) = read_identifier(part, 0)?;
            if !part[end..].trim().is_empty() {
                return Err(Error::new(format!("invalid {constraint} column list")));
            }
            Ok(name.to_ascii_lowercase())
        })
        .collect::<Result<Vec<_>, Error>>()?;
    if names.is_empty() {
        return Err(Error::new(format!(
            "{constraint} requires at least one column"
        )));
    }
    Ok(Some(names))
}

fn parse_key_deferrability(definition: &str, constraint: &str) -> Result<(bool, bool), Error> {
    let Some(constraint_at) = find_keyword_outside(definition, 0, constraint) else {
        return Ok((false, false));
    };
    let open = skip_space(definition, constraint_at + constraint.len());
    let suffix_start = if definition.as_bytes().get(open) == Some(&b'(') {
        parenthesized(definition, open)?.1
    } else {
        open
    };
    let mut suffix = &definition[suffix_start..];
    if let Some(reference_at) = find_keyword_outside(suffix, 0, "references") {
        suffix = &suffix[..reference_at];
    }
    let suffix = suffix.trim().to_ascii_lowercase();
    if suffix.is_empty() {
        return Ok((false, false));
    }
    match suffix.as_str() {
        "deferrable" | "deferrable initially immediate" => Ok((true, false)),
        "deferrable initially deferred" => Ok((true, true)),
        "not deferrable" => Ok((false, false)),
        _ => Err(Error::new(format!(
            "unsupported {constraint} constraint clause"
        ))),
    }
}

fn strip_constraint_name(definition: &str) -> Result<(Option<String>, &str), Error> {
    let lower = definition.to_ascii_lowercase();
    if !lower.starts_with("constraint")
        || !lower["constraint".len()..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    {
        return Ok((None, definition));
    }
    let name_start = skip_space(definition, "constraint".len());
    let (name, end) = read_identifier(definition, name_start)?;
    let body_start = skip_space(definition, end);
    Ok((Some(name.to_ascii_lowercase()), &definition[body_start..]))
}

fn named_inline_constraint(definition: &str, constraint: &str) -> Result<Option<String>, Error> {
    let Some(at) = find_keyword_outside(definition, 0, "constraint") else {
        return Ok(None);
    };
    let tail = &definition[at + "constraint".len()..];
    let name_start = skip_space(tail, 0);
    let (name, name_end) = read_identifier(tail, name_start)?;
    let rest = &tail[skip_space(tail, name_end)..];
    if find_keyword_outside(rest, 0, constraint).is_some() {
        Ok(Some(name.to_ascii_lowercase()))
    } else {
        Ok(None)
    }
}

fn parse_references_clause(definition: &str) -> Result<Option<ReferenceDefinition>, Error> {
    let Some(at) = find_keyword_outside(definition, 0, "references") else {
        return Ok(None);
    };
    let tail = &definition[at + "references".len()..];
    let (table_name, end) = read_identifier(tail, skip_space(tail, 0))?;
    let target = skip_space(tail, end);
    let (column_names, actions_start) = if tail.as_bytes().get(target) == Some(&b'(') {
        let (columns, close) = parenthesized(tail, target)?;
        let names = split_top_level(columns, b',')?
            .into_iter()
            .map(|part| {
                let part = part.trim();
                let (name, end) = read_identifier(part, 0)?;
                if !part[end..].trim().is_empty() {
                    return Err(Error::new("invalid REFERENCES column"));
                }
                Ok(name.to_ascii_lowercase())
            })
            .collect::<Result<Vec<_>, Error>>()?;
        (names, close)
    } else {
        // SQL defaults an omitted reference target to the referenced primary key.
        (vec!["*".to_string()], target)
    };
    let (on_delete_cascade, on_update_cascade, deferrable, initially_deferred) =
        parse_foreign_key_actions(&tail[actions_start..])?;
    Ok(Some(ReferenceDefinition {
        target: format!(
            "{}.{}",
            table_name.to_ascii_lowercase(),
            column_names.join(",")
        ),
        on_delete_cascade,
        on_update_cascade,
        deferrable,
        initially_deferred,
    }))
}

fn parse_foreign_key_actions(tail: &str) -> Result<(bool, bool, bool, bool), Error> {
    let tokens = tail.split_whitespace().collect::<Vec<_>>();
    let mut on_delete_cascade = false;
    let mut on_update_cascade = false;
    let mut deferrable = false;
    let mut initially_deferred = false;
    let mut at = 0;
    while at < tokens.len() {
        if tokens[at].eq_ignore_ascii_case("on") {
            if at + 2 >= tokens.len() {
                return Err(Error::new("unsupported FOREIGN KEY action"));
            }
            let action = if tokens[at + 1].eq_ignore_ascii_case("delete") {
                &mut on_delete_cascade
            } else if tokens[at + 1].eq_ignore_ascii_case("update") {
                &mut on_update_cascade
            } else {
                return Err(Error::new("unsupported FOREIGN KEY action"));
            };
            if !tokens[at + 2].eq_ignore_ascii_case("cascade") || *action {
                return Err(Error::new(
                    "only one ON DELETE/UPDATE CASCADE action is supported",
                ));
            }
            *action = true;
            at += 3;
            continue;
        }
        if tokens[at].eq_ignore_ascii_case("deferrable") {
            deferrable = true;
            at += 1;
            continue;
        }
        if tokens[at].eq_ignore_ascii_case("not")
            && tokens
                .get(at + 1)
                .is_some_and(|token| token.eq_ignore_ascii_case("deferrable"))
        {
            deferrable = false;
            initially_deferred = false;
            at += 2;
            continue;
        }
        if tokens[at].eq_ignore_ascii_case("initially") {
            let Some(value) = tokens.get(at + 1) else {
                return Err(Error::new("INITIALLY requires DEFERRED or IMMEDIATE"));
            };
            if value.eq_ignore_ascii_case("deferred") {
                initially_deferred = true;
            } else if value.eq_ignore_ascii_case("immediate") {
                initially_deferred = false;
            } else {
                return Err(Error::new("INITIALLY requires DEFERRED or IMMEDIATE"));
            }
            at += 2;
            continue;
        }
        return Err(Error::new("unsupported FOREIGN KEY action"));
    }
    if initially_deferred && !deferrable {
        return Err(Error::new("INITIALLY DEFERRED requires DEFERRABLE"));
    }
    Ok((
        on_delete_cascade,
        on_update_cascade,
        deferrable,
        initially_deferred,
    ))
}

fn validate_reference_target(
    data_dir: &Path,
    reference: &str,
    child_type: i32,
) -> Result<String, Error> {
    let (table_name, column_name) = reference
        .split_once('.')
        .ok_or_else(|| Error::new("invalid native foreign-key reference"))?;
    let parent = open_table(data_dir, table_name)?;
    let options = load_schema_options(data_dir, table_name, &parent)?;
    let column_index = if column_name == "*" {
        let keys = options
            .iter()
            .enumerate()
            .filter(|(_, option)| option.primary_key)
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        if keys.len() != 1 {
            return Err(Error::new(
                "REFERENCES without a column requires a single-column PRIMARY KEY",
            ));
        }
        keys[0]
    } else {
        parent.column_index(column_name).ok_or_else(|| {
            Error::new(format!("referenced column `{column_name}` does not exist"))
        })?
    };
    if !options[column_index].unique && !options[column_index].primary_key {
        return Err(Error::new(
            "referenced column must have a single-column UNIQUE or PRIMARY KEY constraint",
        ));
    }
    if parent.meta.columns[column_index].tag != child_type {
        return Err(Error::new(
            "foreign-key columns must have the same QuestDB type",
        ));
    }
    Ok(format!(
        "{}.{}",
        table_name, parent.meta.columns[column_index].name
    ))
}

fn is_candidate_key(options: &[SchemaOptions], names: &[String], indexes: &[usize]) -> bool {
    let groups = |key: fn(&SchemaOptions) -> (bool, Option<&String>)| {
        let mut grouped: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, option) in options.iter().enumerate() {
            let (enabled, name) = key(option);
            if enabled {
                grouped
                    .entry(name.map_or_else(|| format!("single:{index}"), |name| name.clone()))
                    .or_default()
                    .push(index);
            }
        }
        grouped.values().any(|columns| {
            let mut columns = columns.clone();
            let mut indexes = indexes.to_vec();
            columns.sort_unstable();
            indexes.sort_unstable();
            columns == indexes
        })
    };
    let _ = names;
    groups(|o| (o.primary_key, o.primary_key_name.as_ref()))
        || groups(|o| (o.unique, o.unique_name.as_ref()))
}

fn validate_reference_columns(
    data_dir: &Path,
    table_name: &str,
    columns: &[String],
    child_types: &[i32],
) -> Result<Vec<String>, Error> {
    let parent = open_table(data_dir, table_name)?;
    let options = load_schema_options(data_dir, table_name, &parent)?;
    let indexes = columns
        .iter()
        .map(|name| {
            parent
                .column_index(name)
                .ok_or_else(|| Error::new(format!("referenced column `{name}` does not exist")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if !is_candidate_key(
        &options,
        &parent
            .meta
            .columns
            .iter()
            .map(|column| column.name.clone())
            .collect::<Vec<_>>(),
        &indexes,
    ) {
        return Err(Error::new(
            "referenced columns must match a PRIMARY KEY or UNIQUE constraint",
        ));
    }
    for ((index, child_type), _) in indexes.iter().zip(child_types).zip(columns) {
        if parent.meta.columns[*index].tag != *child_type {
            return Err(Error::new(
                "foreign-key columns must have the same QuestDB type",
            ));
        }
    }
    Ok(indexes
        .into_iter()
        .map(|index| parent.meta.columns[index].name.clone())
        .collect())
}

fn persist_schema_options(
    data_dir: &Path,
    table_name: &str,
    options: &[(String, SchemaOptions)],
) -> Result<(), Error> {
    if options.is_empty() {
        return Ok(());
    }
    let catalog_path = data_dir.join("db").join(SCHEMA_DEFAULTS_TABLE);
    if catalog_path.exists() {
        let catalog = open_table(data_dir, SCHEMA_DEFAULTS_TABLE)?;
        if matches!(catalog.meta.columns.len(), 3 | 5 | 6) {
            let old_rows = (0..catalog.row_count())
                .map(|row_index| {
                    catalog
                        .columns
                        .iter()
                        .map(|column| column[row_index].clone())
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            drop_table(data_dir, SCHEMA_DEFAULTS_TABLE)?;
            create_schema_catalog(data_dir)?;
            for row in old_rows {
                let expression = match &row[2] {
                    Scalar::Text(expression) if expression.starts_with("@QDBMETA1|") => {
                        expression["@QDBMETA1|".len()..].to_string()
                    }
                    Scalar::Text(expression) => expression.clone(),
                    Scalar::Null => String::new(),
                    _ => return Err(Error::new("legacy defaults catalog has invalid data")),
                };
                let not_null = match row.get(3) {
                    Some(Scalar::Boolean(value)) => *value,
                    None => false,
                    _ => return Err(Error::new("legacy defaults catalog has invalid data")),
                };
                let primary_key = match row.get(4) {
                    Some(Scalar::Boolean(value)) => *value,
                    None => false,
                    _ => return Err(Error::new("legacy defaults catalog has invalid data")),
                };
                let unique = match row.get(5) {
                    Some(Scalar::Boolean(value)) => *value,
                    None => primary_key,
                    _ => return Err(Error::new("legacy defaults catalog has invalid data")),
                };
                append_fixed_row(
                    data_dir,
                    SCHEMA_DEFAULTS_TABLE,
                    &[
                        row[0].clone(),
                        row[1].clone(),
                        Scalar::Text(format!("@QDBMETA1|{expression}")),
                        Scalar::Boolean(not_null),
                        Scalar::Boolean(primary_key),
                        Scalar::Boolean(unique),
                        Scalar::Text(String::new()),
                    ],
                )?;
            }
        } else if catalog.meta.columns.len() != 7 {
            return Err(Error::new(
                "native schema catalog has an unsupported layout",
            ));
        }
    } else {
        create_schema_catalog(data_dir)?;
    }
    for (column_name, option) in options {
        let encoded = encode_schema_options(option);
        append_fixed_row(
            data_dir,
            SCHEMA_DEFAULTS_TABLE,
            &[
                Scalar::Text(table_name.to_string()),
                Scalar::Text(column_name.clone()),
                Scalar::Text(encoded),
                Scalar::Boolean(option.not_null),
                Scalar::Boolean(option.primary_key),
                Scalar::Boolean(option.unique),
                Scalar::Text(option.reference.clone().unwrap_or_default()),
            ],
        )?;
    }
    Ok(())
}

fn create_schema_catalog(data_dir: &Path) -> Result<(), Error> {
    create_table(
        data_dir,
        SCHEMA_DEFAULTS_TABLE,
        &[
            ColumnDefinition {
                name: "table_name".into(),
                type_tag: qdb_types::TAG_STRING,
            },
            ColumnDefinition {
                name: "column_name".into(),
                type_tag: qdb_types::TAG_STRING,
            },
            ColumnDefinition {
                name: "default_expr".into(),
                type_tag: qdb_types::TAG_STRING,
            },
            ColumnDefinition {
                name: "not_null".into(),
                type_tag: qdb_types::TAG_BOOLEAN,
            },
            ColumnDefinition {
                name: "primary_key".into(),
                type_tag: qdb_types::TAG_BOOLEAN,
            },
            ColumnDefinition {
                name: "unique".into(),
                type_tag: qdb_types::TAG_BOOLEAN,
            },
            ColumnDefinition {
                name: "reference".into(),
                type_tag: qdb_types::TAG_STRING,
            },
        ],
    )
}

fn encode_schema_options(options: &SchemaOptions) -> String {
    let has_cascade_action = options.on_delete_cascade || options.on_update_cascade;
    let has_names = options.primary_key_name.is_some()
        || options.unique_name.is_some()
        || options.reference_name.is_some();
    let has_key_timing = options.primary_key_deferrable || options.unique_deferrable;
    if has_key_timing {
        let timing = |deferrable: bool, initially: bool, current: bool| {
            if !deferrable {
                ("", "", "")
            } else {
                (
                    "DEFERRABLE",
                    if initially { "DEFERRED" } else { "IMMEDIATE" },
                    if current { "DEFERRED" } else { "IMMEDIATE" },
                )
            }
        };
        let (fk_deferrability, fk_initially, fk_current) = timing(
            options.reference_deferrable,
            options.reference_initially_deferred,
            options.reference_deferred,
        );
        let (pk_deferrability, pk_initially, pk_current) = timing(
            options.primary_key_deferrable,
            options.primary_key_initially_deferred,
            options.primary_key_deferred,
        );
        let (uq_deferrability, uq_initially, uq_current) = timing(
            options.unique_deferrable,
            options.unique_initially_deferred,
            options.unique_deferred,
        );
        let fields = [
            options.default_expr.as_deref().unwrap_or(""),
            options.primary_key_name.as_deref().unwrap_or(""),
            options.unique_name.as_deref().unwrap_or(""),
            options.reference_name.as_deref().unwrap_or(""),
            if options.on_delete_cascade {
                "CASCADE"
            } else {
                ""
            },
            if options.on_update_cascade {
                "CASCADE"
            } else {
                ""
            },
            fk_deferrability,
            fk_initially,
            fk_current,
            pk_deferrability,
            pk_initially,
            pk_current,
            uq_deferrability,
            uq_initially,
            uq_current,
        ];
        let mut encoded = String::from("@QDBMETA6|");
        for field in fields {
            encoded.push_str(&field.len().to_string());
            encoded.push(':');
            encoded.push_str(field);
        }
        encoded
    } else if options.reference_deferrable
        && options.reference_deferred != options.reference_initially_deferred
    {
        let fields = [
            options.default_expr.as_deref().unwrap_or(""),
            options.primary_key_name.as_deref().unwrap_or(""),
            options.unique_name.as_deref().unwrap_or(""),
            options.reference_name.as_deref().unwrap_or(""),
            if options.on_delete_cascade {
                "CASCADE"
            } else {
                ""
            },
            if options.on_update_cascade {
                "CASCADE"
            } else {
                ""
            },
            "DEFERRABLE",
            if options.reference_initially_deferred {
                "DEFERRED"
            } else {
                "IMMEDIATE"
            },
            if options.reference_deferred {
                "DEFERRED"
            } else {
                "IMMEDIATE"
            },
        ];
        let mut encoded = String::from("@QDBMETA5|");
        for field in fields {
            encoded.push_str(&field.len().to_string());
            encoded.push(':');
            encoded.push_str(field);
        }
        encoded
    } else if options.reference_deferrable {
        let fields = [
            options.default_expr.as_deref().unwrap_or(""),
            options.primary_key_name.as_deref().unwrap_or(""),
            options.unique_name.as_deref().unwrap_or(""),
            options.reference_name.as_deref().unwrap_or(""),
            if options.on_delete_cascade {
                "CASCADE"
            } else {
                ""
            },
            if options.on_update_cascade {
                "CASCADE"
            } else {
                ""
            },
            "DEFERRABLE",
            if options.reference_initially_deferred {
                "DEFERRED"
            } else {
                "IMMEDIATE"
            },
        ];
        let mut encoded = String::from("@QDBMETA4|");
        for field in fields {
            encoded.push_str(&field.len().to_string());
            encoded.push(':');
            encoded.push_str(field);
        }
        encoded
    } else if has_cascade_action {
        let fields = [
            options.default_expr.as_deref().unwrap_or(""),
            options.primary_key_name.as_deref().unwrap_or(""),
            options.unique_name.as_deref().unwrap_or(""),
            options.reference_name.as_deref().unwrap_or(""),
            if options.on_delete_cascade {
                "CASCADE"
            } else {
                ""
            },
            if options.on_update_cascade {
                "CASCADE"
            } else {
                ""
            },
        ];
        let mut encoded = String::from("@QDBMETA3|");
        for field in fields {
            encoded.push_str(&field.len().to_string());
            encoded.push(':');
            encoded.push_str(field);
        }
        encoded
    } else if options.primary_key || has_names {
        let fields = [
            options.default_expr.as_deref().unwrap_or(""),
            options.primary_key_name.as_deref().unwrap_or(""),
            options.unique_name.as_deref().unwrap_or(""),
            options.reference_name.as_deref().unwrap_or(""),
        ];
        let mut encoded = String::from("@QDBMETA2|");
        for field in fields {
            encoded.push_str(&field.len().to_string());
            encoded.push(':');
            encoded.push_str(field);
        }
        encoded
    } else {
        format!(
            "@QDBMETA1|{}",
            options.default_expr.as_deref().unwrap_or("")
        )
    }
}

type DecodedSchemaMetadata = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
);
type ForeignKeyMembers = (Vec<(usize, String)>, bool);

fn decode_schema_options(expression: &str) -> Result<DecodedSchemaMetadata, Error> {
    if let Some(mut tail) = expression.strip_prefix("@QDBMETA6|") {
        let mut fields = Vec::with_capacity(15);
        for _ in 0..15 {
            let colon = tail
                .find(':')
                .ok_or_else(|| Error::new("native schema metadata is truncated"))?;
            let length = tail[..colon]
                .parse::<usize>()
                .map_err(|_| Error::new("native schema metadata has an invalid length"))?;
            tail = &tail[colon + 1..];
            let value = tail
                .get(..length)
                .ok_or_else(|| Error::new("native schema metadata is truncated"))?;
            fields.push(value.to_string());
            tail = &tail[length..];
        }
        if !tail.is_empty() {
            return Err(Error::new("native schema metadata has trailing bytes"));
        }
        let mut fields = fields.into_iter();
        let default = fields.next().unwrap();
        let primary_key = fields.next().unwrap();
        let unique = fields.next().unwrap();
        let reference = fields.next().unwrap();
        let on_delete = fields.next().unwrap();
        let on_update = fields.next().unwrap();
        let fk_deferrability = fields.next().unwrap();
        let fk_initially = fields.next().unwrap();
        let fk_current = fields.next().unwrap();
        let pk_deferrability = fields.next().unwrap();
        let pk_initially = fields.next().unwrap();
        let pk_current = fields.next().unwrap();
        let uq_deferrability = fields.next().unwrap();
        let uq_initially = fields.next().unwrap();
        let uq_current = fields.next().unwrap();
        let valid_timing = |kind: &str, initially: &str, current: &str| {
            if kind.is_empty() {
                initially.is_empty() && current.is_empty()
            } else {
                kind == "DEFERRABLE"
                    && matches!(initially, "DEFERRED" | "IMMEDIATE")
                    && matches!(current, "DEFERRED" | "IMMEDIATE")
            }
        };
        if (!on_delete.is_empty() && on_delete != "CASCADE")
            || (!on_update.is_empty() && on_update != "CASCADE")
            || !valid_timing(&fk_deferrability, &fk_initially, &fk_current)
            || !valid_timing(&pk_deferrability, &pk_initially, &pk_current)
            || !valid_timing(&uq_deferrability, &uq_initially, &uq_current)
        {
            return Err(Error::new("native schema metadata has invalid options"));
        }
        return Ok((
            (!default.is_empty()).then_some(default),
            (!primary_key.is_empty()).then_some(primary_key),
            (!unique.is_empty()).then_some(unique),
            (!reference.is_empty()).then_some(reference),
            on_delete == "CASCADE",
            on_update == "CASCADE",
            !fk_deferrability.is_empty(),
            fk_initially == "DEFERRED",
            fk_current == "DEFERRED",
            !pk_deferrability.is_empty(),
            pk_initially == "DEFERRED",
            pk_current == "DEFERRED",
            !uq_deferrability.is_empty(),
            uq_initially == "DEFERRED",
            uq_current == "DEFERRED",
        ));
    }
    if let Some(mut tail) = expression.strip_prefix("@QDBMETA5|") {
        let mut fields = Vec::with_capacity(9);
        for _ in 0..9 {
            let colon = tail
                .find(':')
                .ok_or_else(|| Error::new("native schema metadata is truncated"))?;
            let length = tail[..colon]
                .parse::<usize>()
                .map_err(|_| Error::new("native schema metadata has an invalid length"))?;
            tail = &tail[colon + 1..];
            let value = tail
                .get(..length)
                .ok_or_else(|| Error::new("native schema metadata is truncated"))?;
            fields.push(value.to_string());
            tail = &tail[length..];
        }
        if !tail.is_empty() {
            return Err(Error::new("native schema metadata has trailing bytes"));
        }
        let mut fields = fields.into_iter();
        let default = fields.next().unwrap();
        let primary_key = fields.next().unwrap();
        let unique = fields.next().unwrap();
        let reference = fields.next().unwrap();
        let on_delete = fields.next().unwrap();
        let on_update = fields.next().unwrap();
        let deferrability = fields.next().unwrap();
        let initially = fields.next().unwrap();
        let current = fields.next().unwrap();
        if (!on_delete.is_empty() && on_delete != "CASCADE")
            || (!on_update.is_empty() && on_update != "CASCADE")
            || deferrability != "DEFERRABLE"
            || !matches!(initially.as_str(), "DEFERRED" | "IMMEDIATE")
            || !matches!(current.as_str(), "DEFERRED" | "IMMEDIATE")
        {
            return Err(Error::new("native schema metadata has invalid options"));
        }
        return Ok((
            (!default.is_empty()).then_some(default),
            (!primary_key.is_empty()).then_some(primary_key),
            (!unique.is_empty()).then_some(unique),
            (!reference.is_empty()).then_some(reference),
            on_delete == "CASCADE",
            on_update == "CASCADE",
            true,
            initially == "DEFERRED",
            current == "DEFERRED",
            false,
            false,
            false,
            false,
            false,
            false,
        ));
    }
    if let Some(mut tail) = expression.strip_prefix("@QDBMETA4|") {
        let mut fields = Vec::with_capacity(8);
        for _ in 0..8 {
            let colon = tail
                .find(':')
                .ok_or_else(|| Error::new("native schema metadata is truncated"))?;
            let length = tail[..colon]
                .parse::<usize>()
                .map_err(|_| Error::new("native schema metadata has an invalid length"))?;
            tail = &tail[colon + 1..];
            let value = tail
                .get(..length)
                .ok_or_else(|| Error::new("native schema metadata is truncated"))?;
            fields.push(value.to_string());
            tail = &tail[length..];
        }
        if !tail.is_empty() {
            return Err(Error::new("native schema metadata has trailing bytes"));
        }
        let mut fields = fields.into_iter();
        let default = fields.next().unwrap();
        let primary_key = fields.next().unwrap();
        let unique = fields.next().unwrap();
        let reference = fields.next().unwrap();
        let on_delete = fields.next().unwrap();
        let on_update = fields.next().unwrap();
        let deferrability = fields.next().unwrap();
        let initially = fields.next().unwrap();
        if (!on_delete.is_empty() && on_delete != "CASCADE")
            || (!on_update.is_empty() && on_update != "CASCADE")
            || deferrability != "DEFERRABLE"
            || !matches!(initially.as_str(), "DEFERRED" | "IMMEDIATE")
        {
            return Err(Error::new("native schema metadata has invalid options"));
        }
        return Ok((
            (!default.is_empty()).then_some(default),
            (!primary_key.is_empty()).then_some(primary_key),
            (!unique.is_empty()).then_some(unique),
            (!reference.is_empty()).then_some(reference),
            on_delete == "CASCADE",
            on_update == "CASCADE",
            true,
            initially == "DEFERRED",
            initially == "DEFERRED",
            false,
            false,
            false,
            false,
            false,
            false,
        ));
    }
    if let Some(mut tail) = expression
        .strip_prefix("@QDBMETA3|")
        .or_else(|| expression.strip_prefix("@QDBMETA2|"))
    {
        let is_v3 = expression.starts_with("@QDBMETA3|");
        let mut fields = Vec::with_capacity(if is_v3 { 6 } else { 4 });
        for _ in 0..if is_v3 { 6 } else { 4 } {
            let colon = tail
                .find(':')
                .ok_or_else(|| Error::new("native schema metadata is truncated"))?;
            let length = tail[..colon]
                .parse::<usize>()
                .map_err(|_| Error::new("native schema metadata has an invalid length"))?;
            tail = &tail[colon + 1..];
            let value = tail
                .get(..length)
                .ok_or_else(|| Error::new("native schema metadata is truncated"))?;
            fields.push(value.to_string());
            tail = &tail[length..];
        }
        if !tail.is_empty() {
            return Err(Error::new("native schema metadata has trailing bytes"));
        }
        let mut fields = fields.into_iter();
        let default = fields.next().unwrap();
        let primary_key = fields.next().unwrap();
        let unique = fields.next().unwrap();
        let reference = fields.next().unwrap();
        let on_delete = fields.next().unwrap_or_default();
        let on_update = fields.next().unwrap_or_default();
        if !on_delete.is_empty() && on_delete != "CASCADE"
            || !on_update.is_empty() && on_update != "CASCADE"
        {
            return Err(Error::new(
                "native schema metadata has an invalid FK action",
            ));
        }
        return Ok((
            (!default.is_empty()).then_some(default),
            (!primary_key.is_empty()).then_some(primary_key),
            (!unique.is_empty()).then_some(unique),
            (!reference.is_empty()).then_some(reference),
            on_delete == "CASCADE",
            on_update == "CASCADE",
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
        ));
    }
    if let Some(value) = expression.strip_prefix("@QDBMETA1|") {
        return Ok((
            (!value.is_empty()).then(|| value.to_string()),
            None,
            None,
            None,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
        ));
    }
    Ok((
        Some(expression.to_string()),
        None,
        None,
        None,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
    ))
}

fn load_schema_options(
    data_dir: &Path,
    target_name: &str,
    target: &Table,
) -> Result<Vec<SchemaOptions>, Error> {
    let catalog_path = data_dir.join("db").join(SCHEMA_DEFAULTS_TABLE);
    if !catalog_path.exists() {
        return Ok(vec![SchemaOptions::default(); target.meta.columns.len()]);
    }
    let table = open_table(data_dir, SCHEMA_DEFAULTS_TABLE)?;
    let mut options = vec![SchemaOptions::default(); target.meta.columns.len()];
    let Some(table_name_index) = table.column_index("table_name") else {
        return Err(Error::new("native defaults table is missing table_name"));
    };
    let Some(column_name_index) = table.column_index("column_name") else {
        return Err(Error::new("native defaults table is missing column_name"));
    };
    let Some(expression_index) = table.column_index("default_expr") else {
        return Err(Error::new("native defaults table is missing default_expr"));
    };
    let not_null_index = table.column_index("not_null");
    let primary_key_index = table.column_index("primary_key");
    let unique_index = table.column_index("unique");
    let reference_index = table.column_index("reference");
    if not_null_index.is_some() != primary_key_index.is_some()
        || not_null_index.is_some() != unique_index.is_some()
    {
        return Err(Error::new("native schema catalog has an invalid layout"));
    }
    for row_index in 0..table.row_count() {
        if table.columns[table_name_index][row_index] != Scalar::Text(target_name.to_string()) {
            continue;
        }
        let column_name = match &table.columns[column_name_index][row_index] {
            Scalar::Text(name) => name,
            _ => {
                return Err(Error::new(
                    "native defaults table has an invalid column_name",
                ))
            }
        };
        let (
            expression,
            primary_key_name,
            unique_name,
            reference_name,
            on_delete_cascade,
            on_update_cascade,
            reference_deferrable,
            reference_initially_deferred,
            reference_deferred,
            primary_key_deferrable,
            primary_key_initially_deferred,
            primary_key_deferred,
            unique_deferrable,
            unique_initially_deferred,
            unique_deferred,
        ) = match &table.columns[expression_index][row_index] {
            Scalar::Text(expression) => decode_schema_options(expression)?,
            _ => {
                return Err(Error::new(
                    "native defaults table has an invalid default_expr",
                ))
            }
        };
        let index = target
            .column_index(column_name)
            .ok_or_else(|| Error::new("native defaults table references a missing column"))?;
        let not_null = match not_null_index.map(|index| &table.columns[index][row_index]) {
            Some(Scalar::Boolean(value)) => *value,
            Some(_) => {
                return Err(Error::new(
                    "native defaults table has an invalid not_null flag",
                ))
            }
            None => false,
        };
        let primary_key = match primary_key_index.map(|index| &table.columns[index][row_index]) {
            Some(Scalar::Boolean(value)) => *value,
            Some(_) => {
                return Err(Error::new(
                    "native defaults table has an invalid primary_key flag",
                ))
            }
            None => false,
        };
        let unique = match unique_index.map(|index| &table.columns[index][row_index]) {
            Some(Scalar::Boolean(value)) => *value,
            Some(_) => {
                return Err(Error::new(
                    "native defaults table has an invalid unique flag",
                ))
            }
            None => false,
        };
        let reference = match reference_index.map(|index| &table.columns[index][row_index]) {
            Some(Scalar::Text(value)) if !value.is_empty() => Some(value.clone()),
            Some(Scalar::Text(_)) | None => None,
            Some(_) => return Err(Error::new("native defaults table has an invalid reference")),
        };
        options[index] = SchemaOptions {
            default_expr: expression,
            not_null,
            primary_key,
            primary_key_name,
            primary_key_deferrable,
            primary_key_initially_deferred,
            primary_key_deferred,
            unique,
            unique_name,
            unique_deferrable,
            unique_initially_deferred,
            unique_deferred,
            reference,
            reference_name,
            on_delete_cascade,
            on_update_cascade,
            reference_deferrable,
            reference_initially_deferred,
            reference_deferred,
        };
        if options[index].primary_key && options[index].primary_key_name.is_none() {
            options[index].primary_key_name = Some(format!("{target_name}_pkey"));
        }
        if options[index].unique
            && !options[index].primary_key
            && options[index].unique_name.is_none()
        {
            options[index].unique_name = Some(format!("{target_name}_{column_name}_key"));
        }
        if options[index].reference.is_some() && options[index].reference_name.is_none() {
            options[index].reference_name = Some(format!("{target_name}_{column_name}_fkey"));
        }
    }
    Ok(options)
}

fn execute_alter_drop_constraint(
    data_dir: &Path,
    table_name: &str,
    definition: &str,
) -> Result<QueryResult, Error> {
    let lower = definition.to_ascii_lowercase();
    let mut at = skip_keyword(&lower, 0, "drop")?;
    at = skip_space(definition, at);
    if lower[at..].starts_with("constraint")
        && lower[at + "constraint".len()..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    {
        at += "constraint".len();
    } else {
        return Err(Error::new("ALTER TABLE DROP requires CONSTRAINT"));
    }
    at = skip_space(definition, at);
    let if_exists = lower[at..].starts_with("if exists");
    if if_exists {
        at += "if exists".len();
    }
    at = skip_space(definition, at);
    let (name, end) = read_identifier(definition, at)?;
    if !definition[end..].trim().is_empty() {
        return Err(Error::new("unsupported ALTER TABLE DROP CONSTRAINT clause"));
    }
    let name = name.to_ascii_lowercase();
    let table = open_table(data_dir, table_name)?;
    let mut options = load_schema_options(data_dir, table_name, &table)?;
    let found = options.iter().enumerate().find_map(|(index, option)| {
        if option.primary_key_name.as_deref() == Some(&name) {
            Some((index, "primary key"))
        } else if option.unique_name.as_deref() == Some(&name) {
            Some((index, "unique"))
        } else if option.reference_name.as_deref() == Some(&name) {
            Some((index, "foreign key"))
        } else {
            None
        }
    });
    let Some((_, kind)) = found else {
        if if_exists {
            return Ok(empty_result());
        }
        return Err(Error::new(format!(
            "constraint `{name}` does not exist on table `{table_name}`"
        )));
    };
    let indexes = options
        .iter()
        .enumerate()
        .filter_map(|(index, option)| {
            let matches = match kind {
                "primary key" => option.primary_key_name.as_deref() == Some(&name),
                "unique" => option.unique_name.as_deref() == Some(&name),
                _ => option.reference_name.as_deref() == Some(&name),
            };
            matches.then_some(index)
        })
        .collect::<Vec<_>>();
    if kind != "foreign key" {
        for index in &indexes {
            let last_candidate = if kind == "primary key" {
                options[*index].unique_name.is_none()
            } else {
                !options[*index].primary_key
            };
            if last_candidate {
                ensure_no_foreign_keys_to_column(
                    data_dir,
                    table_name,
                    &table.meta.columns[*index].name,
                )?;
            }
        }
    }
    for column_index in indexes {
        match kind {
            "primary key" => {
                options[column_index].primary_key = false;
                options[column_index].primary_key_name = None;
                options[column_index].primary_key_deferrable = false;
                options[column_index].primary_key_initially_deferred = false;
                options[column_index].primary_key_deferred = false;
                options[column_index].unique = options[column_index].unique_name.is_some();
            }
            "unique" => {
                options[column_index].unique_name = None;
                options[column_index].unique_deferrable = false;
                options[column_index].unique_initially_deferred = false;
                options[column_index].unique_deferred = false;
                options[column_index].unique = options[column_index].primary_key;
            }
            "foreign key" => {
                options[column_index].reference = None;
                options[column_index].reference_name = None;
                options[column_index].on_delete_cascade = false;
                options[column_index].on_update_cascade = false;
            }
            _ => unreachable!(),
        }
    }

    let metadata = table
        .meta
        .columns
        .iter()
        .zip(&options)
        .filter(|(_, option)| !option.is_empty())
        .map(|(column, option)| (column.name.clone(), option.clone()))
        .collect::<Vec<_>>();
    let staging_root = create_staging_database(data_dir)?;
    let staged_result = if data_dir.join("db").join(SCHEMA_DEFAULTS_TABLE).exists() {
        let staged_catalog = staging_root.join("db").join(SCHEMA_DEFAULTS_TABLE);
        if staged_catalog.exists() {
            persist_schema_options(&staging_root, table_name, &metadata)
                .and_then(|()| replace_schema_catalog_options(&staging_root, table_name, &metadata))
        } else {
            Err(Error::new(
                "native schema catalog disappeared from transaction snapshot",
            ))
        }
    } else if metadata.is_empty() {
        Ok(())
    } else {
        persist_schema_options(&staging_root, table_name, &metadata)
            .and_then(|()| replace_schema_catalog_options(&staging_root, table_name, &metadata))
    };
    if let Err(error) = staged_result {
        let _ = fs::remove_dir_all(&staging_root);
        return Err(error);
    }
    publish_staged_database(data_dir, &staging_root)?;
    Ok(empty_result())
}

fn ensure_no_foreign_keys_to_column(
    data_dir: &Path,
    target_table: &str,
    target_column: &str,
) -> Result<(), Error> {
    let catalog_path = data_dir.join("db").join(SCHEMA_DEFAULTS_TABLE);
    if !catalog_path.exists() {
        return Ok(());
    }
    let catalog = open_table(data_dir, SCHEMA_DEFAULTS_TABLE)?;
    let Some(reference_index) = catalog.column_index("reference") else {
        return Ok(());
    };
    let target = format!("{target_table}.{target_column}");
    if catalog.columns[reference_index]
        .iter()
        .any(|value| matches!(value, Scalar::Text(reference) if reference == &target))
    {
        return Err(Error::new(format!(
            "cannot drop the last UNIQUE/PRIMARY KEY constraint on `{target}` while foreign keys reference it"
        )));
    }
    Ok(())
}

fn execute_drop(data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
    let lower = sql.to_ascii_lowercase();
    let mut at = skip_keyword(&lower, 0, "drop")?;
    at = skip_keyword(&lower, at, "table")?;
    let if_exists = lower[at..].starts_with("if exists");
    if if_exists {
        at = skip_space(sql, at + "if exists".len());
    }
    let (name, end) = read_identifier(sql, at)?;
    if !sql[end..].trim().is_empty() {
        return Err(Error::new("unsupported DROP TABLE clause"));
    }
    let table_name = name.to_ascii_lowercase();
    if table_name == SCHEMA_DEFAULTS_TABLE {
        return Err(Error::new("cannot drop the native schema defaults table"));
    }
    if if_exists && open_table(data_dir, &table_name).is_err() {
        return Ok(empty_result());
    }
    let table = open_table(data_dir, &table_name)?;
    ensure_no_foreign_key_targets(data_dir, &table_name)?;
    let has_defaults = load_schema_options(data_dir, &table_name, &table)?
        .iter()
        .any(|option| !option.is_empty());
    if has_defaults {
        let staging_root = create_staging_database(data_dir)?;
        let staged_result = drop_table(&staging_root, &table_name)
            .and_then(|()| remove_schema_defaults(&staging_root, &table_name));
        if let Err(error) = staged_result {
            let _ = fs::remove_dir_all(&staging_root);
            return Err(error);
        }
        publish_staged_database(data_dir, &staging_root)?;
    } else {
        drop_table(data_dir, &table_name)?;
    }
    Ok(empty_result())
}

fn ensure_no_foreign_key_targets(data_dir: &Path, target_table: &str) -> Result<(), Error> {
    let catalog_path = data_dir.join("db").join(SCHEMA_DEFAULTS_TABLE);
    if !catalog_path.exists() {
        return Ok(());
    }
    let catalog = open_table(data_dir, SCHEMA_DEFAULTS_TABLE)?;
    let Some(reference_index) = catalog.column_index("reference") else {
        return Ok(());
    };
    let prefix = format!("{target_table}.");
    if catalog.columns[reference_index]
        .iter()
        .any(|value| matches!(value, Scalar::Text(reference) if reference.starts_with(&prefix)))
    {
        return Err(Error::new(format!(
            "cannot drop table `{target_table}` while foreign keys reference it"
        )));
    }
    Ok(())
}

fn validate_no_references_to_deleted_rows(
    data_dir: &Path,
    target_table: &str,
    parent: &Table,
    deleted_rows: &[Vec<Scalar>],
    remaining_parent_rows: &[Vec<Scalar>],
) -> Result<(), Error> {
    let catalog_path = data_dir.join("db").join(SCHEMA_DEFAULTS_TABLE);
    if !catalog_path.exists() {
        return Ok(());
    }
    let catalog = open_table(data_dir, SCHEMA_DEFAULTS_TABLE)?;
    let table_index = catalog
        .column_index("table_name")
        .ok_or_else(|| Error::new("native defaults table is missing table_name"))?;
    let column_index = catalog
        .column_index("column_name")
        .ok_or_else(|| Error::new("native defaults table is missing column_name"))?;
    let Some(reference_index) = catalog.column_index("reference") else {
        return Ok(());
    };
    let Some(expression_index) = catalog.column_index("default_expr") else {
        return Ok(());
    };
    for row_index in 0..catalog.row_count() {
        let Scalar::Text(reference) = &catalog.columns[reference_index][row_index] else {
            continue;
        };
        let Some((referenced_table, referenced_column)) = reference.split_once('.') else {
            continue;
        };
        if referenced_table != target_table {
            continue;
        }
        let Scalar::Text(metadata) = &catalog.columns[expression_index][row_index] else {
            continue;
        };
        let (_, _, _, _, _, _, deferrable, _, deferred, ..) = decode_schema_options(metadata)?;
        if deferrable && deferred {
            continue;
        }
        let Scalar::Text(child_table_name) = &catalog.columns[table_index][row_index] else {
            continue;
        };
        let Scalar::Text(child_column_name) = &catalog.columns[column_index][row_index] else {
            continue;
        };
        let parent_column_index = parent
            .column_index(referenced_column)
            .ok_or_else(|| Error::new("foreign-key target column does not exist"))?;
        let child_table = open_table(data_dir, child_table_name)?;
        let child_column_index = child_table
            .column_index(child_column_name)
            .ok_or_else(|| Error::new("foreign-key column does not exist"))?;
        let child_rows = if child_table_name == target_table {
            remaining_parent_rows.to_vec()
        } else {
            (0..child_table.row_count())
                .map(|index| {
                    child_table
                        .columns
                        .iter()
                        .map(|values| values[index].clone())
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        for deleted in deleted_rows {
            let value = &deleted[parent_column_index];
            let key_still_exists = remaining_parent_rows
                .iter()
                .any(|row| scalar_equal(value, &row[parent_column_index]));
            if !value.is_null()
                && !key_still_exists
                && child_rows.iter().any(|row| {
                    !row[child_column_index].is_null()
                        && scalar_equal(value, &row[child_column_index])
                })
            {
                return Err(Error::new(format!(
                    "cannot delete `{target_table}` row referenced by `{child_table_name}`"
                )));
            }
        }
    }
    Ok(())
}

fn remove_schema_defaults(data_dir: &Path, table_name: &str) -> Result<(), Error> {
    if !data_dir.join("db").join(SCHEMA_DEFAULTS_TABLE).exists() {
        return Ok(());
    }
    let table = open_table(data_dir, SCHEMA_DEFAULTS_TABLE)?;
    let table_name_index = table
        .column_index("table_name")
        .ok_or_else(|| Error::new("native defaults table is missing table_name"))?;
    let rows = (0..table.row_count())
        .filter_map(|row_index| {
            let is_target =
                table.columns[table_name_index][row_index] == Scalar::Text(table_name.to_string());
            (!is_target).then(|| {
                table
                    .columns
                    .iter()
                    .map(|column| column[row_index].clone())
                    .collect::<Vec<_>>()
            })
        })
        .collect::<Vec<_>>();
    if rows.len() != table.row_count() {
        replace_table_rows(data_dir, SCHEMA_DEFAULTS_TABLE, &rows)?;
    }
    Ok(())
}

fn postgres_type_tag(name: &str) -> Result<i32, Error> {
    match name {
        "bigserial" | "bigint" | "int8" => Ok(qdb_types::TAG_LONG),
        "serial" | "integer" | "int" | "int4" => Ok(qdb_types::TAG_INT),
        "smallserial" | "smallint" | "int2" => Ok(qdb_types::TAG_SHORT),
        "boolean" | "bool" => Ok(qdb_types::TAG_BOOLEAN),
        "text" | "varchar" | "character" | "char" | "string" => Ok(qdb_types::TAG_STRING),
        "timestamp" | "timestamptz" => Ok(qdb_types::TAG_TIMESTAMP),
        "date" => Ok(qdb_types::TAG_DATE),
        "double" | "float8" | "numeric" | "decimal" => Ok(qdb_types::TAG_DOUBLE),
        "real" | "float" | "float4" => Ok(qdb_types::TAG_FLOAT),
        other => Err(Error::new(format!(
            "unsupported PostgreSQL column type `{other}`"
        ))),
    }
}

fn execute_insert_at(
    data_dir: &Path,
    sql: &str,
    transaction_timestamp: Option<i64>,
) -> Result<QueryResult, Error> {
    let parsed = parse_insert(sql)?;
    let table_name = parsed.table_name;
    let columns = parsed.columns;
    let values_sql = parsed.values;
    let returning = parsed.returning;
    let table = open_table(data_dir, &table_name)?;
    let options = load_schema_options(data_dir, &table_name, &table)?;
    let supplied_columns = match columns {
        Some(columns) => columns,
        None if values_sql.is_some() => table
            .meta
            .columns
            .iter()
            .map(|column| column.name.clone())
            .collect(),
        None => Vec::new(),
    };
    let value_rows = values_sql.unwrap_or_else(|| vec![""]);
    let mut next_id = table
        .meta
        .columns
        .iter()
        .enumerate()
        .find(|(_, column)| {
            column.name.eq_ignore_ascii_case("id") && column.tag == qdb_types::TAG_LONG
        })
        .map(|(index, _)| {
            let row_high_water = table.columns[index]
                .iter()
                .filter_map(|value| match value {
                    Scalar::Long(value) => Some(*value),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            if table.row_count() == 0 {
                row_high_water.max(table.txn.txn)
            } else {
                row_high_water
            }
        });
    let mut inserted_rows = Vec::with_capacity(value_rows.len());
    for values in value_rows {
        let supplied_values = if values.is_empty() {
            Vec::new()
        } else {
            split_top_level(values, b',')?
        };
        if supplied_columns.len() != supplied_values.len() {
            return Err(Error::new(format!(
                "INSERT has {} target columns but {} values",
                supplied_columns.len(),
                supplied_values.len()
            )));
        }
        let mut row = vec![Scalar::Null; table.meta.columns.len()];
        let mut provided = vec![false; table.meta.columns.len()];
        for (name, raw_value) in supplied_columns.iter().zip(supplied_values) {
            let index = table.column_index(name).ok_or_else(|| {
                Error::new(format!("column `{name}` does not exist in `{table_name}`"))
            })?;
            if raw_value.trim().eq_ignore_ascii_case("default") {
                continue;
            }
            let value = parse_literal_at(raw_value, transaction_timestamp)?;
            row[index] = coerce_value(value, table.meta.columns[index].tag, name)?;
            provided[index] = true;
        }
        for (index, option) in options.iter().enumerate() {
            if !provided[index] {
                if let Some(expression) = &option.default_expr {
                    row[index] = coerce_value(
                        parse_literal_at(expression, transaction_timestamp)?,
                        table.meta.columns[index].tag,
                        &table.meta.columns[index].name,
                    )?;
                    provided[index] = true;
                }
            }
        }
        supply_native_defaults(&table, &mut row, &mut provided, &mut next_id)?;
        inserted_rows.push(row);
    }
    let mut resulting_rows = (0..table.row_count())
        .map(|row_index| {
            table
                .columns
                .iter()
                .map(|column| column[row_index].clone())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    resulting_rows.extend(inserted_rows.iter().cloned());
    validate_schema_rows(data_dir, &table_name, &table, &options, &resulting_rows)?;
    if inserted_rows.len() > 1 {
        if table.meta.timestamp_index != -1 {
            return Err(Error::new(
                "multi-row INSERT currently requires no designated timestamp",
            ));
        }
        replace_table_rows(data_dir, &table_name, &resulting_rows)?;
    } else if let Some(row) = inserted_rows.first() {
        append_fixed_row(data_dir, &table_name, row)?;
    }
    let written = open_table(data_dir, &table_name)?;
    match returning {
        Some(columns) => project_returning_rows(&written, &inserted_rows, &columns),
        None => Ok(QueryResult {
            rows: vec![Vec::new(); inserted_rows.len()],
            ..empty_result()
        }),
    }
}

fn describe_insert(data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
    let parsed = parse_insert(sql)?;
    let table_name = parsed.table_name;
    let returning = parsed.returning;
    let Some(columns) = returning else {
        return Ok(empty_result());
    };
    let table = open_table(data_dir, &table_name)?;
    let indexes = returning_indexes(&table, &columns)?;
    Ok(QueryResult {
        columns: indexes
            .iter()
            .map(|index| table.meta.columns[*index].name.clone())
            .collect(),
        column_types: indexes
            .iter()
            .map(|index| table.meta.columns[*index].tag)
            .collect(),
        timestamp_index: -1,
        rows: Vec::new(),
    })
}

fn describe_returning(
    data_dir: &Path,
    table_name: &str,
    returning: Option<&[String]>,
) -> Result<QueryResult, Error> {
    let Some(columns) = returning else {
        return Ok(empty_result());
    };
    let table = open_table(data_dir, table_name)?;
    let indexes = returning_indexes(&table, columns)?;
    Ok(QueryResult {
        columns: indexes
            .iter()
            .map(|index| table.meta.columns[*index].name.clone())
            .collect(),
        column_types: indexes
            .iter()
            .map(|index| table.meta.columns[*index].tag)
            .collect(),
        timestamp_index: -1,
        rows: Vec::new(),
    })
}

struct ParsedMutation {
    table_name: String,
    assignments: Vec<(String, Scalar)>,
    predicate: String,
    returning: Option<Vec<String>>,
    delete: bool,
}

struct CascadeChange {
    before: Vec<Scalar>,
    after: Option<Vec<Scalar>>,
}

#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum CascadeValueKey {
    TransactionRowId(u64),
    PredicateColumn(String),
    PredicateCompositePoint(Vec<(String, CascadeValueKey)>),
    PredicateCompositeIntegerRange {
        prefix: Vec<(String, CascadeValueKey)>,
        column: String,
        lower: Option<(i128, bool)>,
        upper: Option<(i128, bool)>,
    },
    PredicateMultiColumnIntegerRange(Vec<PredicateIntegerBounds>),
    PredicateMultiColumnTextRange(Vec<(String, PredicateTextRangeBounds)>),
    PredicateMultiColumnMixedRange(Vec<(String, PredicateColumnRange)>),
    PredicateRow(Vec<(String, CascadeValueKey)>),
    PredicateIntegerRange {
        column: String,
        lower: Option<(i128, bool)>,
        upper: Option<(i128, bool)>,
    },
    PredicateRealRange {
        column: String,
        lower: Option<(u64, bool)>,
        upper: Option<(u64, bool)>,
    },
    PredicateTextPrefix {
        column: String,
        prefix: String,
    },
    PredicateTextRange {
        column: String,
        lower: Option<(String, bool)>,
        upper: Option<(String, bool)>,
    },
    UniqueIndex(String),
    UniqueIntegerRange {
        index_name: String,
        prefix: Vec<CascadeValueKey>,
        suffix_len: usize,
        lower: Option<(i128, bool)>,
        upper: Option<(i128, bool)>,
    },
    IntegerRange {
        lower: Option<(i128, bool)>,
        upper: Option<(i128, bool)>,
    },
    CompositePrefixRange {
        prefix: Vec<CascadeValueKey>,
        suffix_len: usize,
        lower: Option<(i128, bool)>,
        upper: Option<(i128, bool)>,
    },
    Null,
    Boolean(bool),
    Byte(i8),
    Short(i16),
    Char(u16),
    Int(i32),
    Long(i64),
    Float(u32),
    Double(u64),
    Date(i64),
    Timestamp(i64),
    Text(String),
}

impl From<&Scalar> for CascadeValueKey {
    fn from(value: &Scalar) -> Self {
        match value {
            Scalar::Null => Self::Null,
            Scalar::Boolean(value) => Self::Boolean(*value),
            Scalar::Byte(value) => Self::Byte(*value),
            Scalar::Short(value) => Self::Short(*value),
            Scalar::Char(value) => Self::Char(*value),
            Scalar::Int(value) => Self::Int(*value),
            Scalar::Long(value) => Self::Long(*value),
            Scalar::Float(value) => Self::Float(value.to_bits()),
            Scalar::Double(value) => Self::Double(value.to_bits()),
            Scalar::Date(value) => Self::Date(*value),
            Scalar::Timestamp(value) => Self::Timestamp(*value),
            Scalar::Text(value) => Self::Text(value.clone()),
        }
    }
}

#[derive(Eq, Hash, PartialEq)]
struct CascadeTransitionKey {
    parent_table: String,
    parent_columns: Vec<String>,
    child_table: String,
    child_columns: Vec<String>,
    old_values: Vec<CascadeValueKey>,
    new_values: Option<Vec<CascadeValueKey>>,
}

struct IncomingForeignKey {
    child_table: String,
    child_columns: Vec<String>,
    parent_columns: Vec<String>,
    on_delete_cascade: bool,
    on_update_cascade: bool,
}

#[derive(Clone, Copy)]
enum ConstraintTiming {
    Immediate,
    Deferred,
}

struct ParsedSetConstraints {
    targets: Option<Vec<String>>,
    timing: ConstraintTiming,
}

struct WorkingTable {
    table: Table,
    options: Vec<SchemaOptions>,
    rows: Vec<Vec<Scalar>>,
}

fn parse_mutation(sql: &str) -> Result<ParsedMutation, Error> {
    parse_mutation_at(sql, None)
}

fn parse_mutation_at(
    sql: &str,
    transaction_timestamp: Option<i64>,
) -> Result<ParsedMutation, Error> {
    let trimmed = sql.trim().trim_end_matches(';').trim();
    let lower = trimmed.to_ascii_lowercase();
    let delete = lower.starts_with("delete from ");
    let update = lower.starts_with("update ");
    if !delete && !update {
        return Err(Error::new("expected UPDATE or DELETE"));
    }
    let mut at = if delete {
        "delete from ".len()
    } else {
        "update ".len()
    };
    let (table_name, end) = read_identifier(trimmed, at)?;
    at = skip_space(trimmed, end);
    let mut assignments = Vec::new();
    if update {
        at = skip_keyword(&lower, at, "set")?;
    }
    let where_at = find_keyword_outside(trimmed, at, "where");
    let returning_at = find_keyword_outside(trimmed, at, "returning");
    if delete && where_at.is_none() && returning_at.is_none() && !trimmed[at..].trim().is_empty() {
        return Err(Error::new("unsupported DELETE clause"));
    }
    if update {
        let assignments_end = [where_at, returning_at]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(trimmed.len());
        for assignment in split_top_level(&trimmed[at..assignments_end], b',')? {
            let equal = assignment
                .find('=')
                .ok_or_else(|| Error::new("invalid UPDATE assignment"))?;
            let (name, _) = read_identifier(assignment, 0)?;
            assignments.push((
                name.to_ascii_lowercase(),
                parse_literal_at(assignment[equal + 1..].trim(), transaction_timestamp)?,
            ));
        }
        if assignments.is_empty() {
            return Err(Error::new("UPDATE requires at least one assignment"));
        }
    }
    let predicate = if let Some(where_at) = where_at {
        let predicate_start = skip_space(trimmed, where_at + "where".len());
        let predicate_end = returning_at.unwrap_or(trimmed.len());
        trimmed[predicate_start..predicate_end].trim().to_string()
    } else {
        String::new()
    };
    let returning = if let Some(pos) = returning_at {
        let cols = split_top_level(&trimmed[pos + "returning".len()..], b',')?
            .into_iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .collect::<Vec<_>>();
        Some(cols)
    } else {
        None
    };
    if predicate.contains(';') {
        return Err(Error::new("CRUD mutation requires one statement"));
    }
    Ok(ParsedMutation {
        table_name: table_name.to_ascii_lowercase(),
        assignments,
        predicate,
        returning,
        delete,
    })
}

fn find_keyword_outside(input: &str, start: usize, keyword: &str) -> Option<usize> {
    let bytes = input.as_bytes();
    let keyword = keyword.as_bytes();
    let mut index = start;
    let mut in_string = false;
    let mut in_identifier = false;
    let mut depth = 0_i32;
    while index < bytes.len() {
        if in_string {
            if bytes[index] == b'\'' {
                if bytes.get(index + 1) == Some(&b'\'') {
                    index += 2;
                    continue;
                }
                in_string = false;
            }
            index += 1;
            continue;
        }
        if in_identifier {
            if bytes[index] == b'"' {
                if bytes.get(index + 1) == Some(&b'"') {
                    index += 2;
                    continue;
                }
                in_identifier = false;
            }
            index += 1;
            continue;
        }
        match bytes[index] {
            b'\'' => in_string = true,
            b'"' => in_identifier = true,
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        if depth == 0
            && index + keyword.len() <= bytes.len()
            && bytes[index..index + keyword.len()].eq_ignore_ascii_case(keyword)
            && (index == 0 || !is_identifier_byte(bytes[index - 1]))
            && (index + keyword.len() == bytes.len()
                || !is_identifier_byte(bytes[index + keyword.len()]))
        {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn execute_mutation_at(
    data_dir: &Path,
    sql: &str,
    transaction_timestamp: Option<i64>,
) -> Result<QueryResult, Error> {
    let parsed = parse_mutation_at(sql, transaction_timestamp)?;
    let cascade_mode = has_incoming_cascade(data_dir, &parsed.table_name)?;
    if cascade_mode {
        if is_transaction_staging_root(data_dir) {
            // The enclosing snapshot is already isolated and will be discarded on error/rollback.
            return execute_mutation_parsed(data_dir, &parsed, true);
        }
        let staging_root = create_staging_database(data_dir)?;
        let result = execute_mutation_parsed(&staging_root, &parsed, true);
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                let _ = fs::remove_dir_all(&staging_root);
                return Err(error);
            }
        };
        publish_staged_database(data_dir, &staging_root)?;
        return Ok(result);
    }
    execute_mutation_parsed(data_dir, &parsed, false)
}

fn is_transaction_staging_root(data_dir: &Path) -> bool {
    data_dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(".qdb-rust-txn-stage-"))
}

fn has_incoming_cascade(data_dir: &Path, target_table: &str) -> Result<bool, Error> {
    Ok(incoming_foreign_keys(data_dir, target_table)?
        .iter()
        .any(|foreign_key| foreign_key.on_delete_cascade || foreign_key.on_update_cascade))
}

fn incoming_foreign_keys(
    data_dir: &Path,
    target_table: &str,
) -> Result<Vec<IncomingForeignKey>, Error> {
    if !data_dir.join("db").join(SCHEMA_DEFAULTS_TABLE).exists() {
        return Ok(Vec::new());
    }
    let catalog = open_table(data_dir, SCHEMA_DEFAULTS_TABLE)?;
    let table_index = catalog
        .column_index("table_name")
        .ok_or_else(|| Error::new("native schema catalog is missing table_name"))?;
    let column_index = catalog
        .column_index("column_name")
        .ok_or_else(|| Error::new("native schema catalog is missing column_name"))?;
    let expression_index = catalog
        .column_index("default_expr")
        .ok_or_else(|| Error::new("native schema catalog is missing default_expr"))?;
    let Some(reference_index) = catalog.column_index("reference") else {
        return Ok(Vec::new());
    };
    let prefix = format!("{target_table}.");
    let mut grouped: HashMap<(String, String), IncomingForeignKey> = HashMap::new();
    for row_index in 0..catalog.row_count() {
        let Scalar::Text(reference) = &catalog.columns[reference_index][row_index] else {
            continue;
        };
        let Some(parent_column) = reference.strip_prefix(&prefix) else {
            continue;
        };
        let Scalar::Text(child_table) = &catalog.columns[table_index][row_index] else {
            return Err(Error::new(
                "native schema catalog has an invalid table_name",
            ));
        };
        let Scalar::Text(child_column) = &catalog.columns[column_index][row_index] else {
            return Err(Error::new(
                "native schema catalog has an invalid column_name",
            ));
        };
        let Scalar::Text(metadata) = &catalog.columns[expression_index][row_index] else {
            return Err(Error::new(
                "native schema catalog has an invalid default_expr",
            ));
        };
        let (_, _, _, name, on_delete_cascade, on_update_cascade, ..) =
            decode_schema_options(metadata)?;
        let key = (
            child_table.clone(),
            name.clone().unwrap_or_else(|| child_column.clone()),
        );
        let entry = grouped.entry(key).or_insert_with(|| IncomingForeignKey {
            child_table: child_table.clone(),
            child_columns: Vec::new(),
            parent_columns: Vec::new(),
            on_delete_cascade,
            on_update_cascade,
        });
        if entry.on_delete_cascade != on_delete_cascade
            || entry.on_update_cascade != on_update_cascade
        {
            return Err(Error::new(
                "inconsistent actions within composite foreign key",
            ));
        }
        entry.child_columns.push(child_column.clone());
        entry.parent_columns.push(parent_column.to_string());
    }
    Ok(grouped.into_values().collect())
}

fn apply_mutation_cascades(
    data_dir: &Path,
    target_table: &str,
    target: &Table,
    target_options: Vec<SchemaOptions>,
    target_rows: Vec<Vec<Scalar>>,
    changes: Vec<CascadeChange>,
) -> Result<(), Error> {
    let mut working = HashMap::new();
    working.insert(
        target_table.to_string(),
        WorkingTable {
            table: target.clone(),
            options: target_options,
            rows: target_rows,
        },
    );
    let mut pending = VecDeque::from([(target_table.to_string(), changes)]);
    let mut visited_transitions = HashSet::new();
    while let Some((parent_name, changes)) = pending.pop_front() {
        let parent_table = working
            .get(&parent_name)
            .ok_or_else(|| Error::new("cascade parent table disappeared"))?
            .table
            .clone();
        for foreign_key in incoming_foreign_keys(data_dir, &parent_name)? {
            let parent_columns = foreign_key
                .parent_columns
                .iter()
                .map(|name| {
                    parent_table
                        .column_index(name)
                        .ok_or_else(|| Error::new("foreign-key target column does not exist"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if !working.contains_key(&foreign_key.child_table) {
                let child = open_table(data_dir, &foreign_key.child_table)?;
                let options = load_schema_options(data_dir, &foreign_key.child_table, &child)?;
                let rows = (0..child.row_count())
                    .map(|row_index| {
                        child
                            .columns
                            .iter()
                            .map(|column| column[row_index].clone())
                            .collect()
                    })
                    .collect();
                working.insert(
                    foreign_key.child_table.clone(),
                    WorkingTable {
                        table: child,
                        options,
                        rows,
                    },
                );
            }
            let child = working.get_mut(&foreign_key.child_table).unwrap();
            let child_columns = foreign_key
                .child_columns
                .iter()
                .map(|name| {
                    child
                        .table
                        .column_index(name)
                        .ok_or_else(|| Error::new("foreign-key column does not exist"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut child_changes = Vec::new();
            let mut removed_rows = vec![false; child.rows.len()];
            for change in &changes {
                let old_values = parent_columns
                    .iter()
                    .map(|index| change.before[*index].clone())
                    .collect::<Vec<_>>();
                if old_values.iter().any(Scalar::is_null) {
                    continue;
                }
                let new_values = change.after.as_ref().map(|row| {
                    parent_columns
                        .iter()
                        .map(|index| row[*index].clone())
                        .collect::<Vec<_>>()
                });
                if new_values.as_ref().is_some_and(|values| {
                    values
                        .iter()
                        .zip(&old_values)
                        .all(|(a, b)| scalar_equal(a, b))
                }) {
                    continue;
                }
                let matching = child
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| {
                        child_columns
                            .iter()
                            .zip(&old_values)
                            .all(|(index, value)| scalar_equal(&row[*index], value))
                    })
                    .map(|(index, _)| index)
                    .collect::<Vec<_>>();
                if matching.is_empty() {
                    continue;
                }
                let cascade = if new_values.is_some() {
                    foreign_key.on_update_cascade
                } else {
                    foreign_key.on_delete_cascade
                };
                if !cascade {
                    return Err(Error::new(format!(
                        "cannot change `{parent_name}` row referenced by `{}`",
                        foreign_key.child_table
                    )));
                }
                let transition = CascadeTransitionKey {
                    parent_table: parent_name.clone(),
                    parent_columns: foreign_key.parent_columns.clone(),
                    child_table: foreign_key.child_table.clone(),
                    child_columns: foreign_key.child_columns.clone(),
                    old_values: old_values.iter().map(CascadeValueKey::from).collect(),
                    new_values: new_values
                        .as_ref()
                        .map(|values| values.iter().map(CascadeValueKey::from).collect()),
                };
                if !visited_transitions.insert(transition) {
                    return Err(Error::new(format!(
                        "cyclic foreign-key cascade revisited `{parent_name}` → `{}`",
                        foreign_key.child_table,
                    )));
                }
                for row_index in matching {
                    if removed_rows[row_index] {
                        continue;
                    }
                    let before = child.rows[row_index].clone();
                    if let Some(values) = &new_values {
                        for (index, value) in child_columns.iter().zip(values) {
                            child.rows[row_index][*index] = value.clone();
                        }
                        child_changes.push(CascadeChange {
                            before,
                            after: Some(child.rows[row_index].clone()),
                        });
                    } else {
                        removed_rows[row_index] = true;
                        child_changes.push(CascadeChange {
                            before,
                            after: None,
                        });
                    }
                }
            }
            if removed_rows.iter().any(|removed| *removed) {
                let mut index = 0;
                child.rows.retain(|_| {
                    let keep = !removed_rows[index];
                    index += 1;
                    keep
                });
            }
            if !child_changes.is_empty() {
                pending.push_back((foreign_key.child_table, child_changes));
            }
        }
    }
    for (table_name, state) in &working {
        replace_table_rows(data_dir, table_name, &state.rows)?;
    }
    for (table_name, state) in &working {
        validate_schema_rows(
            data_dir,
            table_name,
            &state.table,
            &state.options,
            &state.rows,
        )?;
    }
    Ok(())
}

#[cfg(test)]
fn apply_cascade_to_matching_rows(
    rows: &mut [Vec<Scalar>],
    values_before: &[Scalar],
    removed_rows: &mut [bool],
    column_index: usize,
    old_value: &Scalar,
    new_value: Option<&Scalar>,
) -> Vec<CascadeChange> {
    let mut changes = Vec::new();
    for (row_index, value) in values_before.iter().enumerate() {
        if removed_rows[row_index] || !scalar_equal(value, old_value) {
            continue;
        }
        let before = rows[row_index].clone();
        if let Some(new_value) = new_value {
            rows[row_index][column_index] = new_value.clone();
            changes.push(CascadeChange {
                before,
                after: Some(rows[row_index].clone()),
            });
        } else {
            removed_rows[row_index] = true;
            changes.push(CascadeChange {
                before,
                after: None,
            });
        }
    }
    changes
}

fn execute_mutation_parsed(
    data_dir: &Path,
    parsed: &ParsedMutation,
    cascade_mode: bool,
) -> Result<QueryResult, Error> {
    let table = open_table(data_dir, &parsed.table_name)?;
    let options = load_schema_options(data_dir, &parsed.table_name, &table)?;
    let predicate = if parsed.predicate.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", parsed.predicate)
    };
    let selected = execute_select(
        data_dir,
        &format!("SELECT * FROM {}{predicate}", parsed.table_name),
    )?;
    let mut rows = (0..table.row_count())
        .map(|row| {
            table
                .columns
                .iter()
                .map(|col| col[row].clone())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let original_rows = rows.clone();
    let mut selected_rows = vec![false; rows.len()];
    for selected_row in &selected.rows {
        let row_index = rows
            .iter()
            .enumerate()
            .find(|(index, row)| !selected_rows[*index] && rows_equal(row, selected_row))
            .map(|(index, _)| index)
            .ok_or_else(|| {
                Error::new("mutation predicate returned a row outside the source table")
            })?;
        selected_rows[row_index] = true;
    }
    let affected = selected_rows.iter().filter(|selected| **selected).count();
    if affected == 0 {
        return match &parsed.returning {
            Some(columns) => describe_returning(data_dir, &parsed.table_name, Some(columns)),
            None => Ok(empty_result()),
        };
    }
    let mut changed_rows = Vec::with_capacity(affected);
    let mut cascade_changes = Vec::with_capacity(affected);
    if parsed.delete {
        let remaining_rows = rows
            .iter()
            .enumerate()
            .filter(|(index, _)| !selected_rows[*index])
            .map(|(_, row)| row.clone())
            .collect::<Vec<_>>();
        let deleted_rows = rows
            .iter()
            .enumerate()
            .filter(|(index, _)| selected_rows[*index])
            .map(|(_, row)| row.clone())
            .collect::<Vec<_>>();
        if cascade_mode {
            cascade_changes.extend(deleted_rows.iter().cloned().map(|row| CascadeChange {
                before: row,
                after: None,
            }));
        } else {
            validate_no_references_to_deleted_rows(
                data_dir,
                &parsed.table_name,
                &table,
                &deleted_rows,
                &remaining_rows,
            )?;
        }
        rows = rows
            .into_iter()
            .enumerate()
            .filter_map(|(index, row)| {
                if selected_rows[index] {
                    changed_rows.push(row);
                    None
                } else {
                    Some(row)
                }
            })
            .collect();
    } else {
        for (row_index, row) in rows.iter_mut().enumerate() {
            if !selected_rows[row_index] {
                continue;
            }
            for (name, value) in &parsed.assignments {
                let index = table
                    .column_index(name)
                    .ok_or_else(|| Error::new(format!("column `{name}` does not exist")))?;
                row[index] = coerce_value(value.clone(), table.meta.columns[index].tag, name)?;
            }
            changed_rows.push(row.clone());
        }
        let updated_parent_keys = original_rows
            .iter()
            .enumerate()
            .filter(|(index, _)| selected_rows[*index])
            .map(|(_, row)| row.clone())
            .collect::<Vec<_>>();
        if cascade_mode {
            cascade_changes.extend(
                updated_parent_keys
                    .into_iter()
                    .zip(changed_rows.iter().cloned())
                    .map(|(before, after)| CascadeChange {
                        before,
                        after: Some(after),
                    }),
            );
        } else {
            validate_schema_rows(data_dir, &parsed.table_name, &table, &options, &rows)?;
            validate_no_references_to_deleted_rows(
                data_dir,
                &parsed.table_name,
                &table,
                &updated_parent_keys,
                &rows,
            )?;
        }
    }
    if cascade_mode {
        apply_mutation_cascades(
            data_dir,
            &parsed.table_name,
            &table,
            options,
            rows,
            cascade_changes,
        )?;
    } else {
        replace_table_rows(data_dir, &parsed.table_name, &rows)?;
    }
    let table = open_table(data_dir, &parsed.table_name)?;
    match &parsed.returning {
        Some(columns) => project_returning_rows(&table, &changed_rows, columns),
        None => Ok(QueryResult {
            columns: Vec::new(),
            column_types: Vec::new(),
            timestamp_index: -1,
            rows: vec![Vec::new(); affected],
        }),
    }
}

fn validate_schema_rows(
    data_dir: &Path,
    table_name: &str,
    table: &Table,
    options: &[SchemaOptions],
    rows: &[Vec<Scalar>],
) -> Result<(), Error> {
    let mut key_groups: HashMap<String, (Vec<usize>, bool, bool)> = HashMap::new();
    for (column_index, option) in options.iter().enumerate() {
        let column = &table.meta.columns[column_index];
        if (option.not_null || option.primary_key)
            && rows.iter().any(|row| row[column_index].is_null())
        {
            return Err(Error::with_sqlstate(
                "23502",
                format!(
                    "null value in column \"{}\" of relation \"{table_name}\" violates not-null constraint",
                    column.name
                ),
            ));
        }
        if option.primary_key {
            key_groups
                .entry(
                    option
                        .primary_key_name
                        .clone()
                        .unwrap_or_else(|| format!("pk:{column_index}")),
                )
                .or_insert_with(|| {
                    (
                        Vec::new(),
                        true,
                        option.primary_key_deferrable && option.primary_key_deferred,
                    )
                })
                .0
                .push(column_index);
        } else if option.unique {
            key_groups
                .entry(
                    option
                        .unique_name
                        .clone()
                        .unwrap_or_else(|| format!("uq:{column_index}")),
                )
                .or_insert_with(|| {
                    (
                        Vec::new(),
                        false,
                        option.unique_deferrable && option.unique_deferred,
                    )
                })
                .0
                .push(column_index);
        }
    }
    for (constraint_name, (indexes, primary, deferred)) in key_groups {
        if deferred {
            continue;
        }
        for row_index in 0..rows.len() {
            let values = indexes
                .iter()
                .map(|index| &rows[row_index][*index])
                .collect::<Vec<_>>();
            if !primary && values.iter().any(|value| value.is_null()) {
                continue;
            }
            if rows[..row_index].iter().any(|prior| {
                indexes
                    .iter()
                    .all(|index| scalar_equal(&prior[*index], &rows[row_index][*index]))
            }) {
                return Err(Error::with_sqlstate(
                    "23505",
                    format!("duplicate key value violates unique constraint \"{constraint_name}\""),
                ));
            }
        }
    }
    let mut fk_groups: HashMap<(String, String), ForeignKeyMembers> = HashMap::new();
    for (index, option) in options.iter().enumerate() {
        if let Some(reference) = &option.reference {
            let (parent, column) = reference
                .split_once('.')
                .ok_or_else(|| Error::new("invalid native foreign-key reference"))?;
            let (members, deferred) = fk_groups
                .entry((
                    option
                        .reference_name
                        .clone()
                        .unwrap_or_else(|| format!("{table_name}:{index}")),
                    parent.to_string(),
                ))
                .or_insert_with(|| (Vec::new(), false));
            members.push((index, column.to_string()));
            *deferred |= option.reference_deferrable && option.reference_deferred;
        }
    }
    for ((constraint_name, parent_name), (members, deferred)) in fk_groups {
        if deferred {
            continue;
        }
        let parent_table = if parent_name == table_name {
            None
        } else {
            Some(open_table(data_dir, &parent_name)?)
        };
        let parent_indexes = members
            .iter()
            .map(|(_, column)| {
                if let Some(parent) = &parent_table {
                    parent.column_index(column)
                } else {
                    table.column_index(column)
                }
                .ok_or_else(|| Error::new("foreign-key target column does not exist"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let parent_rows = if let Some(parent) = &parent_table {
            (0..parent.row_count())
                .map(|r| parent.columns.iter().map(|c| c[r].clone()).collect())
                .collect::<Vec<Vec<Scalar>>>()
        } else {
            rows.to_vec()
        };
        for row in rows {
            let child_values = members
                .iter()
                .map(|(index, _)| &row[*index])
                .collect::<Vec<_>>();
            if child_values.iter().any(|value| value.is_null()) {
                continue;
            }
            if !parent_rows.iter().any(|parent_row| {
                parent_indexes
                    .iter()
                    .zip(&child_values)
                    .all(|(index, value)| scalar_equal(&parent_row[*index], value))
            }) {
                return Err(Error::with_sqlstate(
                    "23503",
                    format!(
                        "insert or update on table \"{table_name}\" violates foreign key constraint \"{constraint_name}\""
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn validate_schema_rows_immediate(
    data_dir: &Path,
    table_name: &str,
    table: &Table,
    options: &[SchemaOptions],
    rows: &[Vec<Scalar>],
) -> Result<(), Error> {
    let mut immediate = options.to_vec();
    for option in &mut immediate {
        option.reference_deferred = false;
        option.primary_key_deferred = false;
        option.unique_deferred = false;
    }
    validate_schema_rows(data_dir, table_name, table, &immediate, rows)
}

fn validate_database_constraints(
    data_dir: &Path,
    constraints_to_check: Option<&HashSet<String>>,
) -> Result<(), Error> {
    let db_dir = data_dir.join("db");
    for entry in fs::read_dir(&db_dir)
        .map_err(|error| Error::new(format!("cannot read native database: {error}")))?
    {
        let entry =
            entry.map_err(|error| Error::new(format!("cannot read native table: {error}")))?;
        let path = entry.path();
        if !path.is_dir() || !path.join("_meta").is_file() {
            continue;
        }
        let Some(table_name) = path.file_name().and_then(|name| name.to_str()) else {
            return Err(Error::new("native table name is not valid UTF-8"));
        };
        if table_name == SCHEMA_DEFAULTS_TABLE {
            continue;
        }
        let table = open_table(data_dir, table_name)?;
        let mut options = load_schema_options(data_dir, table_name, &table)?;
        for option in &mut options {
            let targets = constraints_to_check;
            let reference_name = option
                .reference_name
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if targets.is_none_or(|constraints| constraints.contains(&reference_name)) {
                option.reference_deferred = false;
            }
            let primary_key_name = option
                .primary_key_name
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if targets.is_none_or(|constraints| constraints.contains(&primary_key_name)) {
                option.primary_key_deferred = false;
            }
            let unique_name = option
                .unique_name
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if targets.is_none_or(|constraints| constraints.contains(&unique_name)) {
                option.unique_deferred = false;
            }
        }
        let rows = (0..table.row_count())
            .map(|row_index| {
                table
                    .columns
                    .iter()
                    .map(|column| column[row_index].clone())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        validate_schema_rows(data_dir, table_name, &table, &options, &rows)?;
    }
    Ok(())
}

fn native_constraint_table_names(data_dir: &Path) -> Result<Vec<String>, Error> {
    let db_dir = data_dir.join("db");
    let mut tables = Vec::new();
    for entry in fs::read_dir(db_dir)
        .map_err(|error| Error::new(format!("cannot read native database: {error}")))?
    {
        let entry =
            entry.map_err(|error| Error::new(format!("cannot read native table: {error}")))?;
        let path = entry.path();
        if !path.is_dir() || !path.join("_meta").is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return Err(Error::new("native table name is not valid UTF-8"));
        };
        if name != SCHEMA_DEFAULTS_TABLE {
            tables.push(name.to_string());
        }
    }
    Ok(tables)
}

fn set_constraint_timing(
    data_dir: &Path,
    targets: Option<&[String]>,
    timing: ConstraintTiming,
) -> Result<(), Error> {
    let target_names = targets.map(|targets| targets.iter().cloned().collect::<HashSet<_>>());
    if matches!(timing, ConstraintTiming::Immediate) {
        validate_database_constraints(data_dir, target_names.as_ref())?;
    }
    let defer = matches!(timing, ConstraintTiming::Deferred);
    let mut matched = HashSet::new();
    for table_name in native_constraint_table_names(data_dir)? {
        let table = open_table(data_dir, &table_name)?;
        let mut options = load_schema_options(data_dir, &table_name, &table)?;
        let mut changed = false;
        for (index, option) in options.iter_mut().enumerate() {
            let entries = [
                (
                    option.reference_name.as_deref(),
                    option.reference_deferrable && option.reference.is_some(),
                    &mut option.reference_deferred,
                ),
                (
                    option.primary_key_name.as_deref(),
                    option.primary_key_deferrable && option.primary_key,
                    &mut option.primary_key_deferred,
                ),
                (
                    option.unique_name.as_deref(),
                    option.unique_deferrable && option.unique && !option.primary_key,
                    &mut option.unique_deferred,
                ),
            ];
            for (name, deferrable, current) in entries {
                if !deferrable {
                    continue;
                }
                let folded = name
                    .map(str::to_ascii_lowercase)
                    .unwrap_or_else(|| format!("{table_name}:{index}"));
                if target_names
                    .as_ref()
                    .is_some_and(|targets| !targets.contains(&folded))
                {
                    continue;
                }
                matched.insert(folded);
                if *current != defer {
                    *current = defer;
                    changed = true;
                }
            }
        }
        if changed {
            let metadata = table
                .meta
                .columns
                .iter()
                .zip(&options)
                .filter(|(_, option)| !option.is_empty())
                .map(|(column, option)| (column.name.clone(), option.clone()))
                .collect::<Vec<_>>();
            replace_schema_catalog_options(data_dir, &table_name, &metadata)?;
        }
    }
    if let Some(target_names) = target_names {
        if let Some(missing) = target_names
            .iter()
            .find(|target| !matched.contains(*target))
        {
            return Err(Error::new(format!(
                "constraint `{missing}` does not exist or is not deferrable"
            )));
        }
    }
    Ok(())
}

fn reset_constraint_modes(data_dir: &Path) -> Result<(), Error> {
    for table_name in native_constraint_table_names(data_dir)? {
        let table = open_table(data_dir, &table_name)?;
        let mut options = load_schema_options(data_dir, &table_name, &table)?;
        let mut changed = false;
        for option in &mut options {
            if option.reference_deferred != option.reference_initially_deferred {
                option.reference_deferred = option.reference_initially_deferred;
                changed = true;
            }
            if option.primary_key_deferred != option.primary_key_initially_deferred {
                option.primary_key_deferred = option.primary_key_initially_deferred;
                changed = true;
            }
            if option.unique_deferred != option.unique_initially_deferred {
                option.unique_deferred = option.unique_initially_deferred;
                changed = true;
            }
        }
        if changed {
            let metadata = table
                .meta
                .columns
                .iter()
                .zip(&options)
                .filter(|(_, option)| !option.is_empty())
                .map(|(column, option)| (column.name.clone(), option.clone()))
                .collect::<Vec<_>>();
            replace_schema_catalog_options(data_dir, &table_name, &metadata)?;
        }
    }
    Ok(())
}

fn rows_equal(left: &[Scalar], right: &[Scalar]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(a, b)| scalar_equal(a, b))
}

fn scalar_equal(left: &Scalar, right: &Scalar) -> bool {
    match (left, right) {
        (Scalar::Null, Scalar::Null) => true,
        (Scalar::Boolean(a), Scalar::Boolean(b)) => a == b,
        (Scalar::Byte(a), Scalar::Byte(b)) => a == b,
        (Scalar::Short(a), Scalar::Short(b)) => a == b,
        (Scalar::Char(a), Scalar::Char(b)) => a == b,
        (Scalar::Int(a), Scalar::Int(b)) => a == b,
        (Scalar::Long(a), Scalar::Long(b)) => a == b,
        (Scalar::Date(a), Scalar::Date(b)) => a == b,
        (Scalar::Timestamp(a), Scalar::Timestamp(b)) => a == b,
        (Scalar::Float(a), Scalar::Float(b)) => a.to_bits() == b.to_bits(),
        (Scalar::Double(a), Scalar::Double(b)) => a.to_bits() == b.to_bits(),
        (Scalar::Text(a), Scalar::Text(b)) => a == b,
        _ => false,
    }
}

fn project_returning_rows(
    table: &Table,
    rows: &[Vec<Scalar>],
    columns: &[String],
) -> Result<QueryResult, Error> {
    let indexes = returning_indexes(table, columns)?;
    Ok(QueryResult {
        columns: indexes
            .iter()
            .map(|index| table.meta.columns[*index].name.clone())
            .collect(),
        column_types: indexes
            .iter()
            .map(|index| table.meta.columns[*index].tag)
            .collect(),
        timestamp_index: -1,
        rows: rows
            .iter()
            .map(|row| indexes.iter().map(|index| row[*index].clone()).collect())
            .collect(),
    })
}

fn returning_indexes(table: &Table, columns: &[String]) -> Result<Vec<usize>, Error> {
    if columns.len() == 1 && columns[0] == "*" {
        return Ok((0..table.meta.columns.len()).collect());
    }
    columns
        .iter()
        .map(|name| {
            table
                .column_index(name)
                .ok_or_else(|| Error::new(format!("column `{name}` does not exist")))
        })
        .collect()
}

fn supply_native_defaults(
    table: &Table,
    row: &mut [Scalar],
    provided: &mut [bool],
    next_id: &mut Option<i64>,
) -> Result<(), Error> {
    for (index, column) in table.meta.columns.iter().enumerate() {
        if column.name.eq_ignore_ascii_case("id") && column.tag == qdb_types::TAG_LONG {
            match row[index] {
                Scalar::Null if !provided[index] => {
                    if let Some(value) = next_id {
                        let assigned = value
                            .checked_add(1)
                            .ok_or_else(|| Error::new("bigserial id overflow"))?;
                        row[index] = Scalar::Long(assigned);
                        provided[index] = true;
                        *next_id = Some(assigned);
                    } else {
                        return Err(Error::new("bigserial id overflow"));
                    }
                }
                Scalar::Null => {}
                Scalar::Long(value) => {
                    if let Some(next) = next_id {
                        if value >= *next {
                            *next = value;
                        }
                    }
                }
                _ => {}
            }
        } else if !provided[index] && column.tag == qdb_types::TAG_BOOLEAN && row[index].is_null() {
            // QuestDB's native BOOLEAN null sentinel reads back as false.
            row[index] = Scalar::Boolean(false);
            provided[index] = true;
        } else if !provided[index]
            && column.tag == qdb_types::TAG_TIMESTAMP
            && (column.name.ends_with("_at") || column.name == "applied_at")
            && row[index].is_null()
        {
            let micros = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|error| Error::new(format!("system clock before Unix epoch: {error}")))?
                .as_micros();
            row[index] = Scalar::Timestamp(
                i64::try_from(micros).map_err(|_| Error::new("timestamp overflow"))?,
            );
            provided[index] = true;
        }
    }
    Ok(())
}

fn coerce_value(value: Scalar, tag: i32, column: &str) -> Result<Scalar, Error> {
    if value.is_null() {
        return Ok(value);
    }
    let invalid = || Error::new(format!("invalid value for column `{column}`"));
    match tag {
        qdb_types::TAG_STRING | qdb_types::TAG_VARCHAR => match value {
            Scalar::Text(_) => Ok(value),
            value => Ok(Scalar::Text(value.to_string())),
        },
        qdb_types::TAG_BOOLEAN => match value {
            Scalar::Boolean(_) => Ok(value),
            Scalar::Text(text) if text.eq_ignore_ascii_case("true") || text == "t" => {
                Ok(Scalar::Boolean(true))
            }
            Scalar::Text(text) if text.eq_ignore_ascii_case("false") || text == "f" => {
                Ok(Scalar::Boolean(false))
            }
            _ => Err(invalid()),
        },
        qdb_types::TAG_INT => match value {
            Scalar::Int(_) => Ok(value),
            Scalar::Long(value) => i32::try_from(value).map(Scalar::Int).map_err(|_| invalid()),
            Scalar::Text(text) => text.parse::<i32>().map(Scalar::Int).map_err(|_| invalid()),
            _ => Err(invalid()),
        },
        qdb_types::TAG_SHORT => match value {
            Scalar::Short(_) => Ok(value),
            Scalar::Int(value) => i16::try_from(value)
                .map(Scalar::Short)
                .map_err(|_| invalid()),
            Scalar::Text(text) => text
                .parse::<i16>()
                .map(Scalar::Short)
                .map_err(|_| invalid()),
            _ => Err(invalid()),
        },
        qdb_types::TAG_LONG => match value {
            Scalar::Long(_) => Ok(value),
            Scalar::Int(value) => Ok(Scalar::Long(i64::from(value))),
            Scalar::Text(text) => text.parse::<i64>().map(Scalar::Long).map_err(|_| invalid()),
            _ => Err(invalid()),
        },
        qdb_types::TAG_FLOAT => match value {
            Scalar::Float(_) => Ok(value),
            Scalar::Double(value) => Ok(Scalar::Float(value as f32)),
            Scalar::Text(text) => text
                .parse::<f32>()
                .map(Scalar::Float)
                .map_err(|_| invalid()),
            _ => Err(invalid()),
        },
        qdb_types::TAG_DOUBLE => match value {
            Scalar::Double(_) => Ok(value),
            Scalar::Float(value) => Ok(Scalar::Double(f64::from(value))),
            Scalar::Int(value) => Ok(Scalar::Double(f64::from(value))),
            Scalar::Long(value) => Ok(Scalar::Double(value as f64)),
            Scalar::Text(text) => text
                .parse::<f64>()
                .map(Scalar::Double)
                .map_err(|_| invalid()),
            _ => Err(invalid()),
        },
        qdb_types::TAG_TIMESTAMP => match value {
            Scalar::Timestamp(_) => Ok(value),
            Scalar::Long(value) => Ok(Scalar::Timestamp(value)),
            Scalar::Text(text) => qdb_types::parse_timestamp_micros(&text)
                .map(Scalar::Timestamp)
                .ok_or_else(invalid),
            _ => Err(invalid()),
        },
        qdb_types::TAG_DATE => match value {
            Scalar::Date(_) => Ok(value),
            Scalar::Text(text) => qdb_types::parse_date_millis(&text)
                .map(Scalar::Date)
                .ok_or_else(invalid),
            _ => Err(invalid()),
        },
        _ => Err(Error::new(format!(
            "unsupported INSERT type for `{column}`"
        ))),
    }
}

struct ParsedInsert<'a> {
    table_name: String,
    columns: Option<Vec<String>>,
    values: Option<Vec<&'a str>>,
    returning: Option<Vec<String>>,
}

fn parse_insert(sql: &str) -> Result<ParsedInsert<'_>, Error> {
    let lower = sql.to_ascii_lowercase();
    let mut at = skip_keyword(&lower, 0, "insert")?;
    at = skip_keyword(&lower, at, "into")?;
    at = skip_space(sql, at);
    let (table, end) = read_identifier(sql, at)?;
    at = skip_space(sql, end);
    let columns = if sql.as_bytes().get(at) == Some(&b'(') {
        let (body, after) = parenthesized(sql, at)?;
        at = skip_space(sql, after);
        Some(
            split_top_level(body, b',')?
                .into_iter()
                .map(|column| {
                    let (name, end) = read_identifier(column, 0)?;
                    if !column[end..].trim().is_empty() {
                        return Err(Error::new("unsupported INSERT target column"));
                    }
                    Ok(name.to_ascii_lowercase())
                })
                .collect::<Result<Vec<_>, Error>>()?,
        )
    } else {
        None
    };
    let lower = sql[at..].to_ascii_lowercase();
    let (value_at, values_sql) = if lower.starts_with("default values") {
        (at + "default values".len(), None)
    } else {
        let values_offset = lower
            .find("values")
            .map(|offset| at + offset)
            .ok_or_else(|| Error::new("INSERT requires VALUES or DEFAULT VALUES"))?;
        let mut value_at = skip_space(sql, values_offset + "values".len());
        let mut rows = Vec::new();
        loop {
            if sql.as_bytes().get(value_at) != Some(&b'(') {
                return Err(Error::new("INSERT VALUES requires parenthesized rows"));
            }
            let (body, after) = parenthesized(sql, value_at)?;
            rows.push(body);
            value_at = skip_space(sql, after);
            if sql.as_bytes().get(value_at) != Some(&b',') {
                break;
            }
            value_at = skip_space(sql, value_at + 1);
        }
        (value_at, Some(rows))
    };
    let rest = sql[value_at..].trim();
    let returning = if rest.is_empty() {
        None
    } else if rest.to_ascii_lowercase().starts_with("returning") {
        let names = rest["returning".len()..]
            .split(',')
            .map(|name| name.trim().to_ascii_lowercase())
            .collect::<Vec<_>>();
        if names.iter().any(|name| name.is_empty()) {
            return Err(Error::new("invalid RETURNING column list"));
        }
        Some(names)
    } else {
        return Err(Error::new("unsupported INSERT clause"));
    };
    Ok(ParsedInsert {
        table_name: table.to_ascii_lowercase(),
        columns,
        values: values_sql,
        returning,
    })
}

struct InsertConstraintWriteTarget {
    table_name: String,
    constraint_name: String,
    column_indexes: Vec<usize>,
    key: SerializableRowKey,
    primary_key: bool,
}

fn insert_row_write_constraint_targets(
    snapshot_dir: &Path,
    sql: &str,
    transaction_timestamp: Option<i64>,
) -> Vec<InsertConstraintWriteTarget> {
    let Ok(statements) = split_statements(sql) else {
        return Vec::new();
    };
    let mut targets = Vec::new();
    for statement in statements {
        let Ok(parsed) = parse_insert(statement) else {
            continue;
        };
        let Ok(table) = open_table(snapshot_dir, &parsed.table_name) else {
            continue;
        };
        if table.meta.partition_by != qdb_types::PARTITION_BY_NONE
            || table.meta.wal_enabled
            || table.meta.timestamp_index != -1
        {
            continue;
        }
        let Ok(options) = load_schema_options(snapshot_dir, &parsed.table_name, &table) else {
            continue;
        };
        let primary_keys = options
            .iter()
            .enumerate()
            .filter_map(|(index, option)| option.primary_key.then_some(index))
            .collect::<Vec<_>>();
        let mut unique_constraints = HashMap::<String, Vec<usize>>::new();
        for (index, option) in options.iter().enumerate() {
            if option.unique && !option.primary_key && !option.unique_deferred {
                let name = option.unique_name.clone().unwrap_or_else(|| {
                    format!(
                        "{}_{}_key",
                        parsed.table_name, table.meta.columns[index].name
                    )
                });
                unique_constraints.entry(name).or_default().push(index);
            }
        }
        if primary_keys.is_empty() && unique_constraints.is_empty() {
            continue;
        }
        let supplied_columns = match parsed.columns {
            Some(columns) => columns,
            None if parsed.values.is_some() => table
                .meta
                .columns
                .iter()
                .map(|column| column.name.clone())
                .collect(),
            None => Vec::new(),
        };
        let value_rows = parsed.values.unwrap_or_else(|| vec![""]);
        let mut next_id = table
            .meta
            .columns
            .iter()
            .enumerate()
            .find(|(_, column)| {
                column.name.eq_ignore_ascii_case("id") && column.tag == qdb_types::TAG_LONG
            })
            .map(|(index, _)| {
                let row_high_water = table.columns[index]
                    .iter()
                    .filter_map(|value| match value {
                        Scalar::Long(value) => Some(*value),
                        _ => None,
                    })
                    .max()
                    .unwrap_or(0);
                if table.row_count() == 0 {
                    row_high_water.max(table.txn.txn)
                } else {
                    row_high_water
                }
            });
        let unique_constraints = unique_constraints
            .into_iter()
            .filter(|(_, indexes)| indexes.iter().all(|index| !options[*index].unique_deferred))
            .collect::<Vec<_>>();
        for values in value_rows {
            let values = if values.trim().is_empty() {
                Vec::new()
            } else {
                let Ok(values) = split_top_level(values, b',') else {
                    continue;
                };
                values
            };
            if supplied_columns.len() != values.len() {
                continue;
            }
            let mut row = vec![Scalar::Null; table.meta.columns.len()];
            let mut provided = vec![false; table.meta.columns.len()];
            let mut lockable = vec![true; table.meta.columns.len()];
            let mut valid = true;
            for (name, raw_value) in supplied_columns.iter().zip(&values) {
                let Some(index) = table.column_index(name) else {
                    valid = false;
                    break;
                };
                if raw_value.trim().eq_ignore_ascii_case("default") {
                    continue;
                }
                let Ok(value) = parse_literal_at(raw_value, transaction_timestamp) else {
                    valid = false;
                    break;
                };
                let Ok(value) = coerce_value(
                    value,
                    table.meta.columns[index].tag,
                    &table.meta.columns[index].name,
                ) else {
                    valid = false;
                    break;
                };
                row[index] = value;
                provided[index] = true;
            }
            if !valid {
                continue;
            }
            for (index, option) in options.iter().enumerate() {
                if provided[index] {
                    continue;
                }
                if let Some(expression) = &option.default_expr {
                    let Ok(value) =
                        parse_literal_at(expression, transaction_timestamp).and_then(|value| {
                            coerce_value(
                                value,
                                table.meta.columns[index].tag,
                                &table.meta.columns[index].name,
                            )
                        })
                    else {
                        lockable[index] = false;
                        continue;
                    };
                    row[index] = value;
                    provided[index] = true;
                }
            }
            for (index, column) in table.meta.columns.iter().enumerate() {
                if !provided[index]
                    && column.tag == qdb_types::TAG_TIMESTAMP
                    && (column.name.ends_with("_at") || column.name == "applied_at")
                {
                    lockable[index] = false;
                }
            }
            if supply_native_defaults(&table, &mut row, &mut provided, &mut next_id).is_err() {
                continue;
            }
            if !primary_keys.is_empty()
                && !primary_keys
                    .iter()
                    .any(|index| options[*index].primary_key_deferred)
                && primary_keys.iter().all(|index| lockable[*index])
            {
                let key = primary_keys
                    .iter()
                    .map(|index| {
                        let value = &row[*index];
                        (!value.is_null()).then(|| CascadeValueKey::from(value))
                    })
                    .collect::<Option<Vec<_>>>();
                if let Some(key) = key {
                    let constraint_name = primary_keys
                        .first()
                        .and_then(|index| options[*index].primary_key_name.clone())
                        .unwrap_or_else(|| format!("{}_pkey", parsed.table_name));
                    targets.push(InsertConstraintWriteTarget {
                        table_name: parsed.table_name.clone(),
                        constraint_name,
                        column_indexes: primary_keys.clone(),
                        key,
                        primary_key: true,
                    });
                }
            }
            for (constraint_name, indexes) in &unique_constraints {
                if indexes.iter().any(|index| !lockable[*index]) {
                    continue;
                }
                let key = indexes
                    .iter()
                    .map(|index| {
                        let value = &row[*index];
                        (!value.is_null()).then(|| CascadeValueKey::from(value))
                    })
                    .collect::<Option<Vec<_>>>();
                if let Some(key) = key {
                    targets.push(InsertConstraintWriteTarget {
                        table_name: parsed.table_name.clone(),
                        constraint_name: constraint_name.clone(),
                        column_indexes: indexes.clone(),
                        key,
                        primary_key: false,
                    });
                }
            }
        }
    }
    targets
}

#[cfg(test)]
fn insert_row_write_lock_targets(
    snapshot_dir: &Path,
    database_dir: &Path,
    sql: &str,
) -> HashSet<RowWriteLockKey> {
    insert_row_write_lock_targets_at(snapshot_dir, database_dir, sql, None)
}

fn insert_row_write_lock_targets_at(
    snapshot_dir: &Path,
    database_dir: &Path,
    sql: &str,
    transaction_timestamp: Option<i64>,
) -> HashSet<RowWriteLockKey> {
    let database = transaction_database_key(database_dir);
    insert_row_write_constraint_targets(snapshot_dir, sql, transaction_timestamp)
        .into_iter()
        .map(|target| (database.clone(), target.table_name, target.key))
        .collect()
}

fn committed_insert_constraint_conflict(
    data_dir: &Path,
    targets: &[InsertConstraintWriteTarget],
) -> Result<Option<Error>, Error> {
    for target in targets {
        let Ok(table) = open_table(data_dir, &target.table_name) else {
            continue;
        };
        if target
            .column_indexes
            .iter()
            .any(|index| *index >= table.meta.columns.len())
        {
            continue;
        }
        for row_index in 0..table.row_count() {
            let values = target
                .column_indexes
                .iter()
                .map(|index| &table.columns[*index][row_index])
                .collect::<Vec<_>>();
            if !target.primary_key && values.iter().any(|value| value.is_null()) {
                continue;
            }
            let key = values
                .iter()
                .map(|value| CascadeValueKey::from(*value))
                .collect::<SerializableRowKey>();
            if key == target.key {
                return Ok(Some(Error::with_sqlstate(
                    "23505",
                    format!(
                        "duplicate key value violates unique constraint \"{}\"",
                        target.constraint_name
                    ),
                )));
            }
        }
    }
    Ok(None)
}

fn parse_literal(literal: &str) -> Result<Scalar, Error> {
    parse_literal_at(literal, None)
}

fn current_timestamp_micros() -> Result<i64, Error> {
    let micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::new(format!("system clock before Unix epoch: {error}")))?
        .as_micros();
    i64::try_from(micros).map_err(|_| Error::new("timestamp overflow"))
}

fn parse_literal_at(literal: &str, transaction_timestamp: Option<i64>) -> Result<Scalar, Error> {
    let literal = literal.trim();
    let lower = literal.to_ascii_lowercase();
    if lower == "null" {
        return Ok(Scalar::Null);
    }
    if lower == "true" || lower == "false" {
        return Ok(Scalar::Boolean(lower == "true"));
    }
    let precision = if lower == "current_timestamp" {
        Some(None)
    } else if let Some(arguments) = lower.strip_prefix("current_timestamp") {
        let arguments = arguments.trim();
        if arguments.starts_with('(') && arguments.ends_with(')') {
            let digits = arguments[1..arguments.len() - 1].trim();
            digits
                .parse::<u32>()
                .ok()
                .map(|precision| Some(precision.min(6)))
        } else {
            None
        }
    } else if lower == "now()" {
        Some(None)
    } else {
        None
    };
    if let Some(precision) = precision {
        let micros = match transaction_timestamp {
            Some(micros) => micros,
            None => current_timestamp_micros()?,
        };
        return Ok(Scalar::Timestamp(precision.map_or(micros, |precision| {
            round_timestamp_precision(micros, precision)
        })));
    }
    let literal = literal
        .strip_suffix("::timestamptz")
        .or_else(|| literal.strip_suffix("::timestamp"))
        .unwrap_or(literal)
        .trim();
    if literal.starts_with('\'') && literal.ends_with('\'') && literal.len() >= 2 {
        let content = literal[1..literal.len() - 1].replace("''", "'");
        return Ok(Scalar::Text(content));
    }
    if let Ok(value) = literal.parse::<i64>() {
        return Ok(Scalar::Long(value));
    }
    if let Ok(value) = literal.parse::<f64>() {
        return Ok(Scalar::Double(value));
    }
    Err(Error::new("unsupported INSERT value expression"))
}

fn row_json(columns: &[String], row: &[Scalar]) -> String {
    let mut out = String::from("{");
    for (index, (column, value)) in columns.iter().zip(row).enumerate() {
        if index != 0 {
            out.push(',');
        }
        push_json_string(&mut out, column);
        out.push(':');
        match value {
            Scalar::Null => out.push_str("null"),
            Scalar::Boolean(value) => out.push_str(if *value { "true" } else { "false" }),
            Scalar::Text(text) => push_json_string(&mut out, text),
            Scalar::Date(_) | Scalar::Timestamp(_) => {
                push_json_string(&mut out, &value.to_string())
            }
            Scalar::Float(value) if value.is_finite() => out.push_str(&value.to_string()),
            Scalar::Double(value) if value.is_finite() => out.push_str(&value.to_string()),
            Scalar::Float(_) | Scalar::Double(_) => out.push_str("null"),
            other => out.push_str(&other.to_string()),
        }
    }
    out.push('}');
    out
}

fn push_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch <= '\u{1f}' => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}

fn json_wrapper_insert(sql: &str) -> Result<&str, Error> {
    let lower = sql.to_ascii_lowercase();
    let open = lower
        .find("(")
        .ok_or_else(|| Error::new("invalid JSON INSERT wrapper"))?;
    let (inner, _) = parenthesized(sql, open)?;
    if !inner
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("insert into ")
    {
        return Err(Error::new("unsupported CTE; expected INSERT"));
    }
    Ok(inner)
}

fn json_wrapper_mutation(sql: &str) -> Result<&str, Error> {
    let open = sql
        .find('(')
        .ok_or_else(|| Error::new("invalid JSON mutation wrapper"))?;
    let (inner, _) = parenthesized(sql, open)?;
    let lower = inner.trim_start().to_ascii_lowercase();
    if lower.starts_with("update ") || lower.starts_with("delete from ") {
        Ok(inner)
    } else {
        Err(Error::new("unsupported CTE; expected UPDATE or DELETE"))
    }
}

fn is_json_returning_wrapper(sql: &str) -> bool {
    let lower = sql.trim_start().to_ascii_lowercase();
    (lower.starts_with("with ins as (")
        || lower.starts_with("with upd as (")
        || lower.starts_with("with w as ("))
        && lower.contains("returning *")
        && (lower.contains("select to_jsonb(ins)::text from ins")
            || lower.contains("select to_jsonb(upd)::text from upd")
            || lower.contains("select to_jsonb(w)::text from w"))
}

fn is_json_insert_wrapper(sql: &str) -> bool {
    if !is_json_returning_wrapper(sql) {
        return false;
    }
    let Some(open) = sql.find('(') else {
        return false;
    };
    parenthesized(sql, open).is_ok_and(|(inner, _)| {
        inner
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("insert into ")
    })
}

fn is_json_mutation_wrapper(sql: &str) -> bool {
    let lower = sql.trim_start().to_ascii_lowercase();
    (lower.starts_with("with upd as (") || lower.starts_with("with w as ("))
        && lower.contains("returning *")
        && lower.contains("select to_jsonb(")
}

fn is_update(sql: &str) -> bool {
    sql.trim_start().to_ascii_lowercase().starts_with("update ")
}
fn is_delete(sql: &str) -> bool {
    sql.trim_start()
        .to_ascii_lowercase()
        .starts_with("delete from ")
}
fn is_drop(sql: &str) -> bool {
    sql.trim_start()
        .to_ascii_lowercase()
        .starts_with("drop table ")
}

fn is_json_select_wrapper(sql: &str) -> bool {
    let lower = sql.trim_start().to_ascii_lowercase();
    lower.starts_with("select to_jsonb(t)::text from (")
        || lower.starts_with("select coalesce(jsonb_agg(t), '[]'::jsonb)::text from (")
        || is_json_pluck_wrapper(sql)
}

fn is_json_pluck_wrapper(sql: &str) -> bool {
    sql.trim_start()
        .to_ascii_lowercase()
        .starts_with("select coalesce(jsonb_agg(x.")
}

fn execute_json_pluck(data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
    let (inner, column) = json_pluck_inner(sql)?;
    let selected = execute_unlocked(data_dir, inner)?;
    let index = selected
        .columns
        .iter()
        .position(|name| name.eq_ignore_ascii_case(&column))
        .ok_or_else(|| Error::new(format!("column `{column}` does not exist")))?;
    let values = selected
        .rows
        .iter()
        .map(|row| scalar_json(&row[index]))
        .collect::<Vec<_>>();
    Ok(QueryResult {
        columns: vec!["coalesce".into()],
        column_types: vec![qdb_types::TAG_STRING],
        timestamp_index: -1,
        rows: vec![vec![Scalar::Text(format!("[{}]", values.join(",")))]],
    })
}

fn json_pluck_inner(sql: &str) -> Result<(&str, String), Error> {
    const PREFIX: &str = "select coalesce(jsonb_agg(x.";
    const MIDDLE: &str = "), '[]'::jsonb)::text from ";
    let trimmed = sql.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with(PREFIX) {
        return Err(Error::new("unsupported JSON pluck wrapper"));
    }
    let (column, column_end) = read_identifier(trimmed, PREFIX.len())?;
    let middle_at = skip_space(trimmed, column_end);
    if !lower[middle_at..].starts_with(MIDDLE) {
        return Err(Error::new("unsupported JSON pluck wrapper"));
    }
    let open = skip_space(trimmed, middle_at + MIDDLE.len());
    let (inner, end) = parenthesized(trimmed, open)?;
    if !trimmed[end..].trim().eq_ignore_ascii_case("x") {
        return Err(Error::new("unsupported JSON pluck wrapper"));
    }
    Ok((inner, column))
}

fn scalar_json(value: &Scalar) -> String {
    match value {
        Scalar::Null => "null".into(),
        Scalar::Boolean(value) => value.to_string(),
        Scalar::Text(value) => {
            let mut out = String::new();
            push_json_string(&mut out, value);
            out
        }
        Scalar::Float(value) if value.is_finite() => value.to_string(),
        Scalar::Double(value) if value.is_finite() => value.to_string(),
        Scalar::Float(_) | Scalar::Double(_) => "null".into(),
        other => other.to_string(),
    }
}

struct WithManyQuery {
    base_sql: String,
    child_table: String,
    foreign_key: String,
    json_key: String,
}

fn execute_json_with_many(
    data_dir: &Path,
    sql: &str,
    aggregate: bool,
) -> Result<Option<String>, Error> {
    let query = parse_with_many_query(sql)?;
    let parents = execute_select(data_dir, &query.base_sql)?;
    let parent_id_index = parents
        .columns
        .iter()
        .position(|name| name.eq_ignore_ascii_case("id"))
        .ok_or_else(|| Error::new("with_many parent query requires an id column"))?;
    let child = open_table(data_dir, &query.child_table)?;
    let foreign_key_index = child
        .column_index(&query.foreign_key)
        .ok_or_else(|| Error::new(format!("column `{}` does not exist", query.foreign_key)))?;
    let mut json_rows = Vec::with_capacity(parents.rows.len());
    for parent in &parents.rows {
        let id = &parent[parent_id_index];
        let child_json = (0..child.row_count())
            .filter(|row_index| scalar_equal(&child.columns[foreign_key_index][*row_index], id))
            .map(|row_index| {
                let row = child
                    .columns
                    .iter()
                    .map(|column| column[row_index].clone())
                    .collect::<Vec<_>>();
                row_json(
                    &child
                        .meta
                        .columns
                        .iter()
                        .map(|column| column.name.clone())
                        .collect::<Vec<_>>(),
                    &row,
                )
            })
            .collect::<Vec<_>>();
        let mut parent_json = row_json(&parents.columns, parent);
        parent_json.pop();
        if parent_json.len() > 1 {
            parent_json.push(',');
        }
        push_json_string(&mut parent_json, &query.json_key);
        parent_json.push(':');
        parent_json.push('[');
        parent_json.push_str(&child_json.join(","));
        parent_json.push_str("]}");
        json_rows.push(parent_json);
    }
    if aggregate {
        Ok(Some(format!("[{}]", json_rows.join(","))))
    } else {
        Ok(json_rows.into_iter().next())
    }
}

fn parse_with_many_query(sql: &str) -> Result<WithManyQuery, Error> {
    let from_at = find_keyword_outside(sql, 6, "from")
        .ok_or_else(|| Error::new("with_many query requires FROM"))?;
    let projections = split_top_level(&sql[6..from_at], b',')?;
    if projections.len() != 2 || !projections[0].trim().eq_ignore_ascii_case("t.*") {
        return Err(Error::new("unsupported Seawater with_many projection"));
    }
    const PREFIX: &str = "coalesce((select jsonb_agg(c) from ";
    const SUFFIX: &str = "), '[]'::jsonb) as ";
    let extra = projections[1].trim();
    let lower = extra.to_ascii_lowercase();
    if !lower.starts_with(PREFIX) {
        return Err(Error::new("unsupported Seawater with_many expression"));
    }
    let mut at = PREFIX.len();
    let (child_table, end) = read_identifier(extra, at)?;
    at = skip_keyword(&lower, end, "c")?;
    at = skip_keyword(&lower, at, "where")?;
    let (child_alias, end) = read_identifier(extra, at)?;
    if !child_alias.eq_ignore_ascii_case("c") || extra.as_bytes().get(end) != Some(&b'.') {
        return Err(Error::new("unsupported Seawater with_many child reference"));
    }
    let (foreign_key, end) = read_identifier(extra, end + 1)?;
    at = skip_space(extra, end);
    if extra.as_bytes().get(at) != Some(&b'=') {
        return Err(Error::new("unsupported Seawater with_many predicate"));
    }
    let (parent_alias, end) = read_identifier(extra, at + 1)?;
    if !parent_alias.eq_ignore_ascii_case("t") || extra.as_bytes().get(end) != Some(&b'.') {
        return Err(Error::new(
            "unsupported Seawater with_many parent reference",
        ));
    }
    let (parent_key, end) = read_identifier(extra, end + 1)?;
    if !parent_key.eq_ignore_ascii_case("id") {
        return Err(Error::new(
            "Seawater with_many currently requires parent id",
        ));
    }
    at = skip_space(extra, end);
    if !lower[at..].starts_with(SUFFIX) {
        return Err(Error::new(
            "unsupported Seawater with_many aggregate suffix",
        ));
    }
    at = skip_space(extra, at + SUFFIX.len());
    let (json_key, end) = read_identifier(extra, at)?;
    if !extra[end..].trim().is_empty() {
        return Err(Error::new("unsupported Seawater with_many clause"));
    }
    Ok(WithManyQuery {
        base_sql: format!("SELECT * {}", &sql[from_at..]),
        child_table: child_table.to_ascii_lowercase(),
        foreign_key: foreign_key.to_ascii_lowercase(),
        json_key: json_key.to_ascii_lowercase(),
    })
}

struct WithOneQuery {
    base_sql: String,
    parent_table: String,
    foreign_key: String,
    json_key: String,
}

fn execute_json_with_one(
    data_dir: &Path,
    sql: &str,
    aggregate: bool,
) -> Result<Option<String>, Error> {
    let query = parse_with_one_query(sql)?;
    let children = execute_select(data_dir, &query.base_sql)?;
    let foreign_key_index = children
        .columns
        .iter()
        .position(|name| name.eq_ignore_ascii_case(&query.foreign_key))
        .ok_or_else(|| Error::new(format!("column `{}` does not exist", query.foreign_key)))?;
    let parent = open_table(data_dir, &query.parent_table)?;
    let id_index = parent
        .column_index("id")
        .ok_or_else(|| Error::new("with_one parent table requires an id column"))?;
    let parent_columns = parent
        .meta
        .columns
        .iter()
        .map(|column| column.name.clone())
        .collect::<Vec<_>>();
    let mut json_rows = Vec::with_capacity(children.rows.len());
    for child_row in &children.rows {
        let foreign_key = &child_row[foreign_key_index];
        let related = (0..parent.row_count())
            .find(|row_index| scalar_equal(&parent.columns[id_index][*row_index], foreign_key))
            .map(|row_index| {
                let row = parent
                    .columns
                    .iter()
                    .map(|column| column[row_index].clone())
                    .collect::<Vec<_>>();
                row_json(&parent_columns, &row)
            })
            .unwrap_or_else(|| "null".into());
        json_rows.push(row_json_with_extra(
            &children.columns,
            child_row,
            &query.json_key,
            &related,
        ));
    }
    if aggregate {
        Ok(Some(format!("[{}]", json_rows.join(","))))
    } else {
        Ok(json_rows.into_iter().next())
    }
}

fn parse_with_one_query(sql: &str) -> Result<WithOneQuery, Error> {
    let from_at = find_keyword_outside(sql, 6, "from")
        .ok_or_else(|| Error::new("with_one query requires FROM"))?;
    let projections = split_top_level(&sql[6..from_at], b',')?;
    if projections.len() != 2 || !projections[0].trim().eq_ignore_ascii_case("t.*") {
        return Err(Error::new("unsupported Seawater with_one projection"));
    }
    const PREFIX: &str = "(select to_jsonb(p) from ";
    const SUFFIX: &str = ") as ";
    let extra = projections[1].trim();
    let lower = extra.to_ascii_lowercase();
    if !lower.starts_with(PREFIX) {
        return Err(Error::new("unsupported Seawater with_one expression"));
    }
    let (parent_table, end) = read_identifier(extra, PREFIX.len())?;
    let mut at = skip_keyword(&lower, end, "p")?;
    at = skip_keyword(&lower, at, "where")?;
    let (parent_alias, end) = read_identifier(extra, at)?;
    if !parent_alias.eq_ignore_ascii_case("p") || extra.as_bytes().get(end) != Some(&b'.') {
        return Err(Error::new("unsupported Seawater with_one parent reference"));
    }
    let (parent_id, end) = read_identifier(extra, end + 1)?;
    if !parent_id.eq_ignore_ascii_case("id") {
        return Err(Error::new("Seawater with_one currently requires parent id"));
    }
    at = skip_space(extra, end);
    if extra.as_bytes().get(at) != Some(&b'=') {
        return Err(Error::new("unsupported Seawater with_one predicate"));
    }
    let (child_alias, end) = read_identifier(extra, at + 1)?;
    if !child_alias.eq_ignore_ascii_case("t") || extra.as_bytes().get(end) != Some(&b'.') {
        return Err(Error::new("unsupported Seawater with_one child reference"));
    }
    let (foreign_key, end) = read_identifier(extra, end + 1)?;
    at = skip_space(extra, end);
    if !lower[at..].starts_with(SUFFIX) {
        return Err(Error::new("unsupported Seawater with_one suffix"));
    }
    at = skip_space(extra, at + SUFFIX.len());
    let (json_key, end) = read_identifier(extra, at)?;
    if !extra[end..].trim().is_empty() {
        return Err(Error::new("unsupported Seawater with_one clause"));
    }
    Ok(WithOneQuery {
        base_sql: format!("SELECT * {}", &sql[from_at..]),
        parent_table: parent_table.to_ascii_lowercase(),
        foreign_key: foreign_key.to_ascii_lowercase(),
        json_key: json_key.to_ascii_lowercase(),
    })
}

fn row_json_with_extra(columns: &[String], row: &[Scalar], key: &str, json_value: &str) -> String {
    let mut result = row_json(columns, row);
    result.pop();
    if result.len() > 1 {
        result.push(',');
    }
    push_json_string(&mut result, key);
    result.push(':');
    result.push_str(json_value);
    result.push('}');
    result
}

fn is_schema_columns_query(sql: &str) -> bool {
    sql.to_ascii_lowercase()
        .contains("from information_schema.columns")
}

fn schema_columns(data_dir: &Path, sql: &str) -> Result<QueryResult, Error> {
    let lower = sql.to_ascii_lowercase();
    let key = "table_name";
    let key_at = lower
        .find(key)
        .ok_or_else(|| Error::new("information_schema.columns requires table_name"))?;
    let after_key = skip_space(sql, key_at + key.len());
    if sql.as_bytes().get(after_key) != Some(&b'=') {
        return Err(Error::new(
            "information_schema.columns supports table_name equality only",
        ));
    }
    let value_start = skip_space(sql, after_key + 1);
    let value_end = lower[value_start..]
        .find(" order by ")
        .map_or(sql.len(), |offset| value_start + offset);
    let table_name = match parse_literal(sql[value_start..value_end].trim())? {
        Scalar::Text(value) => value,
        _ => {
            return Err(Error::new(
                "information_schema.columns table_name must be text",
            ))
        }
    };
    let table = open_table(data_dir, &table_name)?;
    let rows = table
        .meta
        .columns
        .iter()
        .map(|column| {
            vec![
                Scalar::Text(column.name.clone()),
                Scalar::Text(postgres_data_type(column.tag).to_string()),
            ]
        })
        .collect();
    Ok(QueryResult {
        columns: vec!["column_name".into(), "data_type".into()],
        column_types: vec![qdb_types::TAG_STRING, qdb_types::TAG_STRING],
        timestamp_index: -1,
        rows,
    })
}

fn postgres_data_type(tag: i32) -> &'static str {
    match qdb_types::type_tag(tag) {
        qdb_types::TAG_BOOLEAN => "boolean",
        qdb_types::TAG_BYTE | qdb_types::TAG_SHORT => "smallint",
        qdb_types::TAG_CHAR => "character",
        qdb_types::TAG_INT => "integer",
        qdb_types::TAG_LONG => "bigint",
        qdb_types::TAG_DATE => "date",
        qdb_types::TAG_TIMESTAMP => "timestamp with time zone",
        qdb_types::TAG_FLOAT => "real",
        qdb_types::TAG_DOUBLE => "double precision",
        qdb_types::TAG_STRING | qdb_types::TAG_SYMBOL | qdb_types::TAG_VARCHAR => "text",
        _ => "USER-DEFINED",
    }
}

fn json_select_inner(sql: &str) -> Result<(&str, bool), Error> {
    let lower = sql.trim_start().to_ascii_lowercase();
    let aggregate = lower.starts_with("select coalesce(jsonb_agg(t), '[]'::jsonb)::text from (");
    let offset = if aggregate {
        "select coalesce(jsonb_agg(t), '[]'::jsonb)::text from ".len()
    } else {
        "select to_jsonb(t)::text from ".len()
    };
    let trimmed = sql.trim_start();
    let open = skip_space(trimmed, offset);
    let (inner, end) = parenthesized(trimmed, open)?;
    let suffix = trimmed[end..].trim().to_ascii_lowercase();
    if aggregate {
        if suffix != "t" && suffix != "as t" {
            return Err(Error::new("unsupported JSON aggregate wrapper"));
        }
    } else if suffix != "t" && suffix != "as t" && suffix != "t limit 1" && suffix != "as t limit 1"
    {
        return Err(Error::new("unsupported JSON row wrapper"));
    }
    Ok((inner, aggregate))
}

fn is_create(sql: &str) -> bool {
    sql.trim_start()
        .to_ascii_lowercase()
        .starts_with("create table")
}

fn is_alter(sql: &str) -> bool {
    sql.trim_start()
        .to_ascii_lowercase()
        .starts_with("alter table ")
}

fn is_insert(sql: &str) -> bool {
    sql.trim_start()
        .to_ascii_lowercase()
        .starts_with("insert into")
}

fn is_transaction_control(sql: &str) -> bool {
    is_transaction_begin(sql)
        || is_transaction_commit(sql)
        || is_transaction_rollback(sql)
        || matches!(
            sql.trim()
                .trim_end_matches(';')
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "abort" | "abort work" | "abort transaction"
        )
        || parse_savepoint_command(sql).ok().flatten().is_some()
        || is_set_transaction(sql)
        || is_set_session_characteristics(sql)
        || is_set_constraints(sql)
}

fn is_transactional_write(sql: &str) -> bool {
    split_statements(sql).is_ok_and(|statements| {
        statements.iter().any(|statement| {
            is_create(statement)
                || is_alter(statement)
                || is_insert(statement)
                || is_update(statement)
                || is_delete(statement)
                || is_drop(statement)
                || is_json_returning_wrapper(statement)
        })
    })
}

fn empty_result() -> QueryResult {
    QueryResult {
        columns: Vec::new(),
        column_types: Vec::new(),
        timestamp_index: -1,
        rows: Vec::new(),
    }
}

fn split_statements(sql: &str) -> Result<Vec<&str>, Error> {
    let mut statements = Vec::new();
    let mut start = 0;
    let mut in_string = false;
    let mut depth = 0_i32;
    let bytes = sql.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' => {
                if in_string && bytes.get(index + 1) == Some(&b'\'') {
                    index += 1;
                } else {
                    in_string = !in_string;
                }
            }
            b'(' if !in_string => depth += 1,
            b')' if !in_string => depth -= 1,
            b';' if !in_string && depth == 0 => {
                statements.push(sql[start..index].trim());
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    if in_string || depth != 0 {
        return Err(Error::new("unterminated SQL string or parentheses"));
    }
    statements.push(sql[start..].trim());
    Ok(statements
        .into_iter()
        .filter(|statement| !statement.is_empty())
        .collect())
}

pub fn final_statement(sql: &str) -> Option<&str> {
    split_statements(sql).ok()?.into_iter().last()
}

fn split_top_level(input: &str, delimiter: u8) -> Result<Vec<&str>, Error> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut in_string = false;
    let mut depth = 0_i32;
    let bytes = input.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' => {
                if in_string && bytes.get(index + 1) == Some(&b'\'') {
                    index += 1;
                } else {
                    in_string = !in_string;
                }
            }
            b'(' if !in_string => depth += 1,
            b')' if !in_string => depth -= 1,
            byte if byte == delimiter && !in_string && depth == 0 => {
                parts.push(&input[start..index]);
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    if in_string || depth != 0 {
        return Err(Error::new("unterminated SQL string or parentheses"));
    }
    parts.push(&input[start..]);
    Ok(parts)
}

fn parenthesized(input: &str, open: usize) -> Result<(&str, usize), Error> {
    if input.as_bytes().get(open) != Some(&b'(') {
        return Err(Error::new("expected `(`"));
    }
    let bytes = input.as_bytes();
    let mut depth = 0_i32;
    let mut in_string = false;
    let mut index = open;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' => {
                if in_string && bytes.get(index + 1) == Some(&b'\'') {
                    index += 1;
                } else {
                    in_string = !in_string;
                }
            }
            b'(' if !in_string => depth += 1,
            b')' if !in_string => {
                depth -= 1;
                if depth == 0 {
                    return Ok((&input[open + 1..index], index + 1));
                }
            }
            _ => {}
        }
        index += 1;
    }
    Err(Error::new("unterminated SQL parentheses"))
}

fn skip_space(input: &str, mut at: usize) -> usize {
    while input
        .as_bytes()
        .get(at)
        .is_some_and(u8::is_ascii_whitespace)
    {
        at += 1;
    }
    at
}

fn skip_keyword(input: &str, at: usize, keyword: &str) -> Result<usize, Error> {
    let at = skip_space(input, at);
    if input[at..]
        .get(..keyword.len())
        .is_some_and(|part| part.eq_ignore_ascii_case(keyword))
        && input
            .as_bytes()
            .get(at + keyword.len())
            .is_some_and(u8::is_ascii_whitespace)
    {
        Ok(skip_space(input, at + keyword.len()))
    } else {
        Err(Error::new(format!("expected `{keyword}`")))
    }
}

fn read_identifier(input: &str, at: usize) -> Result<(String, usize), Error> {
    let start = skip_space(input, at);
    let bytes = input.as_bytes();
    let mut end = start;
    if bytes.get(start) == Some(&b'"') {
        end += 1;
        let content_start = end;
        while end < bytes.len() && bytes[end] != b'"' {
            end += 1;
        }
        if end == bytes.len() {
            return Err(Error::new("unterminated quoted identifier"));
        }
        return Ok((input[content_start..end].to_string(), end + 1));
    }
    while bytes
        .get(end)
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
    {
        end += 1;
    }
    if end == start {
        return Err(Error::new("expected SQL identifier"));
    }
    Ok((input[start..end].to_string(), end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn data_dir() -> std::path::PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-crud-test-{nonce}"))
    }

    #[test]
    fn creates_native_table_and_insert_returning_persists_rows() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE posts (id bigserial PRIMARY KEY, title text NOT NULL, body text NOT NULL DEFAULT '', created_at timestamptz NOT NULL DEFAULT now())",
        )
        .unwrap();
        let result = execute(
            &root,
            "WITH ins AS (INSERT INTO posts (title, body) VALUES ('hello', 'world') RETURNING *) SELECT to_jsonb(ins)::text FROM ins",
        )
        .unwrap();
        assert_eq!(result.columns, vec!["to_jsonb"]);
        assert!(
            matches!(&result.rows[0][0], Scalar::Text(json) if json.contains("\"id\":1") && json.contains("\"title\":\"hello\"") && json.contains("\"body\":\"world\""))
        );

        let stored = open_table(&root, "posts").unwrap();
        assert_eq!(stored.row_count(), 1);
        assert_eq!(stored.meta.timestamp_index, -1);
        assert_eq!(stored.columns[0], vec![Scalar::Long(1)]);
        assert_eq!(stored.columns[1], vec![Scalar::Text("hello".into())]);
        assert_eq!(stored.columns[2], vec![Scalar::Text("world".into())]);
        assert!(matches!(stored.columns[3][0], Scalar::Timestamp(_)));

        let read = execute_select(&root, "SELECT id, title, body FROM posts").unwrap();
        assert_eq!(read.rows.len(), 1);
        assert_eq!(read.rows[0][0], Scalar::Long(1));
        assert_eq!(read.rows[0][1], Scalar::Text("hello".into()));
        let one = execute(
            &root,
            "SELECT to_jsonb(t)::text FROM (SELECT * FROM posts WHERE id = 1) t LIMIT 1",
        )
        .unwrap();
        assert!(
            matches!(&one.rows[0][0], Scalar::Text(json) if json.contains("\"title\":\"hello\""))
        );
        let all = execute(
            &root,
            "SELECT coalesce(jsonb_agg(t), '[]'::jsonb)::text FROM (SELECT * FROM posts ORDER BY id DESC) t",
        )
        .unwrap();
        assert!(
            matches!(&all.rows[0][0], Scalar::Text(json) if json.starts_with("[{") && json.contains("\"id\":1"))
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn seawater_uniqueness_select_one_returns_one_for_each_match() {
        let root = data_dir();
        execute(&root, "CREATE TABLE posts (id bigserial, slug text)").unwrap();
        execute(
            &root,
            "INSERT INTO posts (slug) VALUES ('same'), ('same'), ('other')",
        )
        .unwrap();

        let duplicate = execute_select(
            &root,
            "SELECT 1 FROM posts WHERE slug = 'same' AND id <> 1 LIMIT 1",
        )
        .unwrap();
        assert_eq!(duplicate.columns, vec!["1"]);
        assert_eq!(duplicate.column_types, vec![TAG_INT]);
        assert_eq!(duplicate.rows, vec![vec![Scalar::Int(1)]]);

        let unique_for_record = execute_select(
            &root,
            "SELECT 1 FROM posts WHERE slug = 'same' AND id <> 2 LIMIT 1",
        )
        .unwrap();
        assert_eq!(unique_for_record.rows, vec![vec![Scalar::Int(1)]]);

        let no_duplicate = execute_select(
            &root,
            "SELECT 1 FROM posts WHERE slug = 'other' AND id <> 3 LIMIT 1",
        )
        .unwrap();
        assert!(no_duplicate.rows.is_empty());
    }

    #[test]
    fn multi_values_insert_validates_then_publishes_native_rows_and_returns_each() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE comments (id bigserial, article_id bigint, body text)",
        )
        .unwrap();
        let inserted = execute(
            &root,
            "INSERT INTO comments (article_id, body) VALUES (7, 'uno'), (7, 'dos, también') RETURNING id, body",
        )
        .unwrap();
        assert_eq!(inserted.rows.len(), 2);
        assert_eq!(
            inserted.rows[0],
            vec![Scalar::Long(1), Scalar::Text("uno".into())]
        );
        assert_eq!(
            inserted.rows[1],
            vec![Scalar::Long(2), Scalar::Text("dos, también".into())]
        );

        let stored = open_table(&root, "comments").unwrap();
        assert_eq!(stored.row_count(), 2);
        assert_eq!(stored.columns[0], vec![Scalar::Long(1), Scalar::Long(2)]);

        let wrapped = execute(
            &root,
            "WITH ins AS (INSERT INTO comments (article_id, body) VALUES (8, 'tres'), (8, 'cuatro') RETURNING *) SELECT to_jsonb(ins)::text FROM ins",
        )
        .unwrap();
        assert_eq!(wrapped.rows.len(), 2);
        assert!(matches!(&wrapped.rows[0][0], Scalar::Text(json) if json.contains("\"id\":3")));
        assert!(matches!(&wrapped.rows[1][0], Scalar::Text(json) if json.contains("\"id\":4")));

        let before_bad_batch = open_table(&root, "comments").unwrap().row_count();
        let invalid = execute(
            &root,
            "INSERT INTO comments (article_id, body) VALUES (8, 'valid'), ('not a number', 'invalid')",
        );
        assert!(invalid.is_err());
        assert_eq!(
            open_table(&root, "comments").unwrap().row_count(),
            before_bad_batch
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rust_written_multi_values_table_reopens_in_the_native_fixture() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/h1_write/multi_values");
        let result = execute_select(
            &fixture,
            "SELECT id, article_id, body FROM comments ORDER BY id",
        )
        .unwrap();
        assert_eq!(result.columns, vec!["id", "article_id", "body"]);
        assert_eq!(
            result.rows,
            vec![
                vec![Scalar::Long(1), Scalar::Long(7), Scalar::Text("uno".into())],
                vec![
                    Scalar::Long(2),
                    Scalar::Long(7),
                    Scalar::Text("dos, también".into())
                ],
            ]
        );
    }

    #[test]
    fn describe_insert_does_not_execute_it() {
        let root = data_dir();
        execute(&root, "CREATE TABLE posts (id bigserial, title text)").unwrap();
        let description = describe(
            &root,
            "WITH ins AS (INSERT INTO posts (title) VALUES ('hello') RETURNING *) SELECT to_jsonb(ins)::text FROM ins",
        )
        .unwrap();
        assert_eq!(description.columns, vec!["to_jsonb"]);
        assert_eq!(open_table(&root, "posts").unwrap().row_count(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn updates_and_deletes_rows_in_native_table_and_return_json() {
        let root = data_dir();
        execute(&root, "CREATE TABLE posts (id bigserial, title text)").unwrap();
        execute(&root, "INSERT INTO posts (title) VALUES ('first')").unwrap();
        execute(&root, "INSERT INTO posts (title) VALUES ('second')").unwrap();
        let updated = execute(&root, "WITH w AS (UPDATE posts SET title = 'changed' WHERE id = 1 RETURNING *) SELECT to_jsonb(w)::text FROM w").unwrap();
        assert!(
            matches!(&updated.rows[0][0], Scalar::Text(json) if json.contains("\"title\":\"changed\""))
        );
        let stored = open_table(&root, "posts").unwrap();
        assert_eq!(stored.row_count(), 2);
        assert_eq!(stored.columns[1][0], Scalar::Text("changed".into()));
        assert_eq!(stored.columns[1][1], Scalar::Text("second".into()));
        let deleted = execute(&root, "DELETE FROM posts WHERE id = 2").unwrap();
        assert_eq!(deleted.rows.len(), 1);
        let stored = open_table(&root, "posts").unwrap();
        assert_eq!(stored.row_count(), 1);
        assert_eq!(stored.columns[0], vec![Scalar::Long(1)]);
        let no_match = execute(&root, "WITH w AS (UPDATE posts SET title = 'missing' WHERE id = 99 RETURNING *) SELECT to_jsonb(w)::text FROM w").unwrap();
        assert!(no_match.rows.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn delete_all_without_where_rewrites_native_table_to_zero_rows() {
        let root = data_dir();
        execute(&root, "CREATE TABLE comments (id bigserial, body text)").unwrap();
        execute(&root, "INSERT INTO comments (body) VALUES ('uno'), ('dos')").unwrap();
        let deleted = execute(&root, "DELETE FROM \"comments\"").unwrap();
        assert_eq!(deleted.rows.len(), 2);
        assert_eq!(open_table(&root, "comments").unwrap().row_count(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn describe_update_does_not_rewrite_rows() {
        let root = data_dir();
        execute(&root, "CREATE TABLE posts (id bigserial, title text)").unwrap();
        execute(&root, "INSERT INTO posts (title) VALUES ('before')").unwrap();
        let description = describe(&root, "WITH w AS (UPDATE posts SET title = 'after' WHERE id = 1 RETURNING *) SELECT to_jsonb(w)::text FROM w").unwrap();
        assert_eq!(description.columns, vec!["to_jsonb"]);
        assert_eq!(
            open_table(&root, "posts").unwrap().columns[1][0],
            Scalar::Text("before".into())
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reports_seawater_information_schema_columns_in_ordinal_order() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE posts (id bigserial, title text, created_at timestamptz)",
        )
        .unwrap();
        let sql = "SELECT column_name, data_type FROM information_schema.columns WHERE table_schema = current_schema() AND table_name = 'posts' ORDER BY ordinal_position";
        let result = execute(&root, sql).unwrap();
        assert_eq!(result.columns, vec!["column_name", "data_type"]);
        assert_eq!(
            result.rows,
            vec![
                vec![Scalar::Text("id".into()), Scalar::Text("bigint".into())],
                vec![Scalar::Text("title".into()), Scalar::Text("text".into())],
                vec![
                    Scalar::Text("created_at".into()),
                    Scalar::Text("timestamp with time zone".into())
                ],
            ]
        );
        assert_eq!(describe(&root, sql).unwrap().rows.len(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn seawater_pluck_wrapper_returns_a_json_array_of_values() {
        let root = data_dir();
        execute(&root, "CREATE TABLE posts (id bigserial, title text)").unwrap();
        execute(
            &root,
            "INSERT INTO posts (title) VALUES ('uno'), ('dos, también')",
        )
        .unwrap();
        let result = execute(
            &root,
            "SELECT coalesce(jsonb_agg(x.\"title\"), '[]'::jsonb)::text FROM (SELECT t.* FROM \"posts\" t ORDER BY t.\"id\" ASC) x",
        )
        .unwrap();
        assert_eq!(result.columns, vec!["coalesce"]);
        assert_eq!(
            describe(
                &root,
                "SELECT coalesce(jsonb_agg(x.\"title\"), '[]'::jsonb)::text FROM (SELECT t.* FROM \"posts\" t ORDER BY t.\"id\" ASC) x"
            )
            .unwrap()
            .columns,
            vec!["coalesce"]
        );
        assert_eq!(
            result.rows,
            vec![vec![Scalar::Text("[\"uno\",\"dos, también\"]".into())]]
        );
        let all = execute(
            &root,
            "SELECT coalesce(jsonb_agg(t), '[]'::jsonb)::text FROM (SELECT t.* FROM \"posts\" t ORDER BY t.\"id\" ASC) t",
        )
        .unwrap();
        assert_eq!(
            all.rows,
            vec![vec![Scalar::Text(
                "[{\"id\":1,\"title\":\"uno\"},{\"id\":2,\"title\":\"dos, también\"}]".into()
            )]]
        );
        let empty = execute(
            &root,
            "SELECT coalesce(jsonb_agg(x.\"title\"), '[]'::jsonb)::text FROM (SELECT t.* FROM \"posts\" t WHERE t.\"id\" > 10) x",
        )
        .unwrap();
        assert_eq!(empty.rows, vec![vec![Scalar::Text("[]".into())]]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn seawater_with_many_wrapper_embeds_matching_children_as_json() {
        let root = data_dir();
        execute(&root, "CREATE TABLE posts (id bigserial, title text)").unwrap();
        execute(
            &root,
            "CREATE TABLE comments (id bigserial, article_id bigint, body text)",
        )
        .unwrap();
        execute(&root, "INSERT INTO posts (title) VALUES ('uno'), ('dos')").unwrap();
        execute(
            &root,
            "INSERT INTO comments (article_id, body) VALUES (1, 'hijo uno'), (1, 'hijo dos')",
        )
        .unwrap();
        let result = execute(
            &root,
            "SELECT coalesce(jsonb_agg(t), '[]'::jsonb)::text FROM (SELECT t.*, coalesce((SELECT jsonb_agg(c) FROM \"comments\" c WHERE c.\"article_id\" = t.id), '[]'::jsonb) AS \"comments\" FROM \"posts\" t ORDER BY t.\"id\" ASC) t",
        )
        .unwrap();
        assert_eq!(
            result.rows,
            vec![vec![Scalar::Text(
                "[{\"id\":1,\"title\":\"uno\",\"comments\":[{\"id\":1,\"article_id\":1,\"body\":\"hijo uno\"},{\"id\":2,\"article_id\":1,\"body\":\"hijo dos\"}]},{\"id\":2,\"title\":\"dos\",\"comments\":[]}]"
                    .into()
            )]]
        );
        let first = execute(
            &root,
            "SELECT to_jsonb(t)::text FROM (SELECT t.*, coalesce((SELECT jsonb_agg(c) FROM \"comments\" c WHERE c.\"article_id\" = t.id), '[]'::jsonb) AS \"comments\" FROM \"posts\" t WHERE t.\"id\" = 1 LIMIT 1) t",
        )
        .unwrap();
        assert_eq!(
            first.rows,
            vec![vec![Scalar::Text(
                "{\"id\":1,\"title\":\"uno\",\"comments\":[{\"id\":1,\"article_id\":1,\"body\":\"hijo uno\"},{\"id\":2,\"article_id\":1,\"body\":\"hijo dos\"}]}".into()
            )]]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn seawater_with_one_wrapper_embeds_parent_or_json_null() {
        let root = data_dir();
        execute(&root, "CREATE TABLE posts (id bigserial, title text)").unwrap();
        execute(
            &root,
            "CREATE TABLE comments (id bigserial, article_id bigint, body text)",
        )
        .unwrap();
        execute(&root, "INSERT INTO posts (title) VALUES ('parent')").unwrap();
        execute(
            &root,
            "INSERT INTO comments (article_id, body) VALUES (1, 'child'), (99, 'orphan')",
        )
        .unwrap();
        let result = execute(
            &root,
            "SELECT coalesce(jsonb_agg(t), '[]'::jsonb)::text FROM (SELECT t.*, (SELECT to_jsonb(p) FROM \"posts\" p WHERE p.id = t.\"article_id\") AS \"article\" FROM \"comments\" t ORDER BY t.\"id\" ASC) t",
        )
        .unwrap();
        assert_eq!(
            result.rows,
            vec![vec![Scalar::Text(
                "[{\"id\":1,\"article_id\":1,\"body\":\"child\",\"article\":{\"id\":1,\"title\":\"parent\"}},{\"id\":2,\"article_id\":99,\"body\":\"orphan\",\"article\":null}]".into()
            )]]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn update_all_and_delete_all_use_the_sql_filter_and_return_affected_counts() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE posts (id bigserial, title text, published boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO posts (title, published) VALUES ('one', true)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO posts (title, published) VALUES ('two', true)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO posts (title, published) VALUES ('three', false)",
        )
        .unwrap();
        let updated = execute(
            &root,
            "UPDATE posts SET title = 'contains where and returning words' WHERE published = true RETURNING id, title",
        )
        .unwrap();
        assert_eq!(updated.rows.len(), 2);
        assert_eq!(
            updated.rows[0],
            vec![
                Scalar::Long(1),
                Scalar::Text("contains where and returning words".into())
            ]
        );
        assert_eq!(
            updated.rows[1],
            vec![
                Scalar::Long(2),
                Scalar::Text("contains where and returning words".into())
            ]
        );
        let deleted = execute(
            &root,
            "DELETE FROM posts WHERE title = 'contains where and returning words'",
        )
        .unwrap();
        assert_eq!(deleted.rows.len(), 2);
        let remaining = open_table(&root, "posts").unwrap();
        assert_eq!(remaining.row_count(), 1);
        assert_eq!(remaining.columns[0], vec![Scalar::Long(3)]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn executes_seawater_migration_batch_and_persists_version_row() {
        let root = data_dir();
        execute(
            &root,
            "BEGIN; CREATE TABLE IF NOT EXISTS schema_migrations (version text PRIMARY KEY, applied_at timestamptz NOT NULL DEFAULT now()); CREATE TABLE posts (id bigserial PRIMARY KEY, title text NOT NULL, body text NOT NULL DEFAULT '', created_at timestamptz NOT NULL DEFAULT now()); INSERT INTO schema_migrations (version) VALUES ('001'); COMMIT",
        )
        .unwrap();
        let versions = open_table(&root, "schema_migrations").unwrap();
        assert_eq!(versions.row_count(), 1);
        assert_eq!(versions.columns[0], vec![Scalar::Text("001".into())]);
        assert!(matches!(versions.columns[1][0], Scalar::Timestamp(_)));
        let posts = open_table(&root, "posts").unwrap();
        assert_eq!(posts.row_count(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn seawater_record_default_values_use_native_id_boolean_and_timestamp_columns() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE records (id bigserial PRIMARY KEY, enabled boolean DEFAULT false, created_at timestamptz DEFAULT now())",
        )
        .unwrap();

        let inserted = execute(
            &root,
            "WITH w AS (INSERT INTO records DEFAULT VALUES RETURNING *) SELECT to_jsonb(w)::text FROM w",
        )
        .unwrap();
        assert_eq!(inserted.rows.len(), 1);
        assert!(
            matches!(&inserted.rows[0][0], Scalar::Text(json)
            if json.contains("\"id\":1")
                && json.contains("\"enabled\":false")
                && json.contains("\"created_at\":\"")),
            "{inserted:?}"
        );

        let stored = open_table(&root, "records").unwrap();
        assert_eq!(stored.columns[0], vec![Scalar::Long(1)]);
        assert_eq!(stored.columns[1], vec![Scalar::Boolean(false)]);
        assert!(matches!(stored.columns[2][0], Scalar::Timestamp(_)));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_schema_defaults_survive_commit_and_explicit_null_bypasses_default() {
        let root = data_dir();
        execute(
            &root,
            "BEGIN; CREATE TABLE articles (id bigserial PRIMARY KEY, title text NOT NULL DEFAULT 'untitled', rating int DEFAULT 7, note text DEFAULT 'n/a'); COMMIT",
        )
        .unwrap();
        let inserted = execute(&root, "INSERT INTO articles DEFAULT VALUES RETURNING *").unwrap();
        assert_eq!(
            inserted.rows,
            vec![vec![
                Scalar::Long(1),
                Scalar::Text("untitled".into()),
                Scalar::Int(7),
                Scalar::Text("n/a".into()),
            ]]
        );

        let explicit_null = execute(
            &root,
            "INSERT INTO articles (title, rating, note) VALUES ('explicit', NULL, NULL) RETURNING *",
        )
        .unwrap();
        assert_eq!(
            explicit_null.rows,
            vec![vec![
                Scalar::Long(2),
                Scalar::Text("explicit".into()),
                Scalar::Null,
                Scalar::Null,
            ]]
        );
        assert!(
            open_table(&root, SCHEMA_DEFAULTS_TABLE)
                .unwrap()
                .row_count()
                >= 3
        );

        execute(&root, "DROP TABLE articles").unwrap();
        execute(&root, "CREATE TABLE articles (id bigserial, title text)").unwrap();
        let recreated = execute(&root, "INSERT INTO articles DEFAULT VALUES RETURNING *").unwrap();
        assert_eq!(recreated.rows, vec![vec![Scalar::Long(1), Scalar::Null]]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn alter_add_column_rewrites_native_rows_and_publishes_schema_atomically() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE posts (id bigint PRIMARY KEY, title text)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO posts (id, title) VALUES (1, 'Ada'), (2, 'Grace')",
        )
        .unwrap();
        execute(
            &root,
            "ALTER TABLE posts ADD COLUMN active boolean NOT NULL DEFAULT false",
        )
        .unwrap();
        let selected = execute(&root, "SELECT id, active FROM posts ORDER BY id").unwrap();
        assert_eq!(
            selected.rows,
            vec![
                vec![Scalar::Long(1), Scalar::Boolean(false)],
                vec![Scalar::Long(2), Scalar::Boolean(false)],
            ]
        );
        execute(
            &root,
            "INSERT INTO posts (id, title) VALUES (3, 'Katherine')",
        )
        .unwrap();
        assert!(execute(&root, "ALTER TABLE posts ADD COLUMN required text NOT NULL").is_err());
        assert!(open_table(&root, "posts")
            .unwrap()
            .column_index("required")
            .is_none());
        execute(
            &root,
            "ALTER TABLE posts ADD COLUMN IF NOT EXISTS active boolean DEFAULT true",
        )
        .unwrap();

        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(
                &root,
                "ALTER TABLE posts ADD COLUMN rolled_back text DEFAULT 'x'",
            )
            .unwrap();
        transaction.execute(&root, "ROLLBACK").unwrap();
        assert!(open_table(&root, "posts")
            .unwrap()
            .column_index("rolled_back")
            .is_none());

        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "ALTER TABLE posts ADD COLUMN code text UNIQUE")
            .unwrap();
        transaction.execute(&root, "COMMIT").unwrap();
        execute(
            &root,
            "INSERT INTO posts (id, title, code) VALUES (4, 'Lin', 'same')",
        )
        .unwrap();
        assert!(execute(
            &root,
            "INSERT INTO posts (id, title, code) VALUES (5, 'Dorothy', 'same')",
        )
        .is_err());
        let stored = open_table(&root, "posts").unwrap();
        assert_eq!(stored.row_count(), 4);
        assert_eq!(stored.meta.columns.len(), 4);
        assert_eq!(stored.columns[2][0], Scalar::Boolean(false));
        assert_eq!(stored.columns[2][2], Scalar::Boolean(false));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn alter_add_constraint_validates_existing_rows_and_is_transactional() {
        let root = data_dir();
        execute(&root, "CREATE TABLE parents (id bigint PRIMARY KEY)").unwrap();
        execute(&root, "INSERT INTO parents VALUES (1)").unwrap();
        execute(
            &root,
            "CREATE TABLE children (id bigserial PRIMARY KEY, parent_id bigint)",
        )
        .unwrap();
        execute(&root, "INSERT INTO children (parent_id) VALUES (1)").unwrap();

        let mut session = Session::new();
        session.execute(&root, "BEGIN").unwrap();
        session
            .execute(
                &root,
                "ALTER TABLE children ADD CONSTRAINT children_parent_fk FOREIGN KEY (parent_id) REFERENCES parents(id)",
            )
            .unwrap();
        session.execute(&root, "ROLLBACK").unwrap();
        execute(&root, "INSERT INTO children (parent_id) VALUES (404)").unwrap();

        assert!(execute(
            &root,
            "ALTER TABLE children ADD CONSTRAINT children_parent_fk FOREIGN KEY (parent_id) REFERENCES parents(id)"
        )
        .is_err());
        execute(&root, "DELETE FROM children WHERE parent_id = 404").unwrap();
        execute(
            &root,
            "ALTER TABLE children ADD CONSTRAINT children_parent_fk FOREIGN KEY (parent_id) REFERENCES parents(id)",
        )
        .unwrap();
        assert!(execute(&root, "INSERT INTO children (parent_id) VALUES (404)").is_err());
        assert!(execute(
            &root,
            "ALTER TABLE children ADD CONSTRAINT another_parent_fk FOREIGN KEY (parent_id) REFERENCES parents(id)"
        )
        .is_err());

        execute(
            &root,
            "CREATE TABLE labels (id bigserial PRIMARY KEY, value text DEFAULT 'same')",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO labels (value) VALUES ('same'), ('same')",
        )
        .unwrap();
        assert!(execute(
            &root,
            "ALTER TABLE labels ADD CONSTRAINT labels_value_unique UNIQUE (value)"
        )
        .is_err());
        execute(&root, "UPDATE labels SET value = 'other' WHERE id = 2").unwrap();

        let mut session = Session::new();
        session.execute(&root, "BEGIN").unwrap();
        session
            .execute(
                &root,
                "ALTER TABLE labels ADD CONSTRAINT labels_value_unique UNIQUE (value)",
            )
            .unwrap();
        session.execute(&root, "COMMIT").unwrap();
        assert!(execute(&root, "INSERT INTO labels (value) VALUES ('same')").is_err());
        assert!(execute(&root, "INSERT INTO labels DEFAULT VALUES").is_err());
        assert!(execute(
            &root,
            "ALTER TABLE labels ADD CONSTRAINT deferred_value_unique UNIQUE (value) DEFERRABLE"
        )
        .is_err());
        assert_eq!(open_table(&root, "labels").unwrap().row_count(), 2);

        execute(&root, "CREATE TABLE natural_keys (value text)").unwrap();
        execute(&root, "INSERT INTO natural_keys VALUES ('a')").unwrap();
        execute(
            &root,
            "ALTER TABLE natural_keys ADD CONSTRAINT natural_keys_pk PRIMARY KEY (value)",
        )
        .unwrap();
        assert!(execute(&root, "INSERT INTO natural_keys VALUES ('a')").is_err());
        assert!(execute(&root, "INSERT INTO natural_keys VALUES (NULL)").is_err());
        execute(&root, "ALTER TABLE natural_keys ADD COLUMN second text").unwrap();
        assert!(execute(
            &root,
            "ALTER TABLE natural_keys ADD CONSTRAINT second_pk PRIMARY KEY (second)"
        )
        .is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn alter_drop_constraint_removes_named_rules_atomically() {
        let root = data_dir();
        execute(&root, "CREATE TABLE parents (id bigint PRIMARY KEY)").unwrap();
        execute(&root, "INSERT INTO parents VALUES (1)").unwrap();
        execute(
            &root,
            "CREATE TABLE children (id bigint PRIMARY KEY, parent_id bigint, slug text)",
        )
        .unwrap();
        execute(&root, "INSERT INTO children VALUES (1, 1, 'one')").unwrap();
        execute(
            &root,
            "ALTER TABLE children ADD CONSTRAINT children_parent_fk FOREIGN KEY (parent_id) REFERENCES parents(id)",
        )
        .unwrap();
        execute(
            &root,
            "ALTER TABLE children ADD CONSTRAINT children_slug_key UNIQUE (slug)",
        )
        .unwrap();
        assert!(execute(&root, "ALTER TABLE parents DROP CONSTRAINT parents_pkey").is_err());

        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(
                &root,
                "ALTER TABLE children DROP CONSTRAINT children_slug_key",
            )
            .unwrap();
        transaction.execute(&root, "ROLLBACK").unwrap();
        assert!(execute(&root, "INSERT INTO children VALUES (2, 1, 'one')").is_err());

        execute(
            &root,
            "ALTER TABLE children DROP CONSTRAINT children_slug_key",
        )
        .unwrap();
        execute(&root, "INSERT INTO children VALUES (2, 1, 'one')").unwrap();
        execute(
            &root,
            "ALTER TABLE children DROP CONSTRAINT children_parent_fk",
        )
        .unwrap();
        execute(&root, "INSERT INTO children VALUES (3, 404, 'three')").unwrap();
        execute(&root, "ALTER TABLE parents DROP CONSTRAINT parents_pkey").unwrap();
        execute(&root, "INSERT INTO parents VALUES (1)").unwrap();
        execute(&root, "INSERT INTO parents VALUES (NULL)").unwrap();
        execute(
            &root,
            "ALTER TABLE parents DROP CONSTRAINT IF EXISTS missing_constraint",
        )
        .unwrap();

        execute(&root, "CREATE TABLE parents2 (id bigint PRIMARY KEY)").unwrap();
        execute(&root, "INSERT INTO parents2 VALUES (1)").unwrap();
        execute(
            &root,
            "CREATE TABLE named_rules (id bigint, parent_id bigint, value text, CONSTRAINT named_rules_pk PRIMARY KEY (id), CONSTRAINT named_rules_fk FOREIGN KEY (parent_id) REFERENCES parents2(id), CONSTRAINT named_rules_value_key UNIQUE (value))",
        )
        .unwrap();
        execute(&root, "INSERT INTO named_rules VALUES (1, 1, 'one')").unwrap();
        execute(
            &root,
            "ALTER TABLE named_rules DROP CONSTRAINT named_rules_value_key",
        )
        .unwrap();
        execute(
            &root,
            "ALTER TABLE named_rules DROP CONSTRAINT named_rules_pk",
        )
        .unwrap();
        execute(&root, "INSERT INTO named_rules VALUES (1, 1, 'one')").unwrap();
        execute(
            &root,
            "ALTER TABLE named_rules DROP CONSTRAINT named_rules_fk",
        )
        .unwrap();
        execute(&root, "INSERT INTO named_rules VALUES (2, 404, 'two')").unwrap();

        let children = open_table(&root, "children").unwrap();
        assert_eq!(children.row_count(), 3);
        assert_eq!(children.columns[2][1], Scalar::Text("one".into()));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_not_null_and_primary_key_constraints_validate_before_publish() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE people (id bigserial PRIMARY KEY, name text NOT NULL)",
        )
        .unwrap();
        assert!(execute(&root, "INSERT INTO people DEFAULT VALUES").is_err());
        assert_eq!(open_table(&root, "people").unwrap().row_count(), 0);

        execute(&root, "INSERT INTO people (name) VALUES ('Ada'), ('Grace')").unwrap();
        assert!(execute(
            &root,
            "INSERT INTO people (id, name) VALUES (10, 'one'), (10, 'duplicate')"
        )
        .is_err());
        assert!(execute(&root, "UPDATE people SET name = NULL WHERE id = 1").is_err());
        assert!(execute(&root, "UPDATE people SET id = 2 WHERE id = 1").is_err());

        let stored = open_table(&root, "people").unwrap();
        assert_eq!(stored.row_count(), 2);
        assert_eq!(stored.columns[0], vec![Scalar::Long(1), Scalar::Long(2)]);
        assert_eq!(
            stored.columns[1],
            vec![Scalar::Text("Ada".into()), Scalar::Text("Grace".into())]
        );

        execute(
            &root,
            "CREATE TABLE memberships (member_id bigint, PRIMARY KEY (member_id))",
        )
        .unwrap();
        execute(&root, "INSERT INTO memberships (member_id) VALUES (7)").unwrap();
        assert!(execute(&root, "INSERT INTO memberships (member_id) VALUES (7)").is_err());

        execute(
            &root,
            "CREATE TABLE serials (id bigserial PRIMARY KEY, label text)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO serials (id, label) VALUES (9, 'manual')",
        )
        .unwrap();
        execute(&root, "INSERT INTO serials (label) VALUES ('generated')").unwrap();
        assert_eq!(
            open_table(&root, "serials").unwrap().columns[0],
            vec![Scalar::Long(9), Scalar::Long(10)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_constraint_violations_use_postgresql_sqlstates() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE sqlstate_parent (id bigint PRIMARY KEY)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE sqlstate_child (id bigint PRIMARY KEY, parent_id bigint NOT NULL, CONSTRAINT sqlstate_child_parent_fk FOREIGN KEY (parent_id) REFERENCES sqlstate_parent(id))",
        )
        .unwrap();
        execute(&root, "INSERT INTO sqlstate_parent VALUES (1)").unwrap();
        execute(&root, "INSERT INTO sqlstate_child VALUES (1, 1)").unwrap();

        let mut session = Session::new();
        let not_null = session
            .execute(&root, "INSERT INTO sqlstate_child VALUES (2, NULL)")
            .unwrap_err();
        assert_eq!(not_null.sqlstate.as_deref(), Some("23502"));

        let mut session = Session::new();
        let duplicate = session
            .execute(&root, "INSERT INTO sqlstate_parent VALUES (1)")
            .unwrap_err();
        assert_eq!(duplicate.sqlstate.as_deref(), Some("23505"));

        let mut session = Session::new();
        let foreign_key = session
            .execute(&root, "INSERT INTO sqlstate_child VALUES (2, 99)")
            .unwrap_err();
        assert_eq!(foreign_key.sqlstate.as_deref(), Some("23503"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_unique_constraint_validates_inserts_and_updates_but_allows_nulls() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE accounts (id bigint PRIMARY KEY, email text UNIQUE)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO accounts (id, email) VALUES (1, 'a@example.test'), (2, NULL), (3, NULL)",
        )
        .unwrap();

        assert!(execute(
            &root,
            "INSERT INTO accounts (id, email) VALUES (4, 'a@example.test')",
        )
        .is_err());
        assert!(execute(
            &root,
            "UPDATE accounts SET email = 'a@example.test' WHERE id = 2"
        )
        .is_err());
        assert_eq!(open_table(&root, "accounts").unwrap().row_count(), 3);

        execute(&root, "CREATE TABLE aliases (id bigint, name text, CONSTRAINT aliases_name_key UNIQUE (name))")
            .unwrap();
        execute(&root, "INSERT INTO aliases (id, name) VALUES (1, 'one')").unwrap();
        assert!(execute(&root, "INSERT INTO aliases (id, name) VALUES (2, 'one')").is_err());
        assert_eq!(
            open_table(&root, SCHEMA_DEFAULTS_TABLE)
                .unwrap()
                .column_index("unique"),
            Some(5)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_foreign_key_validates_mutations_and_blocks_orphaning_transactions() {
        let root = data_dir();
        execute(&root, "CREATE TABLE parents (id bigint PRIMARY KEY)").unwrap();
        execute(
            &root,
            "CREATE TABLE children (id bigint PRIMARY KEY, parent_id bigint REFERENCES parents(id))",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE tree (id bigint PRIMARY KEY, parent_id bigint REFERENCES tree(id))",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO tree (id, parent_id) VALUES (1, NULL), (2, 1)",
        )
        .unwrap();
        assert!(execute(&root, "DELETE FROM tree WHERE id = 1").is_err());
        execute(&root, "DELETE FROM tree WHERE id = 2").unwrap();
        execute(&root, "DELETE FROM tree WHERE id = 1").unwrap();
        execute(&root, "INSERT INTO parents (id) VALUES (1), (2)").unwrap();
        execute(
            &root,
            "INSERT INTO children (id, parent_id) VALUES (10, 1), (11, NULL)",
        )
        .unwrap();
        assert!(execute(
            &root,
            "INSERT INTO children (id, parent_id) VALUES (12, 99)"
        )
        .is_err());
        assert!(execute(&root, "UPDATE children SET parent_id = 99 WHERE id = 10").is_err());
        assert!(execute(&root, "DELETE FROM parents WHERE id = 1").is_err());
        assert!(execute(&root, "UPDATE parents SET id = 3 WHERE id = 1").is_err());
        assert!(execute(&root, "DROP TABLE parents").is_err());

        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        assert!(transaction
            .execute(
                &root,
                "INSERT INTO children (id, parent_id) VALUES (12, 99)",
            )
            .is_err());
        assert_eq!(transaction.status(), b'E');
        transaction.execute(&root, "COMMIT").unwrap();
        assert_eq!(transaction.status(), b'I');
        assert_eq!(open_table(&root, "children").unwrap().row_count(), 2);

        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "DELETE FROM children WHERE id = 10")
            .unwrap();
        transaction
            .execute(&root, "DELETE FROM parents WHERE id = 1")
            .unwrap();
        transaction.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(open_table(&root, "parents").unwrap().row_count(), 2);
        assert_eq!(open_table(&root, "children").unwrap().row_count(), 2);

        execute(&root, "DELETE FROM children WHERE id = 10").unwrap();
        execute(&root, "DELETE FROM parents WHERE id = 1").unwrap();
        execute(&root, "CREATE TABLE child_links (id bigint, parent_id bigint, CONSTRAINT fk_parent FOREIGN KEY (parent_id) REFERENCES parents(id))").unwrap();
        assert!(execute(
            &root,
            "INSERT INTO child_links (id, parent_id) VALUES (1, 99)"
        )
        .is_err());

        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "CREATE TABLE tx_parents (id bigint PRIMARY KEY)")
            .unwrap();
        transaction
            .execute(
                &root,
                "CREATE TABLE tx_children (id bigint, parent_id bigint REFERENCES tx_parents(id))",
            )
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO tx_parents (id) VALUES (7)")
            .unwrap();
        transaction
            .execute(
                &root,
                "INSERT INTO tx_children (id, parent_id) VALUES (8, 7)",
            )
            .unwrap();
        transaction.execute(&root, "COMMIT").unwrap();
        assert_eq!(open_table(&root, "tx_parents").unwrap().row_count(), 1);
        assert_eq!(open_table(&root, "tx_children").unwrap().row_count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn initially_deferred_foreign_keys_validate_at_transaction_commit() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE deferred_parents (id bigint PRIMARY KEY)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE deferred_children (id bigint PRIMARY KEY, parent_id bigint, CONSTRAINT deferred_children_parent_fk FOREIGN KEY (parent_id) REFERENCES deferred_parents(id) DEFERRABLE INITIALLY DEFERRED)",
        )
        .unwrap();

        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "INSERT INTO deferred_children VALUES (1, 42)")
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO deferred_parents VALUES (42)")
            .unwrap();
        transaction.execute(&root, "COMMIT").unwrap();
        assert_eq!(transaction.status(), b'I');
        assert_eq!(
            open_table(&root, "deferred_children").unwrap().row_count(),
            1
        );

        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "INSERT INTO deferred_children VALUES (2, 99)")
            .unwrap();
        assert!(transaction.execute(&root, "COMMIT").is_err());
        assert_eq!(transaction.status(), b'I');
        assert_eq!(
            open_table(&root, "deferred_children").unwrap().row_count(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn set_constraints_changes_fk_timing_and_checks_deferred_rows_retroactively() {
        let root = data_dir();
        execute(&root, "CREATE TABLE timing_parents (id bigint PRIMARY KEY)").unwrap();
        execute(
            &root,
            "CREATE TABLE timing_children (id bigint PRIMARY KEY, parent_id bigint, CONSTRAINT timing_children_parent_fk FOREIGN KEY (parent_id) REFERENCES timing_parents(id) DEFERRABLE INITIALLY IMMEDIATE)",
        )
        .unwrap();

        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(
                &root,
                "SET CONSTRAINTS public.timing_children_parent_fk DEFERRED",
            )
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO timing_children VALUES (1, 42)")
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO timing_parents VALUES (42)")
            .unwrap();
        transaction.execute(&root, "COMMIT").unwrap();
        assert_eq!(open_table(&root, "timing_children").unwrap().row_count(), 1);

        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "SET CONSTRAINTS ALL DEFERRED")
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO timing_children VALUES (2, 42)")
            .unwrap();
        transaction
            .execute(&root, "SET CONSTRAINTS timing_children_parent_fk IMMEDIATE")
            .unwrap();
        let error = transaction
            .execute(&root, "INSERT INTO timing_children VALUES (3, 99)")
            .unwrap_err();
        assert_eq!(error.sqlstate.as_deref(), Some("23503"));
        assert_eq!(transaction.status(), b'E');
        transaction.execute(&root, "ROLLBACK").unwrap();

        transaction.execute(&root, "BEGIN").unwrap();
        assert!(transaction
            .execute(&root, "INSERT INTO timing_children VALUES (2, 99)")
            .is_err());
        transaction.execute(&root, "ROLLBACK").unwrap();

        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "SET CONSTRAINTS ALL DEFERRED")
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO timing_children VALUES (2, 99)")
            .unwrap();
        let timing_table = open_table(
            transaction.transaction_root.as_ref().unwrap(),
            "timing_children",
        )
        .unwrap();
        let timing_options = load_schema_options(
            transaction.transaction_root.as_ref().unwrap(),
            "timing_children",
            &timing_table,
        )
        .unwrap();
        assert!(timing_options[1].reference_deferred);
        let immediate =
            transaction.execute(&root, "SET CONSTRAINTS timing_children_parent_fk IMMEDIATE");
        let immediate_error = immediate.unwrap_err();
        assert_eq!(immediate_error.sqlstate.as_deref(), Some("23503"));
        assert_eq!(transaction.status(), b'E');
        let aborted = transaction
            .execute(&root, "SELECT id FROM timing_children")
            .unwrap_err();
        assert_eq!(aborted.sqlstate.as_deref(), Some("25P02"));
        transaction.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(open_table(&root, "timing_children").unwrap().row_count(), 1);
        transaction.execute(&root, "BEGIN").unwrap();
        assert!(transaction
            .execute(
                &root,
                "SET CONSTRAINTS other_schema.timing_children_parent_fk DEFERRED",
            )
            .is_err());
        assert_eq!(transaction.status(), b'E');
        transaction.execute(&root, "ROLLBACK").unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn initially_deferred_unique_constraint_allows_temporary_duplicates_until_commit() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE deferred_unique_rows (id bigint, marker bigint, CONSTRAINT deferred_unique_rows_id_key UNIQUE (id) DEFERRABLE INITIALLY DEFERRED)",
        )
        .unwrap();

        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        assert!(insert_row_write_lock_targets(
            transaction.transaction_root.as_deref().unwrap(),
            &root,
            "INSERT INTO deferred_unique_rows VALUES (1, 10)",
        )
        .is_empty());
        transaction
            .execute(&root, "INSERT INTO deferred_unique_rows VALUES (1, 10)")
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO deferred_unique_rows VALUES (1, 20)")
            .unwrap();
        transaction
            .execute(&root, "DELETE FROM deferred_unique_rows WHERE marker = 20")
            .unwrap();
        transaction.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "deferred_unique_rows")
                .unwrap()
                .row_count(),
            1
        );

        execute(
            &root,
            "CREATE TABLE deferred_pk_rows (a bigint, b bigint, marker bigint, CONSTRAINT deferred_pk_rows_pkey PRIMARY KEY (a, b) DEFERRABLE INITIALLY DEFERRED)",
        )
        .unwrap();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "INSERT INTO deferred_pk_rows VALUES (1, 2, 10)")
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO deferred_pk_rows VALUES (1, 2, 20)")
            .unwrap();
        transaction
            .execute(&root, "DELETE FROM deferred_pk_rows WHERE marker = 20")
            .unwrap();
        transaction.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "deferred_pk_rows").unwrap().row_count(),
            1
        );

        execute(
            &root,
            "CREATE TABLE switched_unique_rows (id bigint, marker bigint, CONSTRAINT switched_unique_rows_id_key UNIQUE (id) DEFERRABLE INITIALLY IMMEDIATE)",
        )
        .unwrap();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(
                &root,
                "SET CONSTRAINTS public.switched_unique_rows_id_key DEFERRED",
            )
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO switched_unique_rows VALUES (1, 10)")
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO switched_unique_rows VALUES (1, 20)")
            .unwrap();
        transaction
            .execute(&root, "DELETE FROM switched_unique_rows WHERE marker = 20")
            .unwrap();
        transaction
            .execute(
                &root,
                "SET CONSTRAINTS switched_unique_rows_id_key IMMEDIATE",
            )
            .unwrap();
        transaction.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "switched_unique_rows")
                .unwrap()
                .row_count(),
            1
        );

        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "SET CONSTRAINTS ALL DEFERRED")
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO switched_unique_rows VALUES (3, 30)")
            .unwrap();
        transaction
            .execute(
                &root,
                "SET CONSTRAINTS switched_unique_rows_id_key IMMEDIATE",
            )
            .unwrap();
        let error = transaction
            .execute(&root, "INSERT INTO switched_unique_rows VALUES (3, 40)")
            .unwrap_err();
        assert_eq!(error.sqlstate.as_deref(), Some("23505"));
        assert_eq!(transaction.status(), b'E');
        transaction.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(
            open_table(&root, "switched_unique_rows")
                .unwrap()
                .row_count(),
            1
        );

        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "SET CONSTRAINTS ALL DEFERRED")
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO switched_unique_rows VALUES (3, 30)")
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO switched_unique_rows VALUES (3, 40)")
            .unwrap();
        assert!(transaction
            .execute(
                &root,
                "SET CONSTRAINTS switched_unique_rows_id_key IMMEDIATE",
            )
            .is_err());
        assert_eq!(transaction.status(), b'E');
        transaction.execute(&root, "ROLLBACK").unwrap();

        execute(
            &root,
            "CREATE TABLE altered_unique_rows (id bigint, marker bigint)",
        )
        .unwrap();
        execute(
            &root,
            "ALTER TABLE altered_unique_rows ADD CONSTRAINT altered_unique_rows_id_key UNIQUE (id) DEFERRABLE INITIALLY DEFERRED",
        )
        .unwrap();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "INSERT INTO altered_unique_rows VALUES (1, 10)")
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO altered_unique_rows VALUES (1, 20)")
            .unwrap();
        transaction
            .execute(&root, "DELETE FROM altered_unique_rows WHERE marker = 20")
            .unwrap();
        transaction.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "altered_unique_rows")
                .unwrap()
                .row_count(),
            1
        );

        execute(
            &root,
            "CREATE TABLE inline_deferred_unique_rows (id bigint CONSTRAINT inline_deferred_unique_key UNIQUE DEFERRABLE INITIALLY DEFERRED, marker bigint)",
        )
        .unwrap();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(
                &root,
                "INSERT INTO inline_deferred_unique_rows VALUES (1, 10)",
            )
            .unwrap();
        transaction
            .execute(
                &root,
                "INSERT INTO inline_deferred_unique_rows VALUES (1, 20)",
            )
            .unwrap();
        transaction
            .execute(
                &root,
                "DELETE FROM inline_deferred_unique_rows WHERE marker = 20",
            )
            .unwrap();
        transaction.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "inline_deferred_unique_rows")
                .unwrap()
                .row_count(),
            1
        );

        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "INSERT INTO deferred_unique_rows VALUES (2, 30)")
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO deferred_unique_rows VALUES (2, 40)")
            .unwrap();
        assert!(transaction.execute(&root, "COMMIT").is_err());
        assert_eq!(transaction.status(), b'I');
        assert_eq!(
            open_table(&root, "deferred_unique_rows")
                .unwrap()
                .row_count(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn initially_deferred_unique_constraint_is_checked_at_commit() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE deferred_commit_unique (id bigint, CONSTRAINT deferred_commit_unique_key UNIQUE (id) DEFERRABLE INITIALLY DEFERRED)",
        )
        .unwrap();
        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "INSERT INTO deferred_commit_unique VALUES (1)")
            .unwrap();
        transaction
            .execute(&root, "INSERT INTO deferred_commit_unique VALUES (1)")
            .unwrap();
        let error = transaction.execute(&root, "COMMIT").unwrap_err();
        assert_eq!(error.sqlstate.as_deref(), Some("23505"));
        assert_eq!(transaction.status(), b'I');
        assert_eq!(
            open_table(&root, "deferred_commit_unique")
                .unwrap()
                .row_count(),
            0
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_deferred_unique_inserts_are_checked_at_commit() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE concurrent_deferred_unique (id bigint, marker bigint, CONSTRAINT concurrent_deferred_unique_key UNIQUE (id) DEFERRABLE INITIALLY DEFERRED)",
        )
        .unwrap();
        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "INSERT INTO concurrent_deferred_unique VALUES (1, 10)",
            )
            .unwrap();
        second
            .execute(
                &root,
                "INSERT INTO concurrent_deferred_unique VALUES (1, 20)",
            )
            .unwrap();

        first.execute(&root, "COMMIT").unwrap();
        let error = second.execute(&root, "COMMIT").unwrap_err();
        assert_eq!(error.sqlstate.as_deref(), Some("23505"));
        assert_eq!(second.status(), b'I');
        let table = open_table(&root, "concurrent_deferred_unique").unwrap();
        assert_eq!(table.row_count(), 1);
        assert_eq!(table.columns[1], vec![Scalar::Long(10)]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_deferred_foreign_key_is_checked_at_commit() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE deferred_fk_parent (id bigint PRIMARY KEY); CREATE TABLE deferred_fk_child (id bigint PRIMARY KEY, parent_id bigint, CONSTRAINT deferred_fk_child_parent FOREIGN KEY (parent_id) REFERENCES deferred_fk_parent(id) DEFERRABLE INITIALLY DEFERRED); INSERT INTO deferred_fk_parent VALUES (1)",
        )
        .unwrap();
        let mut deleting = Session::new();
        let mut inserting = Session::new();
        deleting.execute(&root, "BEGIN").unwrap();
        inserting.execute(&root, "BEGIN").unwrap();
        deleting
            .execute(&root, "DELETE FROM deferred_fk_parent WHERE id = 1")
            .unwrap();
        inserting
            .execute(&root, "INSERT INTO deferred_fk_child VALUES (10, 1)")
            .unwrap();

        deleting.execute(&root, "COMMIT").unwrap();
        let error = inserting.execute(&root, "COMMIT").unwrap_err();
        assert_eq!(error.sqlstate.as_deref(), Some("23503"));
        assert_eq!(inserting.status(), b'I');
        assert_eq!(
            open_table(&root, "deferred_fk_parent").unwrap().row_count(),
            0
        );
        assert_eq!(
            open_table(&root, "deferred_fk_child").unwrap().row_count(),
            0
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn foreign_key_cascade_actions_apply_recursively_and_rollback_atomically() {
        let root = data_dir();
        execute(
            &root,
            "BEGIN; CREATE TABLE parents (id bigint PRIMARY KEY); CREATE TABLE children (id bigint PRIMARY KEY, parent_id bigint, CONSTRAINT children_parent_fk FOREIGN KEY (parent_id) REFERENCES parents(id) ON DELETE CASCADE ON UPDATE CASCADE); CREATE TABLE grandchildren (id bigint PRIMARY KEY, child_id bigint REFERENCES children(id) ON DELETE CASCADE ON UPDATE CASCADE); INSERT INTO parents VALUES (1), (2); INSERT INTO children VALUES (10, 1), (20, 2); INSERT INTO grandchildren VALUES (100, 10), (200, 20); COMMIT",
        )
        .unwrap();
        assert!(execute(
            &root,
            "CREATE TABLE unsupported_action (id bigint REFERENCES parents(id) ON DELETE SET NULL)",
        )
        .is_err());

        execute(&root, "UPDATE parents SET id = 22 WHERE id = 2").unwrap();
        assert_eq!(
            open_table(&root, "children").unwrap().columns[1],
            vec![Scalar::Long(1), Scalar::Long(22)]
        );
        execute(&root, "UPDATE children SET id = 220 WHERE id = 20").unwrap();
        assert_eq!(
            open_table(&root, "grandchildren").unwrap().columns[1],
            vec![Scalar::Long(10), Scalar::Long(220)]
        );
        execute(
            &root,
            "CREATE TABLE audit_links (id bigint PRIMARY KEY, child_id bigint REFERENCES children(id))",
        )
        .unwrap();
        execute(&root, "INSERT INTO audit_links VALUES (1, 220)").unwrap();
        assert!(execute(&root, "DELETE FROM parents WHERE id = 22").is_err());
        assert_eq!(open_table(&root, "parents").unwrap().row_count(), 2);
        assert_eq!(open_table(&root, "children").unwrap().row_count(), 2);
        assert_eq!(open_table(&root, "grandchildren").unwrap().row_count(), 2);
        execute(&root, "DELETE FROM audit_links").unwrap();
        execute(
            &root,
            "CREATE TABLE alter_children (id bigint PRIMARY KEY, parent_id bigint)",
        )
        .unwrap();
        execute(
            &root,
            "ALTER TABLE alter_children ADD CONSTRAINT alter_children_parent_fk FOREIGN KEY (parent_id) REFERENCES parents(id) ON DELETE CASCADE ON UPDATE CASCADE",
        )
        .unwrap();
        execute(&root, "INSERT INTO alter_children VALUES (30, 1)").unwrap();

        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "UPDATE parents SET id = 23 WHERE id = 22")
            .unwrap();
        assert_eq!(
            transaction
                .execute(&root, "SELECT parent_id FROM children WHERE id = 220")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(23)]]
        );
        transaction.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(
            open_table(&root, "parents").unwrap().columns[0][1],
            Scalar::Long(22)
        );
        assert_eq!(
            open_table(&root, "children").unwrap().columns[1][1],
            Scalar::Long(22)
        );

        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(&root, "DELETE FROM parents WHERE id = 22")
            .unwrap();
        assert_eq!(
            transaction
                .execute(&root, "SELECT count() FROM grandchildren")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(1)]]
        );
        transaction.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(open_table(&root, "grandchildren").unwrap().row_count(), 2);

        execute(
            &root,
            "ALTER TABLE alter_children DROP CONSTRAINT alter_children_parent_fk",
        )
        .unwrap();
        execute(&root, "DELETE FROM parents WHERE id = 1").unwrap();
        assert_eq!(open_table(&root, "alter_children").unwrap().row_count(), 1);
        execute(&root, "DROP TABLE alter_children").unwrap();
        execute(&root, "DELETE FROM parents").unwrap();
        assert_eq!(open_table(&root, "children").unwrap().row_count(), 0);
        assert_eq!(open_table(&root, "grandchildren").unwrap().row_count(), 0);
        assert!(open_table(&root, "alter_children").is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn composite_foreign_keys_validate_tuples_and_cascade_as_a_unit() {
        let root = data_dir();
        execute(&root, "BEGIN; CREATE TABLE composite_parent (a bigint, b bigint, label text, CONSTRAINT composite_parent_pk PRIMARY KEY (a, b)); CREATE TABLE composite_child (id bigint PRIMARY KEY, x bigint, y bigint, CONSTRAINT composite_child_fk FOREIGN KEY (x, y) REFERENCES composite_parent(a, b) ON DELETE CASCADE ON UPDATE CASCADE); INSERT INTO composite_parent VALUES (1, 10, 'one'), (1, 20, 'two'), (2, 10, 'three'); INSERT INTO composite_child VALUES (100, 1, 10), (200, 1, 20), (300, 2, 10); COMMIT").unwrap();
        assert!(execute(&root, "INSERT INTO composite_child VALUES (400, 1, 30)").is_err());
        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        transaction
            .execute(
                &root,
                "UPDATE composite_parent SET b = 11 WHERE a = 1 AND b = 10",
            )
            .unwrap();
        assert_eq!(
            transaction
                .execute(&root, "SELECT y FROM composite_child WHERE id = 100")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(11)]]
        );
        transaction.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(
            open_table(&root, "composite_child").unwrap().columns[2][0],
            Scalar::Long(10)
        );

        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        assert!(transaction
            .execute(&root, "INSERT INTO composite_child VALUES (400, 1, 30)")
            .is_err());
        assert_eq!(transaction.status(), b'E');
        transaction.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(open_table(&root, "composite_child").unwrap().row_count(), 3);

        execute(
            &root,
            "UPDATE composite_parent SET b = 11 WHERE a = 1 AND b = 10",
        )
        .unwrap();
        assert_eq!(
            open_table(&root, "composite_child").unwrap().columns[2],
            vec![Scalar::Long(11), Scalar::Long(20), Scalar::Long(10)]
        );
        execute(&root, "DELETE FROM composite_parent WHERE a = 1 AND b = 20").unwrap();
        let child = open_table(&root, "composite_child").unwrap();
        assert_eq!(child.columns[0], vec![Scalar::Long(100), Scalar::Long(300)]);
        assert_eq!(child.columns[1], vec![Scalar::Long(1), Scalar::Long(2)]);

        execute(&root, "CREATE TABLE altered_parent (a bigint, b bigint)").unwrap();
        execute(&root, "INSERT INTO altered_parent VALUES (5, 6)").unwrap();
        execute(
            &root,
            "ALTER TABLE altered_parent ADD CONSTRAINT altered_parent_pk PRIMARY KEY (a, b)",
        )
        .unwrap();
        execute(&root, "CREATE TABLE altered_child (x bigint, y bigint)").unwrap();
        execute(&root, "ALTER TABLE altered_child ADD CONSTRAINT altered_child_fk FOREIGN KEY (x, y) REFERENCES altered_parent(a, b)").unwrap();
        execute(&root, "INSERT INTO altered_child VALUES (5, 6)").unwrap();
        assert!(execute(&root, "INSERT INTO altered_child VALUES (5, 7)").is_err());
        execute(
            &root,
            "ALTER TABLE altered_child DROP CONSTRAINT altered_child_fk",
        )
        .unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cascade_propagates_more_than_one_hundred_thousand_rows() {
        let count = 100_001;
        let mut rows = (0..count)
            .map(|id| vec![Scalar::Long(id as i64), Scalar::Long(7)])
            .collect::<Vec<_>>();
        let values_before = rows.iter().map(|row| row[1].clone()).collect::<Vec<_>>();
        let mut removed_rows = vec![false; rows.len()];
        let changes = apply_cascade_to_matching_rows(
            &mut rows,
            &values_before,
            &mut removed_rows,
            1,
            &Scalar::Long(7),
            Some(&Scalar::Long(8)),
        );
        assert_eq!(changes.len(), count);
        assert!(rows.iter().all(|row| row[1] == Scalar::Long(8)));
    }

    #[test]
    fn schema_catalog_upgrade_preserves_existing_native_defaults() {
        let root = data_dir();
        create_table(
            &root,
            SCHEMA_DEFAULTS_TABLE,
            &[
                ColumnDefinition {
                    name: "table_name".into(),
                    type_tag: qdb_types::TAG_STRING,
                },
                ColumnDefinition {
                    name: "column_name".into(),
                    type_tag: qdb_types::TAG_STRING,
                },
                ColumnDefinition {
                    name: "default_expr".into(),
                    type_tag: qdb_types::TAG_STRING,
                },
            ],
        )
        .unwrap();
        append_fixed_row(
            &root,
            SCHEMA_DEFAULTS_TABLE,
            &[
                Scalar::Text("legacy".into()),
                Scalar::Text("title".into()),
                Scalar::Text("'retained'".into()),
            ],
        )
        .unwrap();

        execute(
            &root,
            "CREATE TABLE fresh (id bigserial PRIMARY KEY, title text NOT NULL)",
        )
        .unwrap();
        execute(&root, "CREATE TABLE legacy (id bigserial, title text)").unwrap();
        let inserted = execute(&root, "INSERT INTO legacy DEFAULT VALUES RETURNING title").unwrap();
        assert_eq!(inserted.rows, vec![vec![Scalar::Text("retained".into())]]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn schema_catalog_upgrade_from_five_columns_preserves_constraints() {
        let root = data_dir();
        create_table(
            &root,
            SCHEMA_DEFAULTS_TABLE,
            &[
                ColumnDefinition {
                    name: "table_name".into(),
                    type_tag: qdb_types::TAG_STRING,
                },
                ColumnDefinition {
                    name: "column_name".into(),
                    type_tag: qdb_types::TAG_STRING,
                },
                ColumnDefinition {
                    name: "default_expr".into(),
                    type_tag: qdb_types::TAG_STRING,
                },
                ColumnDefinition {
                    name: "not_null".into(),
                    type_tag: qdb_types::TAG_BOOLEAN,
                },
                ColumnDefinition {
                    name: "primary_key".into(),
                    type_tag: qdb_types::TAG_BOOLEAN,
                },
            ],
        )
        .unwrap();
        append_fixed_row(
            &root,
            SCHEMA_DEFAULTS_TABLE,
            &[
                Scalar::Text("legacy".into()),
                Scalar::Text("value".into()),
                Scalar::Text("@QDBMETA1|'kept'".into()),
                Scalar::Boolean(true),
                Scalar::Boolean(false),
            ],
        )
        .unwrap();
        create_table(
            &root,
            "legacy",
            &[ColumnDefinition {
                name: "value".into(),
                type_tag: qdb_types::TAG_STRING,
            }],
        )
        .unwrap();

        execute(&root, "CREATE TABLE fresh (id bigint UNIQUE)").unwrap();
        assert!(execute(&root, "INSERT INTO legacy (value) VALUES (NULL)").is_err());
        let inserted = execute(&root, "INSERT INTO legacy DEFAULT VALUES RETURNING value").unwrap();
        assert_eq!(inserted.rows, vec![vec![Scalar::Text("kept".into())]]);
        assert_eq!(
            open_table(&root, SCHEMA_DEFAULTS_TABLE)
                .unwrap()
                .meta
                .columns
                .len(),
            7
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn schema_catalog_upgrade_from_six_columns_preserves_unique_constraints() {
        let root = data_dir();
        create_table(
            &root,
            SCHEMA_DEFAULTS_TABLE,
            &[
                ColumnDefinition {
                    name: "table_name".into(),
                    type_tag: qdb_types::TAG_STRING,
                },
                ColumnDefinition {
                    name: "column_name".into(),
                    type_tag: qdb_types::TAG_STRING,
                },
                ColumnDefinition {
                    name: "default_expr".into(),
                    type_tag: qdb_types::TAG_STRING,
                },
                ColumnDefinition {
                    name: "not_null".into(),
                    type_tag: qdb_types::TAG_BOOLEAN,
                },
                ColumnDefinition {
                    name: "primary_key".into(),
                    type_tag: qdb_types::TAG_BOOLEAN,
                },
                ColumnDefinition {
                    name: "unique".into(),
                    type_tag: qdb_types::TAG_BOOLEAN,
                },
            ],
        )
        .unwrap();
        append_fixed_row(
            &root,
            SCHEMA_DEFAULTS_TABLE,
            &[
                Scalar::Text("legacy".into()),
                Scalar::Text("name".into()),
                Scalar::Text("@QDBMETA1|".into()),
                Scalar::Boolean(false),
                Scalar::Boolean(false),
                Scalar::Boolean(true),
            ],
        )
        .unwrap();
        create_table(
            &root,
            "legacy",
            &[ColumnDefinition {
                name: "name".into(),
                type_tag: qdb_types::TAG_STRING,
            }],
        )
        .unwrap();

        execute(&root, "CREATE TABLE fresh (id bigint UNIQUE)").unwrap();
        execute(&root, "INSERT INTO legacy (name) VALUES ('one')").unwrap();
        assert!(execute(&root, "INSERT INTO legacy (name) VALUES ('one')").is_err());
        assert_eq!(
            open_table(&root, SCHEMA_DEFAULTS_TABLE)
                .unwrap()
                .meta
                .columns
                .len(),
            7
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn generated_bigserial_id_is_not_reused_after_deleting_the_last_row() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE posts (id bigserial PRIMARY KEY, title text)",
        )
        .unwrap();
        let first = execute(
            &root,
            "INSERT INTO posts (title) VALUES ('first') RETURNING id",
        )
        .unwrap();
        assert_eq!(first.rows, vec![vec![Scalar::Long(1)]]);

        execute(&root, "DELETE FROM posts WHERE id = 1").unwrap();
        let second = execute(
            &root,
            "INSERT INTO posts (title) VALUES ('second') RETURNING id",
        )
        .unwrap();
        assert_eq!(second.rows.len(), 1);
        assert!(matches!(second.rows[0].as_slice(), [Scalar::Long(id)] if *id > 1));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn seawater_record_demo_crud_contract_runs_on_native_tables() {
        let root = data_dir();
        execute(
            &root,
            "DROP TABLE IF EXISTS rd_comments; DROP TABLE IF EXISTS rd_articles",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE rd_articles (id bigserial PRIMARY KEY, title text NOT NULL, slug text, views bigint, price numeric, published boolean DEFAULT false, created_at timestamptz DEFAULT now(), updated_at timestamptz DEFAULT now())",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE rd_comments (id bigserial PRIMARY KEY, article_id bigint, body text)",
        )
        .unwrap();

        for (title, slug) in [("Primero", "primero"), ("Segundo", "segundo")] {
            let sql = format!(
                "WITH w AS (INSERT INTO \"rd_articles\" (\"title\", \"slug\", \"views\", \"price\") VALUES ('{title}', '{slug}', NULL, 9.50) RETURNING *) SELECT to_jsonb(w)::text FROM w"
            );
            let inserted = execute(&root, &sql).unwrap();
            assert_eq!(inserted.rows.len(), 1);
            assert!(matches!(&inserted.rows[0][0], Scalar::Text(json) if json.contains("\"id\"")));
        }

        let found = execute(
            &root,
            "SELECT to_jsonb(t)::text FROM (SELECT * FROM \"rd_articles\" WHERE \"id\" = 1 LIMIT 1) t",
        )
        .unwrap();
        assert!(
            matches!(&found.rows[0][0], Scalar::Text(json) if json.contains("\"title\":\"Primero\""))
        );
        let updated = execute(
            &root,
            "WITH w AS (UPDATE \"rd_articles\" SET \"title\" = 'Primero editado', \"updated_at\" = now() WHERE id = 1 RETURNING *) SELECT to_jsonb(w)::text FROM w",
        )
        .unwrap();
        assert!(
            matches!(&updated.rows[0][0], Scalar::Text(json) if json.contains("Primero editado"))
        );

        execute(
            &root,
            "INSERT INTO \"rd_comments\" (\"article_id\", \"body\") VALUES (1, 'uno'), (1, 'dos')",
        )
        .unwrap();
        let has_many = execute(
            &root,
            "SELECT coalesce(jsonb_agg(t), '[]'::jsonb)::text FROM (SELECT t.* FROM \"rd_comments\" t WHERE t.\"article_id\" = 1) t",
        )
        .unwrap();
        assert!(
            matches!(&has_many.rows[0][0], Scalar::Text(json) if json.contains("\"body\":\"dos\""))
        );
        let belongs_to = execute(
            &root,
            "SELECT to_jsonb(t)::text FROM (SELECT * FROM \"rd_articles\" WHERE \"id\" = 1 LIMIT 1) t",
        )
        .unwrap();
        assert!(
            matches!(&belongs_to.rows[0][0], Scalar::Text(json) if json.contains("Primero editado"))
        );

        let count = execute(
            &root,
            "SELECT count(*) FROM \"rd_articles\" t WHERE t.\"slug\" = 'segundo'",
        )
        .unwrap();
        assert_eq!(count.rows[0][0], Scalar::Long(1));
        let pluck = execute(
            &root,
            "SELECT coalesce(jsonb_agg(x.\"title\"), '[]'::jsonb)::text FROM (SELECT t.* FROM \"rd_articles\" t ORDER BY t.\"id\" ASC) x",
        )
        .unwrap();
        assert!(
            matches!(&pluck.rows[0][0], Scalar::Text(json) if json == "[\"Primero editado\",\"Segundo\"]")
        );
        let with_many = execute(
            &root,
            "SELECT to_jsonb(t)::text FROM (SELECT t.*, coalesce((SELECT jsonb_agg(c) FROM \"rd_comments\" c WHERE c.\"article_id\" = t.id), '[]'::jsonb) AS \"comments\" FROM \"rd_articles\" t WHERE t.\"id\" = 1 LIMIT 1) t",
        )
        .unwrap();
        assert!(
            matches!(&with_many.rows[0][0], Scalar::Text(json) if json.contains("\"comments\":[{"))
        );
        let page = execute(
            &root,
            "SELECT coalesce(jsonb_agg(t), '[]'::jsonb)::text FROM (SELECT t.* FROM \"rd_articles\" t ORDER BY t.\"id\" ASC LIMIT 1 OFFSET 1) t",
        )
        .unwrap();
        assert!(matches!(&page.rows[0][0], Scalar::Text(json) if json.contains("Segundo")));

        let updated_all = execute(
            &root,
            "UPDATE \"rd_articles\" SET \"published\" = true WHERE \"id\" > 0",
        )
        .unwrap();
        assert_eq!(updated_all.rows.len(), 2);
        let published = execute(
            &root,
            "SELECT count(*) FROM \"rd_articles\" t WHERE t.\"published\" = true",
        )
        .unwrap();
        assert_eq!(published.rows[0][0], Scalar::Long(2));

        let mut session = Session::new();
        session.execute(&root, "BEGIN").unwrap();
        session
            .execute(&root, "DELETE FROM \"rd_articles\" WHERE id = 2")
            .unwrap();
        let during = session
            .execute(&root, "SELECT count(*) FROM rd_articles")
            .unwrap();
        assert_eq!(during.rows[0][0], Scalar::Long(1));
        session.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(open_table(&root, "rd_articles").unwrap().row_count(), 2);

        let destroyed = execute(&root, "DELETE FROM \"rd_articles\" WHERE id = 2").unwrap();
        assert_eq!(destroyed.rows.len(), 1);
        let deleted_comments = execute(&root, "DELETE FROM \"rd_comments\"").unwrap();
        assert_eq!(deleted_comments.rows.len(), 2);
        execute(
            &root,
            "DROP TABLE \"rd_comments\"; DROP TABLE \"rd_articles\"",
        )
        .unwrap();
        assert!(open_table(&root, "rd_articles").is_err());
        assert!(open_table(&root, "rd_comments").is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn simple_query_batches_are_implicit_transactions() {
        let root = data_dir();
        execute(&root, "CREATE TABLE implicit_rows (id bigint PRIMARY KEY)").unwrap();
        let mut session = Session::new();

        assert!(session
            .execute(
                &root,
                "INSERT INTO implicit_rows VALUES (1); INSERT INTO implicit_rows VALUES (1); INSERT INTO implicit_rows VALUES (2)",
            )
            .is_err());
        assert_eq!(session.status(), b'I');
        assert_eq!(open_table(&root, "implicit_rows").unwrap().row_count(), 0);

        let result = session
            .execute(
                &root,
                "INSERT INTO implicit_rows VALUES (3); INSERT INTO implicit_rows VALUES (4); SELECT count(*) FROM implicit_rows",
            )
            .unwrap();
        assert_eq!(result.rows, vec![vec![Scalar::Long(2)]]);
        assert_eq!(session.status(), b'I');
        assert_eq!(open_table(&root, "implicit_rows").unwrap().row_count(), 2);

        assert!(session
            .execute(
                &root,
                "SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY; INSERT INTO implicit_rows VALUES (5); INSERT INTO implicit_rows VALUES (5)",
            )
            .is_err());
        assert_eq!(session.status(), b'I');
        session.execute(&root, "BEGIN").unwrap();
        session
            .execute(&root, "INSERT INTO implicit_rows VALUES (5)")
            .unwrap();
        session.execute(&root, "COMMIT").unwrap();
        assert_eq!(open_table(&root, "implicit_rows").unwrap().row_count(), 3);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn migration_transaction_commit_and_rollback_are_atomic() {
        let root = data_dir();
        execute(&root, "BEGIN; CREATE TABLE committed (id bigserial, title text); INSERT INTO committed (title) VALUES ('ok'); COMMIT").unwrap();
        assert_eq!(open_table(&root, "committed").unwrap().row_count(), 1);

        execute(
            &root,
            "BEGIN; CREATE TABLE discarded (id bigserial); ROLLBACK",
        )
        .unwrap();
        assert!(!root.join("db/discarded").exists());

        let failed = execute(&root, "BEGIN; CREATE TABLE must_rollback (id bigserial); INSERT INTO missing (id) VALUES (1); COMMIT");
        assert!(failed.is_err());
        assert!(!root.join("db/must_rollback").exists());
        assert_eq!(open_table(&root, "committed").unwrap().row_count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn savepoints_restore_nested_transaction_state_and_recover_failed_statements() {
        let root = data_dir();
        execute(&root, "CREATE TABLE savepoint_rows (id bigint PRIMARY KEY)").unwrap();
        let mut session = Session::new();
        session.execute(&root, "BEGIN").unwrap();
        session
            .execute(&root, "INSERT INTO savepoint_rows VALUES (1)")
            .unwrap();
        session.execute(&root, "SAVEPOINT outer_mark").unwrap();
        session
            .execute(&root, "INSERT INTO savepoint_rows VALUES (2)")
            .unwrap();
        session.execute(&root, "SAVEPOINT inner_mark").unwrap();
        session
            .execute(&root, "INSERT INTO savepoint_rows VALUES (3)")
            .unwrap();
        session
            .execute(&root, "ROLLBACK TO SAVEPOINT outer_mark")
            .unwrap();
        assert_eq!(session.status(), b'T');
        assert_eq!(
            session
                .execute(&root, "SELECT id FROM savepoint_rows ORDER BY id")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(1)]]
        );
        session
            .execute(&root, "INSERT INTO savepoint_rows VALUES (4)")
            .unwrap();
        session
            .execute(&root, "RELEASE SAVEPOINT outer_mark")
            .unwrap();
        session.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "savepoint_rows").unwrap().columns[0],
            vec![Scalar::Long(1), Scalar::Long(4)]
        );

        let mut session = Session::new();
        session.execute(&root, "BEGIN").unwrap();
        session.execute(&root, "SAVEPOINT recover_error").unwrap();
        assert!(session
            .execute(&root, "INSERT INTO savepoint_rows VALUES (1)")
            .is_err());
        assert_eq!(session.status(), b'E');
        session.execute(&root, "ROLLBACK TO recover_error").unwrap();
        assert_eq!(session.status(), b'T');
        session
            .execute(&root, "INSERT INTO savepoint_rows VALUES (5)")
            .unwrap();
        session.execute(&root, "COMMIT").unwrap();

        execute(&root, "BEGIN; SAVEPOINT batch_mark; INSERT INTO savepoint_rows VALUES (6); ROLLBACK TO batch_mark; INSERT INTO savepoint_rows VALUES (7); COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "savepoint_rows").unwrap().columns[0],
            vec![
                Scalar::Long(1),
                Scalar::Long(4),
                Scalar::Long(5),
                Scalar::Long(7)
            ]
        );
        execute(
            &root,
            "START TRANSACTION; INSERT INTO savepoint_rows VALUES (8); ABORT",
        )
        .unwrap();
        assert_eq!(open_table(&root, "savepoint_rows").unwrap().row_count(), 4);
        execute(
            &root,
            "START TRANSACTION; INSERT INTO savepoint_rows VALUES (8); END",
        )
        .unwrap();
        assert_eq!(open_table(&root, "savepoint_rows").unwrap().row_count(), 5);
        assert!(execute(&root, "SAVEPOINT outside_transaction").is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn committed_transaction_batch_returns_rows_from_last_returning_statement() {
        let root = data_dir();
        let result = execute(
            &root,
            "BEGIN; CREATE TABLE posts (id bigserial, title text); INSERT INTO posts (title) VALUES ('committed') RETURNING id, title; COMMIT",
        )
        .unwrap();
        assert_eq!(result.columns, vec!["id", "title"]);
        assert_eq!(
            result.rows,
            vec![vec![Scalar::Long(1), Scalar::Text("committed".into())]]
        );
        assert_eq!(open_table(&root, "posts").unwrap().row_count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recovery_removes_abandoned_native_transaction_snapshot() {
        let root = data_dir();
        execute(&root, "CREATE TABLE posts (id bigserial, title text)").unwrap();
        execute(&root, "INSERT INTO posts (title) VALUES ('committed')").unwrap();
        let orphan = root.join(".qdb-rust-txn-stage-abandoned");
        copy_native_tree(&root.join("db"), &orphan.join("db")).unwrap();

        let result = execute(&root, "SELECT count(*) FROM posts").unwrap();
        assert_eq!(result.rows, vec![vec![Scalar::Long(1)]]);
        assert!(!orphan.exists());
        assert_eq!(open_table(&root, "posts").unwrap().row_count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn drop_table_removes_native_table_and_if_exists_is_idempotent() {
        let root = data_dir();
        execute(&root, "CREATE TABLE posts (id bigserial, title text)").unwrap();
        execute(&root, "INSERT INTO posts (title) VALUES ('hello')").unwrap();

        execute(&root, "DROP TABLE posts").unwrap();
        assert!(!root.join("db/posts").exists());
        execute(&root, "DROP TABLE IF EXISTS posts").unwrap();
        assert!(open_table(&root, "posts").is_err());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_transaction_requires_rollback_and_releases_session_state() {
        let root = data_dir();
        execute(&root, "CREATE TABLE posts (id bigserial, title text)").unwrap();
        execute(&root, "INSERT INTO posts (title) VALUES ('committed')").unwrap();

        let mut session = Session::new();
        session.execute(&root, "BEGIN").unwrap();
        session
            .execute(&root, "INSERT INTO posts (title) VALUES ('pending')")
            .unwrap();
        assert!(session
            .execute(&root, "INSERT INTO missing (title) VALUES ('failure')")
            .is_err());
        assert_eq!(session.status(), b'E');
        let aborted_error = session.execute(&root, "SELECT * FROM posts").unwrap_err();
        assert_eq!(aborted_error.sqlstate.as_deref(), Some("25P02"));
        session.execute(&root, "COMMIT").unwrap();
        assert_eq!(session.status(), b'I');
        assert_eq!(open_table(&root, "posts").unwrap().row_count(), 1);

        session.execute(&root, "BEGIN").unwrap();
        session
            .execute(&root, "INSERT INTO posts (title) VALUES ('after rollback')")
            .unwrap();
        session.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(session.status(), b'I');
        assert_eq!(open_table(&root, "posts").unwrap().row_count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dropping_session_discards_uncommitted_native_snapshot_and_releases_lock() {
        let root = data_dir();
        execute(&root, "CREATE TABLE posts (id bigserial, title text)").unwrap();
        {
            let mut session = Session::new();
            session.execute(&root, "BEGIN").unwrap();
            session
                .execute(&root, "INSERT INTO posts (title) VALUES ('pending')")
                .unwrap();
            assert_eq!(session.status(), b'T');
        }
        assert_eq!(open_table(&root, "posts").unwrap().row_count(), 0);
        execute(&root, "INSERT INTO posts (title) VALUES ('committed')").unwrap();
        assert_eq!(open_table(&root, "posts").unwrap().row_count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_reader_sees_committed_snapshot_during_open_transaction() {
        use std::sync::mpsc;
        use std::time::Duration;

        let root = data_dir();
        execute(&root, "CREATE TABLE posts (id bigserial, title text)").unwrap();
        let mut writer = Session::new();
        writer.execute(&root, "BEGIN").unwrap();
        writer
            .execute(&root, "INSERT INTO posts (title) VALUES ('pending')")
            .unwrap();

        let reader_root = root.clone();
        let (started_tx, started_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = execute(&reader_root, "SELECT count(*) FROM posts");
            result_tx.send(result).unwrap();
        });
        started_rx.recv().unwrap();
        let visible_before_commit = result_rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(visible_before_commit.rows, vec![vec![Scalar::Long(0)]]);

        writer.execute(&root, "COMMIT").unwrap();
        let result = execute(&root, "SELECT count(*) FROM posts").unwrap();
        assert_eq!(result.rows, vec![vec![Scalar::Long(1)]]);
        reader.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_merges_concurrent_disjoint_inserts_without_lost_updates() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE concurrent_rows (id bigint PRIMARY KEY)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE independent_rows (id bigint PRIMARY KEY)",
        )
        .unwrap();
        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(&root, "INSERT INTO concurrent_rows VALUES (1)")
            .unwrap();
        second
            .execute(&root, "INSERT INTO concurrent_rows VALUES (2)")
            .unwrap();
        first.execute(&root, "COMMIT").unwrap();
        second.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "concurrent_rows").unwrap().columns[0],
            vec![Scalar::Long(1), Scalar::Long(2)]
        );

        let mut read_committed = Session::new();
        read_committed.execute(&root, "BEGIN").unwrap();
        assert_eq!(
            read_committed
                .execute(&root, "SELECT count(*) FROM concurrent_rows")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(2)]]
        );
        execute(&root, "INSERT INTO concurrent_rows VALUES (3)").unwrap();
        assert_eq!(
            read_committed
                .execute(&root, "SELECT count(*) FROM concurrent_rows")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(3)]]
        );
        read_committed.execute(&root, "COMMIT").unwrap();

        let mut writer_after_begin = Session::new();
        writer_after_begin.execute(&root, "BEGIN").unwrap();
        execute(&root, "INSERT INTO concurrent_rows VALUES (4)").unwrap();
        writer_after_begin
            .execute(&root, "INSERT INTO concurrent_rows VALUES (5)")
            .unwrap();
        writer_after_begin.execute(&root, "COMMIT").unwrap();

        let mut writes_first_table = Session::new();
        writes_first_table.execute(&root, "BEGIN").unwrap();
        writes_first_table
            .execute(&root, "INSERT INTO concurrent_rows VALUES (6)")
            .unwrap();
        execute(&root, "INSERT INTO independent_rows VALUES (10)").unwrap();
        assert_eq!(
            writes_first_table
                .execute(&root, "SELECT count(*) FROM independent_rows")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(1)]]
        );
        execute(&root, "INSERT INTO independent_rows VALUES (11)").unwrap();
        writes_first_table.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "concurrent_rows").unwrap().columns[0],
            vec![
                Scalar::Long(1),
                Scalar::Long(2),
                Scalar::Long(3),
                Scalar::Long(4),
                Scalar::Long(5),
                Scalar::Long(6)
            ]
        );
        assert_eq!(
            open_table(&root, "independent_rows").unwrap().columns[0],
            vec![Scalar::Long(10), Scalar::Long(11)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_primary_key_insert_reports_unique_violation() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE concurrent_unique_rows (id bigint PRIMARY KEY)",
        )
        .unwrap();
        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(&root, "INSERT INTO concurrent_unique_rows VALUES (1)")
            .unwrap();
        assert_eq!(first.row_write_locks.len(), 1);
        assert_eq!(
            insert_row_write_lock_targets(
                second.transaction_root.as_deref().unwrap(),
                &root,
                "INSERT INTO concurrent_unique_rows VALUES (1)",
            )
            .len(),
            1
        );

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let (sqlstate, transaction_status) = match second.execute(
                &root_for_thread,
                "INSERT INTO concurrent_unique_rows VALUES (1)",
            ) {
                Ok(_) => {
                    second.execute(&root_for_thread, "COMMIT").unwrap();
                    (None, second.status())
                }
                Err(error) => {
                    let sqlstate = error.sqlstate;
                    let transaction_status = second.status();
                    second.execute(&root_for_thread, "ROLLBACK").unwrap();
                    (sqlstate, transaction_status)
                }
            };
            done_tx.send((sqlstate, transaction_status)).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "duplicate INSERT did not wait for the primary key lock"
            );
            std::thread::yield_now();
        }
        first.execute(&root, "COMMIT").unwrap();
        let (sqlstate, transaction_status) = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(sqlstate.as_deref(), Some("23505"));
        assert_eq!(transaction_status, b'E');
        assert_eq!(
            open_table(&root, "concurrent_unique_rows")
                .unwrap()
                .row_count(),
            1
        );

        let mut aborted_writer = Session::new();
        let mut waiting_writer = Session::new();
        aborted_writer.execute(&root, "BEGIN").unwrap();
        waiting_writer.execute(&root, "BEGIN").unwrap();
        aborted_writer
            .execute(&root, "INSERT INTO concurrent_unique_rows VALUES (2)")
            .unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let waiting_owner = waiting_writer.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = waiting_writer
                .execute(
                    &root_for_thread,
                    "INSERT INTO concurrent_unique_rows VALUES (2)",
                )
                .and_then(|_| waiting_writer.execute(&root_for_thread, "COMMIT"));
            done_tx.send(result).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&waiting_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "duplicate INSERT did not wait for rollback"
            );
            std::thread::yield_now();
        }
        aborted_writer.execute(&root, "ROLLBACK").unwrap();
        done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_generated_primary_keys_refresh_after_waiting() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE concurrent_generated_rows (id bigserial PRIMARY KEY, title text)",
        )
        .unwrap();
        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "INSERT INTO concurrent_generated_rows DEFAULT VALUES",
            )
            .unwrap();
        assert_eq!(first.row_write_locks.len(), 1);

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = second.execute(
                &root_for_thread,
                "INSERT INTO concurrent_generated_rows VALUES (DEFAULT, DEFAULT) RETURNING id",
            );
            let _ = second.execute(&root_for_thread, "ROLLBACK");
            done_tx.send(result).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "generated key INSERT did not wait for the same provisional primary key"
            );
            std::thread::yield_now();
        }
        first.execute(&root, "COMMIT").unwrap();
        let second_result = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(second_result.rows, vec![vec![Scalar::Long(2)]]);
        let table = open_table(&root, "concurrent_generated_rows").unwrap();
        assert_eq!(table.row_count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_immediate_unique_insert_waits_and_reports_violation_in_statement() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE concurrent_email_rows (id bigint PRIMARY KEY, tenant bigint, email text, CONSTRAINT concurrent_email_unique UNIQUE (tenant, email))",
        )
        .unwrap();
        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "INSERT INTO concurrent_email_rows VALUES (1, 7, 'same@example.test')",
            )
            .unwrap();
        assert_eq!(first.row_write_locks.len(), 2);

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let (sqlstate, transaction_status) = match second.execute(
                &root_for_thread,
                "INSERT INTO concurrent_email_rows VALUES (2, 7, 'same@example.test')",
            ) {
                Ok(_) => {
                    second.execute(&root_for_thread, "COMMIT").unwrap();
                    (None, second.status())
                }
                Err(error) => {
                    let sqlstate = error.sqlstate;
                    let transaction_status = second.status();
                    second.execute(&root_for_thread, "ROLLBACK").unwrap();
                    (sqlstate, transaction_status)
                }
            };
            done_tx.send((sqlstate, transaction_status)).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "duplicate UNIQUE INSERT did not wait for the constraint key lock"
            );
            std::thread::yield_now();
        }
        first.execute(&root, "COMMIT").unwrap();
        let (sqlstate, transaction_status) = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(sqlstate.as_deref(), Some("23505"));
        assert_eq!(transaction_status, b'E');
        assert_eq!(
            open_table(&root, "concurrent_email_rows")
                .unwrap()
                .row_count(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lock_timeout_aborts_a_statement_waiting_for_a_unique_key() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE lock_timeout_rows (id bigint PRIMARY KEY)",
        )
        .unwrap();
        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        first
            .execute(&root, "INSERT INTO lock_timeout_rows VALUES (1)")
            .unwrap();
        second.execute(&root, "SET lock_timeout = '20ms'").unwrap();
        assert_eq!(
            second.execute(&root, "SHOW lock_timeout").unwrap().rows,
            vec![vec![Scalar::Text("20ms".to_owned())]]
        );
        let current_setting = second
            .execute(
                &root,
                "SELECT current_setting('lock_timeout') AS active_timeout",
            )
            .unwrap();
        assert_eq!(current_setting.columns, vec!["active_timeout"]);
        assert_eq!(
            current_setting.rows,
            vec![vec![Scalar::Text("20ms".to_owned())]]
        );
        assert_eq!(
            second
                .execute(&root, "SELECT current_setting('lock_timeout', true)")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("20ms".to_owned())]]
        );
        assert!(second
            .execute(&root, "SELECT current_setting('lock_timeout', 1)")
            .is_err());
        second.execute(&root, "BEGIN").unwrap();
        second
            .execute(&root, "SET LOCAL lock_timeout = '1s'")
            .unwrap();
        assert_eq!(second.effective_lock_timeout(), Duration::from_secs(1));
        assert_eq!(
            second
                .execute(&root, "SELECT current_setting('lock_timeout')")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("1000ms".to_owned())]]
        );
        assert_eq!(
            second
                .execute(
                    &root,
                    "SELECT current_setting('lock_timeout', false) FROM long_sequence(1)",
                )
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("1000ms".to_owned())]]
        );
        assert_eq!(
            second.execute(&root, "SHOW lock_timeout").unwrap().rows,
            vec![vec![Scalar::Text("1000ms".to_owned())]]
        );
        second.execute(&root, "COMMIT").unwrap();
        assert_eq!(second.effective_lock_timeout(), Duration::from_millis(20));

        second.execute(&root, "BEGIN").unwrap();
        second
            .execute(&root, "SAVEPOINT timeout_before_change")
            .unwrap();
        second
            .execute(&root, "SET LOCAL lock_timeout = '1s'")
            .unwrap();
        second.execute(&root, "SET lock_timeout = '0'").unwrap();
        second
            .execute(&root, "ROLLBACK TO SAVEPOINT timeout_before_change")
            .unwrap();
        assert_eq!(second.lock_timeout, Duration::from_millis(20));
        assert_eq!(second.effective_lock_timeout(), Duration::from_millis(20));
        second.execute(&root, "SET lock_timeout = '0'").unwrap();
        second.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(second.lock_timeout, Duration::from_millis(20));
        second.execute(&root, "BEGIN").unwrap();
        let error = second
            .execute(&root, "INSERT INTO lock_timeout_rows VALUES (1)")
            .unwrap_err();
        assert_eq!(error.sqlstate.as_deref(), Some("55P03"));
        assert_eq!(second.status(), b'E');
        second.execute(&root, "ROLLBACK").unwrap();
        first.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(
            open_table(&root, "lock_timeout_rows").unwrap().row_count(),
            0
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_unique_default_waits_and_reports_violation_in_insert() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE concurrent_unique_default (id bigint PRIMARY KEY, email text DEFAULT 'default@example.test' UNIQUE)",
        )
        .unwrap();
        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "INSERT INTO concurrent_unique_default (id) VALUES (1)",
            )
            .unwrap();

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let outcome = match second.execute(
                &root_for_thread,
                "INSERT INTO concurrent_unique_default (id, email) VALUES (2, DEFAULT)",
            ) {
                Ok(_) => {
                    second.execute(&root_for_thread, "COMMIT").unwrap();
                    (None, second.status())
                }
                Err(error) => {
                    let sqlstate = error.sqlstate;
                    let status = second.status();
                    second.execute(&root_for_thread, "ROLLBACK").unwrap();
                    (sqlstate, status)
                }
            };
            done_tx.send(outcome).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "INSERT did not wait for the unique default value"
            );
            std::thread::yield_now();
        }
        first.execute(&root, "COMMIT").unwrap();
        let (sqlstate, status) = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(sqlstate.as_deref(), Some("23505"));
        assert_eq!(status, b'E');
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lock_timeout_is_applied_per_row_lock_acquisition() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE per_lock_timeout_rows (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO per_lock_timeout_rows VALUES (1, 0), (2, 0)",
        )
        .unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        let mut waiter = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        waiter.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "UPDATE per_lock_timeout_rows SET value = 10 WHERE id = 1",
            )
            .unwrap();
        second
            .execute(
                &root,
                "UPDATE per_lock_timeout_rows SET value = 20 WHERE id = 2",
            )
            .unwrap();
        waiter
            .execute(&root, "SET LOCAL lock_timeout = '10s'")
            .unwrap();

        let first_owner = first.transaction_root.as_ref().unwrap().clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        let waiter_owner = waiter.transaction_root.as_ref().unwrap().clone();
        let thread_root = root.clone();
        let (result_tx, result_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = waiter
                .execute(
                    &thread_root,
                    "UPDATE per_lock_timeout_rows SET value = 99 WHERE id IN (1, 2) RETURNING id",
                )
                .and_then(|result| {
                    waiter.execute(&thread_root, "COMMIT")?;
                    Ok(result.rows.len())
                });
            result_tx.send(result).unwrap();
        });

        let wait_for_any_blocker = |excluded: Option<&PathBuf>| {
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                let blocker = ROW_WRITE_LOCKS
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .waits_for
                    .get(&waiter_owner)
                    .and_then(|blockers| {
                        blockers
                            .iter()
                            .find(|blocker| excluded != Some(*blocker))
                            .cloned()
                    });
                if let Some(blocker) = blocker {
                    return blocker;
                }
                assert!(
                    Instant::now() < deadline,
                    "writer did not wait for a new row lock blocker"
                );
                std::thread::yield_now();
            }
        };

        let first_blocker = wait_for_any_blocker(None);
        std::thread::sleep(Duration::from_millis(5_200));
        if first_blocker == first_owner {
            first.execute(&root, "COMMIT").unwrap();
        } else {
            assert_eq!(first_blocker, second_owner);
            second.execute(&root, "COMMIT").unwrap();
        }
        let second_blocker = wait_for_any_blocker(Some(&first_blocker));
        std::thread::sleep(Duration::from_millis(5_200));
        if second_blocker == first_owner {
            first.execute(&root, "COMMIT").unwrap();
        } else {
            assert_eq!(second_blocker, second_owner);
            second.execute(&root, "COMMIT").unwrap();
        }

        assert_eq!(
            result_rx
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
                .unwrap(),
            2
        );
        worker.join().unwrap();
        let table = open_table(&root, "per_lock_timeout_rows").unwrap();
        assert_eq!(table.columns[1], vec![Scalar::Long(99), Scalar::Long(99)]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn released_row_lock_is_handed_to_an_existing_waiter() {
        use std::sync::mpsc;
        use std::time::Duration;

        let root = data_dir();
        fs::create_dir_all(&root).unwrap();
        let owner = root.join("owner");
        let waiter = root.join("waiter");
        let contender = root.join("contender");
        let key = (
            root.clone(),
            "lock_handoff_rows".to_owned(),
            vec![CascadeValueKey::Long(1)],
        );
        let keys = HashSet::from([key.clone()]);
        assert!(!acquire_row_write_locks(&owner, &keys, Duration::ZERO).unwrap());

        let (started_tx, started_rx) = mpsc::channel();
        let (acquired_tx, acquired_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let waiter_for_thread = waiter.clone();
        let waiter_keys = keys.clone();
        let worker = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result =
                acquire_row_write_locks(&waiter_for_thread, &waiter_keys, Duration::from_secs(5));
            acquired_tx.send(result).unwrap();
            release_rx.recv().unwrap();
            release_row_write_locks(&waiter_for_thread);
        });
        started_rx.recv().unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waiting_on
                .get(&waiter)
                .is_some_and(|waiting_key| waiting_key == &key);
            if is_waiting {
                break;
            }
            assert!(Instant::now() < deadline, "row waiter was not registered");
            std::thread::yield_now();
        }

        release_row_write_locks(&owner);
        assert!(acquired_rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap());
        assert_eq!(
            ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .owners
                .get(&key),
            Some(&waiter)
        );
        let error =
            acquire_row_write_locks(&contender, &keys, Duration::from_millis(20)).unwrap_err();
        assert_eq!(error.sqlstate.as_deref(), Some("55P03"));

        release_tx.send(()).unwrap();
        worker.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn current_timestamp_default_is_stable_for_the_transaction_and_locks_unique_key() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE transaction_clock_rows (id bigint PRIMARY KEY, created_at timestamptz NOT NULL DEFAULT current_timestamp(3) UNIQUE)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE transaction_clock_reads (id bigint PRIMARY KEY)",
        )
        .unwrap();
        execute(&root, "INSERT INTO transaction_clock_reads VALUES (1)").unwrap();
        let mut session = Session::new();
        session.execute(&root, "BEGIN").unwrap();
        let constant_timestamp = session.execute(&root, "SELECT CURRENT_TIMESTAMP").unwrap();
        assert_eq!(constant_timestamp.columns, vec!["current_timestamp"]);
        assert_eq!(
            constant_timestamp.column_types,
            vec![qdb_types::TAG_TIMESTAMP]
        );
        assert_eq!(
            constant_timestamp.rows,
            vec![vec![Scalar::Timestamp(
                session.transaction_timestamp_micros.unwrap()
            )]]
        );
        let rounded_timestamp = session
            .execute(&root, "SELECT CURRENT_TIMESTAMP(3) AS rounded_clock")
            .unwrap();
        assert_eq!(rounded_timestamp.columns, vec!["rounded_clock"]);
        assert_eq!(
            rounded_timestamp.rows,
            vec![vec![Scalar::Timestamp(round_timestamp_precision(
                session.transaction_timestamp_micros.unwrap(),
                3,
            ))]]
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
        let aliased_now = session
            .execute(&root, "SELECT now() AS transaction_clock")
            .unwrap();
        assert_eq!(aliased_now.columns, vec!["transaction_clock"]);
        assert_eq!(aliased_now.rows, constant_timestamp.rows);
        let selected_timestamp = session
            .execute(
                &root,
                "SELECT current_timestamp FROM transaction_clock_reads LIMIT 1",
            )
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(10));
        let selected_now = session
            .execute(&root, "SELECT now() FROM transaction_clock_reads LIMIT 1")
            .unwrap();
        assert_eq!(selected_timestamp.rows, selected_now.rows);
        let selected_precision = session
            .execute(
                &root,
                "SELECT CURRENT_TIMESTAMP(0) FROM transaction_clock_reads LIMIT 1",
            )
            .unwrap();
        assert_eq!(
            selected_precision.rows,
            vec![vec![Scalar::Timestamp(round_timestamp_precision(
                session.transaction_timestamp_micros.unwrap(),
                0,
            ))]]
        );
        let first = session
            .execute(
                &root,
                "INSERT INTO transaction_clock_rows (id, created_at) VALUES (1, DEFAULT) RETURNING created_at",
            )
            .unwrap();
        assert_eq!(session.row_write_locks.len(), 2);
        std::thread::sleep(std::time::Duration::from_millis(10));
        let second = session.execute(
            &root,
            "INSERT INTO transaction_clock_rows (id, created_at) VALUES (2, DEFAULT)",
        );
        assert_eq!(
            first.rows,
            vec![vec![Scalar::Timestamp(round_timestamp_precision(
                session.transaction_timestamp_micros.unwrap(),
                3
            ))]]
        );
        assert_eq!(second.unwrap_err().sqlstate.as_deref(), Some("23505"));
        assert_eq!(session.status(), b'E');
        session.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(
            open_table(&root, "transaction_clock_rows")
                .unwrap()
                .row_count(),
            0
        );

        execute(
            &root,
            "CREATE TABLE transaction_clock_updates (id bigint PRIMARY KEY, updated_at timestamptz)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO transaction_clock_updates VALUES (1, NULL), (2, NULL)",
        )
        .unwrap();
        let mut session = Session::new();
        session.execute(&root, "BEGIN").unwrap();
        let first = session
            .execute(
                &root,
                "UPDATE transaction_clock_updates SET updated_at = current_timestamp(3) WHERE id = 1 RETURNING updated_at",
            )
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(10));
        let second = session
            .execute(
                &root,
                "UPDATE transaction_clock_updates SET updated_at = current_timestamp(3) WHERE id = 2 RETURNING updated_at",
            )
            .unwrap();
        assert_eq!(first.rows, second.rows);
        assert_eq!(
            first.rows,
            vec![vec![Scalar::Timestamp(round_timestamp_precision(
                session.transaction_timestamp_micros.unwrap(),
                3,
            ))]]
        );
        session.execute(&root, "COMMIT").unwrap();
        let autocommit_timestamp = execute(&root, "SELECT CURRENT_TIMESTAMP").unwrap();
        assert_eq!(autocommit_timestamp.columns, vec!["current_timestamp"]);
        assert_eq!(
            autocommit_timestamp.column_types,
            vec![qdb_types::TAG_TIMESTAMP]
        );
        assert!(matches!(
            autocommit_timestamp
                .rows
                .first()
                .and_then(|row| row.first()),
            Some(Scalar::Timestamp(_))
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn transaction_timestamp_rewriter_skips_quoted_text_identifiers_and_comments() {
        assert_eq!(
            rewrite_transaction_timestamp(
                "SELECT current_timestamp, now(), 'now() current_timestamp', \"current_timestamp\" FROM t -- now()\n/* current_timestamp */",
                123,
            ),
            "SELECT to_timestamp('123'), to_timestamp('123'), 'now() current_timestamp', \"current_timestamp\" FROM t -- now()\n/* current_timestamp */"
        );
        assert_eq!(
            rewrite_transaction_timestamp(
                "SELECT current_timestamp(3), current_timestamp(9) FROM t",
                1_234_567
            ),
            "SELECT to_timestamp('1235000'), to_timestamp('1234567') FROM t"
        );
    }

    #[test]
    fn current_timestamp_precision_rounds_half_away_from_zero() {
        assert_eq!(round_timestamp_precision(1_234_567, 3), 1_235_000);
        assert_eq!(round_timestamp_precision(1_234_499, 3), 1_234_000);
        assert_eq!(round_timestamp_precision(-1_234_567, 3), -1_235_000);
        assert_eq!(round_timestamp_precision(-1_234_499, 3), -1_234_000);
        assert_eq!(round_timestamp_precision(999_999, 0), 1_000_000);
        assert_eq!(round_timestamp_precision(-999_999, 0), -1_000_000);
    }

    #[test]
    fn repeatable_read_unique_insert_waits_and_checks_latest_committed_rows() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE repeatable_unique_rows (id bigint PRIMARY KEY, email text UNIQUE)",
        )
        .unwrap();
        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second
            .execute(&root, "BEGIN ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        second
            .execute(&root, "SELECT id FROM repeatable_unique_rows")
            .unwrap();
        first
            .execute(
                &root,
                "INSERT INTO repeatable_unique_rows VALUES (1, 'same@example.test')",
            )
            .unwrap();

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let outcome = match second.execute(
                &root_for_thread,
                "INSERT INTO repeatable_unique_rows VALUES (2, 'same@example.test')",
            ) {
                Ok(_) => {
                    second.execute(&root_for_thread, "COMMIT").unwrap();
                    (None, second.status())
                }
                Err(error) => {
                    let sqlstate = error.sqlstate;
                    let status = second.status();
                    second.execute(&root_for_thread, "ROLLBACK").unwrap();
                    (sqlstate, status)
                }
            };
            done_tx.send(outcome).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "REPEATABLE READ INSERT did not wait for the unique key"
            );
            std::thread::yield_now();
        }
        first.execute(&root, "COMMIT").unwrap();
        let (sqlstate, status) = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(sqlstate.as_deref(), Some("23505"));
        assert_eq!(status, b'E');
        assert_eq!(
            open_table(&root, "repeatable_unique_rows")
                .unwrap()
                .row_count(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn update_unique_key_locks_old_and_new_values_for_concurrent_insert() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE concurrent_unique_update (id bigint PRIMARY KEY, email text UNIQUE)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO concurrent_unique_update VALUES (1, 'old@example.test')",
        )
        .unwrap();
        let mut updater = Session::new();
        let mut inserter = Session::new();
        updater.execute(&root, "BEGIN").unwrap();
        inserter.execute(&root, "BEGIN").unwrap();
        updater
            .execute(
                &root,
                "UPDATE concurrent_unique_update SET email = 'new@example.test' WHERE id = 1",
            )
            .unwrap();
        assert_eq!(updater.row_write_locks.len(), 3);

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let inserter_owner = inserter.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = inserter.execute(
                &root_for_thread,
                "INSERT INTO concurrent_unique_update VALUES (2, 'new@example.test')",
            );
            let outcome = match result {
                Ok(_) => {
                    inserter.execute(&root_for_thread, "COMMIT").unwrap();
                    (None, inserter.status())
                }
                Err(error) => {
                    let sqlstate = error.sqlstate;
                    let status = inserter.status();
                    inserter.execute(&root_for_thread, "ROLLBACK").unwrap();
                    (sqlstate, status)
                }
            };
            done_tx.send(outcome).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&inserter_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "INSERT did not wait for the unique value reserved by UPDATE"
            );
            std::thread::yield_now();
        }
        updater.execute(&root, "COMMIT").unwrap();
        let (sqlstate, status) = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(sqlstate.as_deref(), Some("23505"));
        assert_eq!(status, b'E');
        assert_eq!(
            open_table(&root, "concurrent_unique_update")
                .unwrap()
                .row_count(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn delete_unique_key_blocks_concurrent_reuse_until_commit() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE concurrent_unique_delete (id bigint PRIMARY KEY, email text UNIQUE)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO concurrent_unique_delete VALUES (1, 'reusable@example.test')",
        )
        .unwrap();
        let mut deleter = Session::new();
        let mut inserter = Session::new();
        deleter.execute(&root, "BEGIN").unwrap();
        inserter.execute(&root, "BEGIN").unwrap();
        deleter
            .execute(&root, "DELETE FROM concurrent_unique_delete WHERE id = 1")
            .unwrap();
        assert_eq!(deleter.row_write_locks.len(), 2);

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let inserter_owner = inserter.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = inserter
                .execute(
                    &root_for_thread,
                    "INSERT INTO concurrent_unique_delete VALUES (2, 'reusable@example.test')",
                )
                .and_then(|_| inserter.execute(&root_for_thread, "COMMIT"));
            done_tx.send(result).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&inserter_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "INSERT did not wait for the unique value being deleted"
            );
            std::thread::yield_now();
        }
        deleter.execute(&root, "COMMIT").unwrap();
        done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let table = open_table(&root, "concurrent_unique_delete").unwrap();
        assert_eq!(table.row_count(), 1);
        assert_eq!(table.columns[0], vec![Scalar::Long(2)]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_updates_same_unique_row_without_primary_key() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE unique_identity_rows (id bigint, slug text UNIQUE, value text)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO unique_identity_rows VALUES (1, 'original', 'before')",
        )
        .unwrap();
        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "UPDATE unique_identity_rows SET slug = 'renamed' WHERE slug = 'original'",
            )
            .unwrap();
        assert_eq!(first.row_write_locks.len(), 2);

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let outcome = second
                .execute(
                    &root_for_thread,
                    "UPDATE unique_identity_rows SET value = 'after' WHERE slug = 'original' RETURNING id",
                )
                .map(|result| result.rows.len());
            let _ = second.execute(&root_for_thread, "ROLLBACK");
            done_tx.send(outcome).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "UPDATE did not wait for the unique row identity"
            );
            std::thread::yield_now();
        }
        first.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            done_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
                .unwrap(),
            0
        );
        let table = open_table(&root, "unique_identity_rows").unwrap();
        assert_eq!(table.columns[1], vec![Scalar::Text("renamed".into())]);
        assert_eq!(table.columns[2], vec![Scalar::Text("before".into())]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repeatable_read_update_waits_and_aborts_if_target_row_changed() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE repeatable_update_rows (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        execute(&root, "INSERT INTO repeatable_update_rows VALUES (1, 0)").unwrap();
        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second
            .execute(&root, "BEGIN ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        second
            .execute(&root, "SELECT id FROM repeatable_update_rows")
            .unwrap();
        first
            .execute(
                &root,
                "UPDATE repeatable_update_rows SET value = 10 WHERE id = 1",
            )
            .unwrap();

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let outcome = match second.execute(
                &root_for_thread,
                "UPDATE repeatable_update_rows SET value = 20 WHERE id = 1",
            ) {
                Ok(_) => (None, second.status()),
                Err(error) => {
                    let sqlstate = error.sqlstate;
                    let status = second.status();
                    second.execute(&root_for_thread, "ROLLBACK").unwrap();
                    (sqlstate, status)
                }
            };
            done_tx.send(outcome).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "REPEATABLE READ UPDATE did not wait for the row lock"
            );
            std::thread::yield_now();
        }
        first.execute(&root, "COMMIT").unwrap();
        let (sqlstate, status) = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(sqlstate.as_deref(), Some("40001"));
        assert_eq!(status, b'E');
        assert_eq!(
            open_table(&root, "repeatable_update_rows").unwrap().columns[1],
            vec![Scalar::Long(10)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repeatable_read_composite_range_update_aborts_when_a_target_changes() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE repeatable_composite_range_rows (tenant_id bigint, bucket_id bigint, sequence_id bigint, value bigint, CONSTRAINT repeatable_composite_range_rows_key UNIQUE (tenant_id, bucket_id, sequence_id))",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO repeatable_composite_range_rows VALUES (1, 10, 1, 0), (1, 20, 2, 0), (2, 15, 3, 0)",
        )
        .unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        second
            .execute(&root, "BEGIN ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        second
            .execute(
                &root,
                "SELECT count(*) FROM repeatable_composite_range_rows",
            )
            .unwrap();
        first.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "UPDATE repeatable_composite_range_rows SET value = 10 WHERE tenant_id = 1 AND bucket_id = 20 AND sequence_id = 2",
            )
            .unwrap();

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let outcome = match second.execute(
                &root_for_thread,
                "UPDATE repeatable_composite_range_rows SET value = 20 WHERE tenant_id = 1 AND bucket_id BETWEEN 10 AND 20 AND value = 0",
            ) {
                Ok(_) => (None, second.status()),
                Err(error) => {
                    let sqlstate = error.sqlstate;
                    let status = second.status();
                    second.execute(&root_for_thread, "ROLLBACK").unwrap();
                    (sqlstate, status)
                }
            };
            done_tx.send(outcome).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "REPEATABLE READ composite range UPDATE did not wait for the row lock"
            );
            std::thread::yield_now();
        }

        first.execute(&root, "COMMIT").unwrap();
        let (sqlstate, status) = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(sqlstate.as_deref(), Some("40001"));
        assert_eq!(status, b'E');
        let rows = open_table(&root, "repeatable_composite_range_rows").unwrap();
        assert_eq!(
            rows.columns[3],
            vec![Scalar::Long(0), Scalar::Long(10), Scalar::Long(0)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repeatable_read_composite_range_delete_aborts_when_a_target_disappears() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE repeatable_composite_delete_rows (tenant_id bigint, bucket_id bigint, sequence_id bigint, value bigint, CONSTRAINT repeatable_composite_delete_rows_key UNIQUE (tenant_id, bucket_id, sequence_id))",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO repeatable_composite_delete_rows VALUES (1, 10, 1, 0), (1, 20, 2, 0), (2, 15, 3, 0)",
        )
        .unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        second
            .execute(&root, "BEGIN ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        second
            .execute(
                &root,
                "SELECT count(*) FROM repeatable_composite_delete_rows",
            )
            .unwrap();
        first.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "DELETE FROM repeatable_composite_delete_rows WHERE tenant_id = 1 AND bucket_id = 20 AND sequence_id = 2",
            )
            .unwrap();

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let outcome = match second.execute(
                &root_for_thread,
                "DELETE FROM repeatable_composite_delete_rows WHERE tenant_id = 1 AND bucket_id BETWEEN 10 AND 20 RETURNING sequence_id",
            ) {
                Ok(_) => (None, second.status()),
                Err(error) => {
                    let sqlstate = error.sqlstate;
                    let status = second.status();
                    second.execute(&root_for_thread, "ROLLBACK").unwrap();
                    (sqlstate, status)
                }
            };
            done_tx.send(outcome).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "REPEATABLE READ composite range DELETE did not wait for the row lock"
            );
            std::thread::yield_now();
        }

        first.execute(&root, "COMMIT").unwrap();
        let (sqlstate, status) = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(sqlstate.as_deref(), Some("40001"));
        assert_eq!(status, b'E');
        let rows = open_table(&root, "repeatable_composite_delete_rows").unwrap();
        assert_eq!(rows.columns[0], vec![Scalar::Long(1), Scalar::Long(2)]);
        assert_eq!(rows.columns[1], vec![Scalar::Long(10), Scalar::Long(15)]);
        assert_eq!(rows.columns[2], vec![Scalar::Long(1), Scalar::Long(3)]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_update_waits_and_reevaluates_primary_key_predicate() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE concurrent_update_rows (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        execute(&root, "INSERT INTO concurrent_update_rows VALUES (1, 0)").unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "UPDATE concurrent_update_rows SET value = 10 WHERE id = 1 AND value = 0 RETURNING id",
            )
            .unwrap();
        assert_eq!(first.row_write_locks.len(), 1);
        assert!(
            row_write_lock_targets(
                second.transaction_root.as_deref().unwrap(),
                &root,
                "UPDATE concurrent_update_rows SET value = 20 WHERE id = 1 AND value = 0 RETURNING id",
            )
            .locks
                == first.row_write_locks
        );

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = second
                .execute(
                    &root_for_thread,
                    "UPDATE concurrent_update_rows SET value = 20 WHERE id = 1 AND value = 0 RETURNING id",
                )
                .and_then(|result| {
                    second.execute(&root_for_thread, "COMMIT")?;
                    Ok(result)
                });
            done_tx.send(result).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "writer did not wait for row lock"
            );
            std::thread::yield_now();
        }

        first.execute(&root, "COMMIT").unwrap();
        let reevaluated = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert!(reevaluated.rows.is_empty());
        assert_eq!(
            open_table(&root, "concurrent_update_rows").unwrap().columns[1],
            vec![Scalar::Long(10)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_update_locks_rows_selected_by_non_key_predicate() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE non_key_lock_rows (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        execute(&root, "INSERT INTO non_key_lock_rows VALUES (1, 1)").unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(&root, "UPDATE non_key_lock_rows SET value = 2 WHERE id = 1")
            .unwrap();
        let all_rows = row_write_lock_targets(
            second.transaction_root.as_deref().unwrap(),
            &root,
            "UPDATE non_key_lock_rows SET value = 4",
        );
        assert_eq!(all_rows.locks.len(), 1);
        assert_eq!(all_rows.tables["non_key_lock_rows"].rows.len(), 1);

        let waiter_owner = second.transaction_root.as_ref().unwrap().clone();
        let thread_root = root.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = second
                .execute(
                    &thread_root,
                    "UPDATE non_key_lock_rows SET value = 3 WHERE value > 0 RETURNING id",
                )
                .and_then(|result| {
                    second.execute(&thread_root, "COMMIT")?;
                    Ok(result.rows)
                });
            done_tx.send(result).unwrap();
        });

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&waiter_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "non-key predicate writer did not wait for the primary key lock"
            );
            std::thread::yield_now();
        }

        first.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            done_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
                .unwrap(),
            vec![vec![Scalar::Long(1)]]
        );
        assert_eq!(
            open_table(&root, "non_key_lock_rows").unwrap().columns[1],
            vec![Scalar::Long(3)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_waiter_follows_row_when_primary_key_changes_and_is_reused() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE changing_identity_rows (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        execute(&root, "INSERT INTO changing_identity_rows VALUES (1, 10)").unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "UPDATE changing_identity_rows SET id = 2 WHERE id = 1",
            )
            .unwrap();
        first
            .execute(&root, "INSERT INTO changing_identity_rows VALUES (1, 10)")
            .unwrap();

        let waiter_owner = second.transaction_root.as_ref().unwrap().clone();
        let thread_root = root.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = second
                .execute(
                    &thread_root,
                    "UPDATE changing_identity_rows SET value = 11 WHERE value = 10 RETURNING id",
                )
                .and_then(|result| {
                    second.execute(&thread_root, "COMMIT")?;
                    Ok(result.rows)
                });
            done_tx.send(result).unwrap();
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&waiter_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "waiter did not acquire the original primary-key row target"
            );
            std::thread::yield_now();
        }

        first.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            done_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
                .unwrap(),
            vec![vec![Scalar::Long(2)]]
        );
        let rows = open_table(&root, "changing_identity_rows").unwrap();
        assert_eq!(rows.columns[0], vec![Scalar::Long(2), Scalar::Long(1)]);
        assert_eq!(rows.columns[1], vec![Scalar::Long(11), Scalar::Long(10)]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_waiter_follows_row_when_unique_key_changes_and_is_reused() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE changing_unique_rows (email text UNIQUE, value bigint)",
        )
        .unwrap();
        execute(&root, "INSERT INTO changing_unique_rows VALUES ('old', 10)").unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "UPDATE changing_unique_rows SET email = 'new' WHERE email = 'old'",
            )
            .unwrap();
        first
            .execute(&root, "INSERT INTO changing_unique_rows VALUES ('old', 10)")
            .unwrap();

        let waiter_owner = second.transaction_root.as_ref().unwrap().clone();
        let thread_root = root.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = second
                .execute(
                    &thread_root,
                    "UPDATE changing_unique_rows SET value = 11 WHERE value = 10 RETURNING email",
                )
                .and_then(|result| {
                    second.execute(&thread_root, "COMMIT")?;
                    Ok(result.rows)
                });
            done_tx.send(result).unwrap();
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&waiter_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "waiter did not acquire the original unique-key row target"
            );
            std::thread::yield_now();
        }

        first.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            done_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
                .unwrap(),
            vec![vec![Scalar::Text("new".to_owned())]]
        );
        let rows = open_table(&root, "changing_unique_rows").unwrap();
        assert_eq!(
            rows.columns[0],
            vec![Scalar::Text("new".into()), Scalar::Text("old".into())]
        );
        assert_eq!(rows.columns[1], vec![Scalar::Long(11), Scalar::Long(10)]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_update_locks_unkeyed_rows_and_reevaluates_predicate() {
        let root = data_dir();
        execute(&root, "CREATE TABLE unkeyed_lock_rows (value bigint)").unwrap();
        execute(&root, "INSERT INTO unkeyed_lock_rows VALUES (1), (0)").unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "UPDATE unkeyed_lock_rows SET value = 2 WHERE value = 1",
            )
            .unwrap();
        first
            .execute(&root, "INSERT INTO unkeyed_lock_rows VALUES (7)")
            .unwrap();
        let waiter_owner = second.transaction_root.as_ref().unwrap().clone();
        let thread_root = root.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = second
                .execute(
                    &thread_root,
                    "UPDATE unkeyed_lock_rows SET value = 3 WHERE value > 0 RETURNING value",
                )
                .and_then(|result| {
                    second.execute(&thread_root, "COMMIT")?;
                    Ok(result.rows)
                });
            done_tx.send(result).unwrap();
        });

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&waiter_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "unkeyed writer did not wait for transaction row identity"
            );
            std::thread::yield_now();
        }

        first.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            done_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
                .unwrap(),
            vec![vec![Scalar::Long(3)]]
        );
        assert_eq!(
            open_table(&root, "unkeyed_lock_rows").unwrap().columns[0],
            vec![Scalar::Long(3), Scalar::Long(0), Scalar::Long(7)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn savepoint_restores_unkeyed_transaction_row_identity_history() {
        let root = data_dir();
        execute(&root, "CREATE TABLE unkeyed_savepoint_rows (value bigint)").unwrap();
        execute(&root, "INSERT INTO unkeyed_savepoint_rows VALUES (0)").unwrap();

        let mut session = Session::new();
        session.execute(&root, "BEGIN").unwrap();
        session.execute(&root, "SAVEPOINT before_insert").unwrap();
        session
            .execute(&root, "INSERT INTO unkeyed_savepoint_rows VALUES (1)")
            .unwrap();
        assert_eq!(
            session.transaction_row_ids.values().next().unwrap().len(),
            2
        );
        session.execute(&root, "ROLLBACK TO before_insert").unwrap();
        assert!(session.transaction_row_ids.is_empty());
        session
            .execute(
                &root,
                "UPDATE unkeyed_savepoint_rows SET value = 2 WHERE value = 0",
            )
            .unwrap();
        session.execute(&root, "COMMIT").unwrap();

        assert_eq!(
            open_table(&root, "unkeyed_savepoint_rows").unwrap().columns[0],
            vec![Scalar::Long(2)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repeatable_read_waits_and_merges_or_rejects_unkeyed_row_writes() {
        let root = data_dir();
        execute(&root, "CREATE TABLE unkeyed_repeatable_rows (value bigint)").unwrap();
        execute(&root, "INSERT INTO unkeyed_repeatable_rows VALUES (0), (1)").unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        first
            .execute(&root, "BEGIN ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        second
            .execute(&root, "BEGIN ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        first
            .execute(
                &root,
                "UPDATE unkeyed_repeatable_rows SET value = 10 WHERE value = 0",
            )
            .unwrap();
        second
            .execute(
                &root,
                "UPDATE unkeyed_repeatable_rows SET value = 11 WHERE value = 1",
            )
            .unwrap();
        first.execute(&root, "COMMIT").unwrap();
        second.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "unkeyed_repeatable_rows")
                .unwrap()
                .columns[0],
            vec![Scalar::Long(10), Scalar::Long(11)]
        );

        let mut first = Session::new();
        let mut second = Session::new();
        first
            .execute(&root, "BEGIN ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        second
            .execute(&root, "BEGIN ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        first
            .execute(
                &root,
                "UPDATE unkeyed_repeatable_rows SET value = 20 WHERE value = 10",
            )
            .unwrap();
        let waiter_owner = second.transaction_root.as_ref().unwrap().clone();
        let thread_root = root.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = second.execute(
                &thread_root,
                "UPDATE unkeyed_repeatable_rows SET value = 21 WHERE value = 10",
            );
            let outcome = match result {
                Ok(_) => (None, second.status()),
                Err(error) => {
                    let sqlstate = error.sqlstate;
                    let status = second.status();
                    second.execute(&thread_root, "ROLLBACK").unwrap();
                    (sqlstate, status)
                }
            };
            done_tx.send(outcome).unwrap();
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&waiter_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "unkeyed REPEATABLE READ writer did not wait for row identity"
            );
            std::thread::yield_now();
        }
        first.execute(&root, "COMMIT").unwrap();
        let (sqlstate, status) = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(sqlstate.as_deref(), Some("40001"));
        assert_eq!(status, b'E');
        assert_eq!(
            open_table(&root, "unkeyed_repeatable_rows")
                .unwrap()
                .columns[0],
            vec![Scalar::Long(20), Scalar::Long(11)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_range_update_waits_and_limits_reevaluation_to_original_rows() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE concurrent_range_rows (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO concurrent_range_rows VALUES (1, 0), (2, 0)",
        )
        .unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "UPDATE concurrent_range_rows SET value = 10 WHERE id = 2",
            )
            .unwrap();

        let targets = row_write_lock_targets(
            second.transaction_root.as_deref().unwrap(),
            &root,
            "UPDATE concurrent_range_rows SET value = 20 WHERE id BETWEEN 1 AND 2 AND value = 0 RETURNING id",
        );
        assert_eq!(targets.locks.len(), 2);
        assert_eq!(targets.tables["concurrent_range_rows"].rows.len(), 2);

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = second
                .execute(
                    &root_for_thread,
                    "UPDATE concurrent_range_rows SET value = 20 WHERE id BETWEEN 1 AND 2 AND value = 0 RETURNING id",
                )
                .and_then(|result| {
                    second.execute(&root_for_thread, "COMMIT")?;
                    Ok(result)
                });
            done_tx.send(result).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "range writer did not wait for row lock"
            );
            std::thread::yield_now();
        }

        first.execute(&root, "COMMIT").unwrap();
        let updated = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(updated.rows, vec![vec![Scalar::Long(1)]]);
        let rows = open_table(&root, "concurrent_range_rows").unwrap();
        assert_eq!(rows.columns[0], vec![Scalar::Long(1), Scalar::Long(2)]);
        assert_eq!(rows.columns[1], vec![Scalar::Long(20), Scalar::Long(10)]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_composite_range_update_waits_and_limits_original_rows() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE concurrent_composite_range_rows (tenant_id bigint, bucket_id bigint, sequence_id bigint, value bigint, PRIMARY KEY (tenant_id, bucket_id, sequence_id))",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO concurrent_composite_range_rows VALUES (1, 10, 1, 0), (1, 20, 2, 0), (2, 15, 3, 0)",
        )
        .unwrap();

        let statement = "UPDATE concurrent_composite_range_rows SET value = 20 WHERE tenant_id = 1 AND bucket_id BETWEEN 10 AND 20 AND value = 0 RETURNING sequence_id";
        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "UPDATE concurrent_composite_range_rows SET value = 10 WHERE tenant_id = 1 AND bucket_id = 20 AND sequence_id = 2",
            )
            .unwrap();

        let targets = row_write_lock_targets(
            second.transaction_root.as_deref().unwrap(),
            &root,
            statement,
        );
        assert_eq!(targets.locks.len(), 2);
        assert_eq!(
            targets.tables["concurrent_composite_range_rows"].rows.len(),
            2
        );

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = second
                .execute(&root_for_thread, statement)
                .and_then(|result| {
                    second.execute(&root_for_thread, "COMMIT")?;
                    Ok(result)
                });
            done_tx.send(result).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "composite range writer did not wait for row lock"
            );
            std::thread::yield_now();
        }

        first.execute(&root, "COMMIT").unwrap();
        let updated = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(updated.rows, vec![vec![Scalar::Long(1)]]);
        let rows = open_table(&root, "concurrent_composite_range_rows").unwrap();
        assert_eq!(
            rows.columns[3],
            vec![Scalar::Long(20), Scalar::Long(10), Scalar::Long(0)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_composite_range_delete_waits_and_limits_original_rows() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE concurrent_composite_delete_rows (tenant_id bigint, bucket_id bigint, sequence_id bigint, value bigint, CONSTRAINT concurrent_composite_delete_rows_key UNIQUE (tenant_id, bucket_id, sequence_id))",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO concurrent_composite_delete_rows VALUES (1, 10, 1, 0), (1, 20, 2, 0), (2, 15, 3, 0)",
        )
        .unwrap();

        let statement = "DELETE FROM concurrent_composite_delete_rows WHERE tenant_id = 1 AND bucket_id BETWEEN 10 AND 20 RETURNING sequence_id";
        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(
                &root,
                "DELETE FROM concurrent_composite_delete_rows WHERE tenant_id = 1 AND bucket_id = 20 AND sequence_id = 2",
            )
            .unwrap();

        let targets = row_write_lock_targets(
            second.transaction_root.as_deref().unwrap(),
            &root,
            statement,
        );
        assert_eq!(targets.locks.len(), 2);
        assert_eq!(
            targets.tables["concurrent_composite_delete_rows"]
                .rows
                .len(),
            2
        );

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = second
                .execute(&root_for_thread, statement)
                .and_then(|result| {
                    second.execute(&root_for_thread, "COMMIT")?;
                    Ok(result)
                });
            done_tx.send(result).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "composite range DELETE did not wait for row lock"
            );
            std::thread::yield_now();
        }

        first.execute(&root, "COMMIT").unwrap();
        let deleted = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!(deleted.rows, vec![vec![Scalar::Long(1)]]);
        let rows = open_table(&root, "concurrent_composite_delete_rows").unwrap();
        assert_eq!(rows.columns[0], vec![Scalar::Long(2)]);
        assert_eq!(rows.columns[1], vec![Scalar::Long(15)]);
        assert_eq!(rows.columns[2], vec![Scalar::Long(3)]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_range_reevaluation_excludes_later_phantoms() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE range_phantom_rows (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO range_phantom_rows VALUES (1, 0), (2, 0)",
        )
        .unwrap();
        let statement =
            "UPDATE range_phantom_rows SET value = 20 WHERE id BETWEEN 1 AND 2 RETURNING id";
        let mut transaction = Session::new();
        transaction.execute(&root, "BEGIN").unwrap();
        let staging_root = transaction.transaction_root.as_ref().unwrap().clone();
        let targets = row_write_lock_targets(&staging_root, &root, statement);
        assert_eq!(targets.tables["range_phantom_rows"].rows.len(), 2);

        execute(&root, "INSERT INTO range_phantom_rows VALUES (3, 0)").unwrap();
        merge_read_committed_snapshot(
            &staging_root,
            &root,
            transaction.base_entries.as_mut().unwrap(),
            &mut transaction.transaction_base_row_states,
            &mut transaction.transaction_row_ids,
        )
        .unwrap();
        let restricted = restrict_mutation_to_row_targets(statement, &targets).unwrap();
        execute_unlocked(&staging_root, &restricted).unwrap();
        let staged = open_table(&staging_root, "range_phantom_rows").unwrap();
        assert_eq!(
            staged.columns[1],
            vec![Scalar::Long(20), Scalar::Long(20), Scalar::Long(0)]
        );
        transaction.execute(&root, "ROLLBACK").unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_row_lock_cycle_aborts_with_deadlock_sqlstate() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE deadlock_rows (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        execute(&root, "INSERT INTO deadlock_rows VALUES (1, 0), (2, 0)").unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(&root, "UPDATE deadlock_rows SET value = 10 WHERE id = 1")
            .unwrap();
        second
            .execute(&root, "UPDATE deadlock_rows SET value = 20 WHERE id = 2")
            .unwrap();

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let first_owner = first.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = first
                .execute(
                    &root_for_thread,
                    "UPDATE deadlock_rows SET value = 21 WHERE id = 2",
                )
                .and_then(|_| first.execute(&root_for_thread, "COMMIT"));
            done_tx.send(result).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&first_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "writer did not wait for row lock"
            );
            std::thread::yield_now();
        }

        let deadlock = second
            .execute(&root, "UPDATE deadlock_rows SET value = 11 WHERE id = 1")
            .unwrap_err();
        assert_eq!(deadlock.sqlstate.as_deref(), Some("40P01"));
        second.execute(&root, "ROLLBACK").unwrap();
        done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap();
        let rows = open_table(&root, "deadlock_rows").unwrap();
        assert_eq!(rows.columns[1], vec![Scalar::Long(10), Scalar::Long(21)]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_merges_append_only_writes_without_primary_key() {
        let root = data_dir();
        execute(&root, "CREATE TABLE concurrent_heap_rows (value bigint)").unwrap();
        execute(&root, "INSERT INTO concurrent_heap_rows VALUES (0)").unwrap();
        let mut first = Session::new();
        let mut second = Session::new();
        first.execute(&root, "BEGIN").unwrap();
        second.execute(&root, "BEGIN").unwrap();
        first
            .execute(&root, "INSERT INTO concurrent_heap_rows VALUES (1)")
            .unwrap();
        second
            .execute(&root, "INSERT INTO concurrent_heap_rows VALUES (2)")
            .unwrap();
        first.execute(&root, "COMMIT").unwrap();
        second.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "concurrent_heap_rows").unwrap().columns[0],
            vec![Scalar::Long(0), Scalar::Long(1), Scalar::Long(2)]
        );

        let mut repeatable_first = Session::new();
        let mut repeatable_second = Session::new();
        repeatable_first.execute(&root, "BEGIN").unwrap();
        repeatable_second.execute(&root, "BEGIN").unwrap();
        repeatable_first
            .execute(&root, "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        repeatable_second
            .execute(&root, "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        repeatable_first
            .execute(&root, "INSERT INTO concurrent_heap_rows VALUES (3)")
            .unwrap();
        repeatable_second
            .execute(&root, "INSERT INTO concurrent_heap_rows VALUES (4)")
            .unwrap();
        repeatable_first.execute(&root, "COMMIT").unwrap();
        repeatable_second.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "concurrent_heap_rows").unwrap().columns[0],
            vec![
                Scalar::Long(0),
                Scalar::Long(1),
                Scalar::Long(2),
                Scalar::Long(3),
                Scalar::Long(4)
            ]
        );

        execute(
            &root,
            "CREATE TABLE concurrent_heap_disjoint_rows (value bigint)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO concurrent_heap_disjoint_rows VALUES (0), (1), (2)",
        )
        .unwrap();
        let mut disjoint_first = Session::new();
        let mut disjoint_second = Session::new();
        disjoint_first.execute(&root, "BEGIN").unwrap();
        disjoint_second.execute(&root, "BEGIN").unwrap();
        disjoint_first
            .execute(
                &root,
                "UPDATE concurrent_heap_disjoint_rows SET value = 10 WHERE value = 0",
            )
            .unwrap();
        disjoint_second
            .execute(
                &root,
                "UPDATE concurrent_heap_disjoint_rows SET value = 20 WHERE value = 1",
            )
            .unwrap();
        disjoint_first.execute(&root, "COMMIT").unwrap();
        disjoint_second.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "concurrent_heap_disjoint_rows")
                .unwrap()
                .columns[0],
            vec![Scalar::Long(10), Scalar::Long(20), Scalar::Long(2)]
        );

        execute(
            &root,
            "CREATE TABLE concurrent_heap_delete_rows (value bigint)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO concurrent_heap_delete_rows VALUES (0), (1), (2)",
        )
        .unwrap();
        let mut delete_first = Session::new();
        let mut update_second = Session::new();
        delete_first.execute(&root, "BEGIN").unwrap();
        update_second.execute(&root, "BEGIN").unwrap();
        delete_first
            .execute(
                &root,
                "DELETE FROM concurrent_heap_delete_rows WHERE value = 0",
            )
            .unwrap();
        update_second
            .execute(
                &root,
                "UPDATE concurrent_heap_delete_rows SET value = 10 WHERE value = 1",
            )
            .unwrap();
        delete_first.execute(&root, "COMMIT").unwrap();
        update_second.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "concurrent_heap_delete_rows")
                .unwrap()
                .columns[0],
            vec![Scalar::Long(10), Scalar::Long(2)]
        );

        let mut update_first = Session::new();
        let mut update_second = Session::new();
        update_first.execute(&root, "BEGIN").unwrap();
        update_second.execute(&root, "BEGIN").unwrap();
        update_first
            .execute(
                &root,
                "UPDATE concurrent_heap_rows SET value = 10 WHERE value = 0",
            )
            .unwrap();
        let waiter_owner = update_second.transaction_root.as_ref().unwrap().clone();
        let thread_root = root.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = update_second
                .execute(
                    &thread_root,
                    "UPDATE concurrent_heap_rows SET value = 20 WHERE value = 0 RETURNING value",
                )
                .and_then(|result| {
                    update_second.execute(&thread_root, "COMMIT")?;
                    Ok(result.rows)
                });
            done_tx.send(result).unwrap();
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&waiter_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "unkeyed overlapping writer did not wait for row identity"
            );
            std::thread::yield_now();
        }
        update_first.execute(&root, "COMMIT").unwrap();
        assert!(done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
            .unwrap()
            .is_empty());
        assert_eq!(
            open_table(&root, "concurrent_heap_rows").unwrap().columns[0],
            vec![
                Scalar::Long(10),
                Scalar::Long(1),
                Scalar::Long(2),
                Scalar::Long(3),
                Scalar::Long(4)
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn transaction_modes_keep_repeatable_snapshot_and_enforce_read_only() {
        let root = data_dir();
        execute(&root, "CREATE TABLE mode_rows (id bigint PRIMARY KEY)").unwrap();
        execute(
            &root,
            "CREATE TABLE mode_other_rows (id bigint PRIMARY KEY)",
        )
        .unwrap();
        execute(&root, "INSERT INTO mode_rows VALUES (1)").unwrap();
        execute(&root, "INSERT INTO mode_other_rows VALUES (1)").unwrap();

        let mut reader = Session::new();
        reader.execute(&root, "BEGIN").unwrap();
        reader
            .execute(
                &root,
                "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY",
            )
            .unwrap();
        assert_eq!(
            reader
                .execute(&root, "SHOW transaction_isolation")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("repeatable read".to_owned())]]
        );
        assert_eq!(
            reader
                .execute(&root, "SHOW transaction_read_only")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("on".to_owned())]]
        );
        assert_eq!(
            reader
                .execute(&root, "SHOW transaction_deferrable")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("off".to_owned())]]
        );
        assert_eq!(
            reader
                .execute(
                    &root,
                    "SELECT current_setting('transaction_isolation', true)",
                )
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("repeatable read".to_owned())]]
        );
        assert_eq!(
            reader
                .execute(
                    &root,
                    "SELECT pg_catalog.current_setting('transaction_read_only', false) FROM mode_rows",
                )
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("on".to_owned())]]
        );
        assert_eq!(
            reader
                .execute(&root, "SELECT count(*) FROM mode_rows")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(1)]]
        );
        execute(&root, "INSERT INTO mode_rows VALUES (2)").unwrap();
        assert_eq!(
            reader
                .execute(&root, "SELECT count(*) FROM mode_rows")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(1)]]
        );
        assert!(reader
            .execute(&root, "INSERT INTO mode_rows VALUES (3)")
            .is_err());
        assert_eq!(reader.status(), b'E');
        reader.execute(&root, "ROLLBACK").unwrap();

        assert_eq!(
            reader
                .execute(&root, "SHOW transaction_isolation")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("read committed".to_owned())]]
        );

        let mut session_defaults = Session::new();
        session_defaults
            .execute(
                &root,
                "SET SESSION CHARACTERISTICS AS TRANSACTION ISOLATION LEVEL SERIALIZABLE READ ONLY DEFERRABLE",
            )
            .unwrap();
        assert_eq!(
            session_defaults
                .execute(&root, "SHOW transaction_isolation")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("serializable".to_owned())]]
        );
        assert_eq!(
            session_defaults
                .execute(&root, "SHOW transaction_read_only")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("on".to_owned())]]
        );
        assert_eq!(
            session_defaults
                .execute(&root, "SHOW transaction_deferrable")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("on".to_owned())]]
        );
        assert_eq!(
            session_defaults
                .execute(
                    &root,
                    "SELECT current_setting('default_transaction_isolation', true)",
                )
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("serializable".to_owned())]]
        );
        assert_eq!(
            session_defaults
                .execute(&root, "SHOW default_transaction_read_only")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("on".to_owned())]]
        );

        let mut late_setting = Session::new();
        late_setting.execute(&root, "BEGIN").unwrap();
        late_setting
            .execute(&root, "SELECT count(*) FROM mode_rows")
            .unwrap();
        assert!(late_setting
            .execute(&root, "SET TRANSACTION READ ONLY")
            .is_err());
        assert_eq!(late_setting.status(), b'E');
        late_setting.execute(&root, "ROLLBACK").unwrap();

        let mut repeatable_writer = Session::new();
        repeatable_writer
            .execute(&root, "BEGIN ISOLATION LEVEL REPEATABLE READ READ WRITE")
            .unwrap();
        assert_eq!(
            repeatable_writer
                .execute(&root, "SELECT count(*) FROM mode_other_rows")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(1)]]
        );
        execute(&root, "INSERT INTO mode_other_rows VALUES (2)").unwrap();
        repeatable_writer
            .execute(&root, "INSERT INTO mode_rows VALUES (3)")
            .unwrap();
        assert_eq!(
            repeatable_writer
                .execute(&root, "SELECT count(*) FROM mode_other_rows")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(1)]]
        );
        repeatable_writer.execute(&root, "COMMIT").unwrap();
        assert_eq!(open_table(&root, "mode_other_rows").unwrap().row_count(), 2);

        let mut serializable = Session::new();
        serializable
            .execute(
                &root,
                "START TRANSACTION ISOLATION LEVEL SERIALIZABLE READ WRITE",
            )
            .unwrap();
        serializable
            .execute(&root, "INSERT INTO mode_rows VALUES (4)")
            .unwrap();
        serializable.execute(&root, "COMMIT").unwrap();
        assert_eq!(open_table(&root, "mode_rows").unwrap().row_count(), 4);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn default_transaction_settings_follow_set_local_savepoint_and_rollback_scope() {
        let root = data_dir();
        let mut session = Session::new();

        session
            .execute(&root, "SET default_transaction_isolation = 'serializable'")
            .unwrap();
        assert_eq!(
            session
                .execute(&root, "SHOW default_transaction_isolation")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("serializable".to_owned())]]
        );

        session.execute(&root, "BEGIN").unwrap();
        assert!(matches!(
            session.isolation,
            TransactionIsolation::Serializable
        ));
        session
            .execute(&root, "SET default_transaction_read_only = on")
            .unwrap();
        assert_eq!(
            session
                .execute(&root, "SHOW default_transaction_read_only")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("on".to_owned())]]
        );
        session.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(
            session
                .execute(&root, "SHOW default_transaction_read_only")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("off".to_owned())]]
        );

        session.execute(&root, "BEGIN").unwrap();
        session.execute(&root, "SAVEPOINT before_defaults").unwrap();
        session
            .execute(
                &root,
                "SET default_transaction_isolation TO 'repeatable read'",
            )
            .unwrap();
        session
            .execute(&root, "SET LOCAL default_transaction_read_only = true")
            .unwrap();
        session
            .execute(&root, "SET LOCAL default_transaction_deferrable = on")
            .unwrap();
        assert_eq!(
            session
                .execute(&root, "SHOW default_transaction_read_only")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("on".to_owned())]]
        );
        session
            .execute(&root, "ROLLBACK TO SAVEPOINT before_defaults")
            .unwrap();
        assert_eq!(
            session
                .execute(&root, "SHOW default_transaction_isolation")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("serializable".to_owned())]]
        );
        assert_eq!(
            session
                .execute(&root, "SHOW default_transaction_read_only")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("off".to_owned())]]
        );
        session
            .execute(
                &root,
                "SET default_transaction_isolation = 'repeatable read'",
            )
            .unwrap();
        session.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            session
                .execute(&root, "SHOW default_transaction_isolation")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("repeatable read".to_owned())]]
        );
        session.execute(&root, "BEGIN").unwrap();
        assert!(matches!(
            session.isolation,
            TransactionIsolation::RepeatableRead
        ));
        session
            .execute(&root, "SET default_transaction_read_only = on")
            .unwrap();
        session
            .execute(&root, "SET LOCAL default_transaction_read_only = off")
            .unwrap();
        session.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            session
                .execute(&root, "SHOW default_transaction_read_only")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("on".to_owned())]]
        );
        session
            .execute(&root, "RESET default_transaction_isolation")
            .unwrap();
        assert_eq!(
            session
                .execute(&root, "SHOW default_transaction_isolation")
                .unwrap()
                .rows,
            vec![vec![Scalar::Text("read committed".to_owned())]]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn transaction_control_errors_use_postgresql_sqlstates() {
        let root = data_dir();
        execute(&root, "CREATE TABLE transaction_error_rows (id bigint)").unwrap();
        let no_savepoint = execute(&root, "SAVEPOINT outside_block").unwrap_err();
        assert_eq!(no_savepoint.sqlstate.as_deref(), Some("25P01"));

        let mut session = Session::new();
        let no_transaction = session
            .execute(&root, "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
            .unwrap_err();
        assert_eq!(no_transaction.sqlstate.as_deref(), Some("25P01"));

        session.execute(&root, "BEGIN").unwrap();
        session
            .execute(&root, "SELECT id FROM transaction_error_rows")
            .unwrap();
        let late_mode = session
            .execute(&root, "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
            .unwrap_err();
        assert_eq!(late_mode.sqlstate.as_deref(), Some("25001"));
        session.execute(&root, "ROLLBACK").unwrap();

        session.execute(&root, "BEGIN READ ONLY").unwrap();
        let read_only_write = session
            .execute(&root, "INSERT INTO transaction_error_rows VALUES (1)")
            .unwrap_err();
        assert_eq!(read_only_write.sqlstate.as_deref(), Some("25006"));
        session.execute(&root, "ROLLBACK").unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repeatable_read_snapshot_starts_at_first_statement_after_set_transaction() {
        let root = data_dir();
        execute(&root, "CREATE TABLE snapshot_switch_rows (id bigint)").unwrap();
        execute(&root, "INSERT INTO snapshot_switch_rows VALUES (1)").unwrap();

        let mut reader = Session::new();
        reader.execute(&root, "BEGIN").unwrap();
        execute(&root, "INSERT INTO snapshot_switch_rows VALUES (2)").unwrap();
        reader
            .execute(&root, "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        execute(&root, "INSERT INTO snapshot_switch_rows VALUES (3)").unwrap();

        let count = |reader: &mut Session| {
            reader
                .execute(&root, "SELECT count(*) FROM snapshot_switch_rows")
                .unwrap()
                .rows
        };
        assert_eq!(count(&mut reader), vec![vec![Scalar::Long(3)]]);
        execute(&root, "INSERT INTO snapshot_switch_rows VALUES (4)").unwrap();
        assert_eq!(count(&mut reader), vec![vec![Scalar::Long(3)]]);
        reader.execute(&root, "COMMIT").unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repeatable_read_merges_disjoint_row_updates_and_rejects_same_row_updates() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE repeatable_write_rows (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO repeatable_write_rows VALUES (1, 10), (2, 20)",
        )
        .unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        first
            .execute(&root, "BEGIN ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        second
            .execute(&root, "BEGIN ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        first
            .execute(
                &root,
                "UPDATE repeatable_write_rows SET value = 11 WHERE id = 1",
            )
            .unwrap();
        second
            .execute(
                &root,
                "UPDATE repeatable_write_rows SET value = 22 WHERE id = 2",
            )
            .unwrap();
        first.execute(&root, "COMMIT").unwrap();
        second.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "repeatable_write_rows").unwrap().columns[1],
            vec![Scalar::Long(11), Scalar::Long(22)]
        );

        let mut first = Session::new();
        let mut second = Session::new();
        first
            .execute(&root, "BEGIN ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        second
            .execute(&root, "BEGIN ISOLATION LEVEL REPEATABLE READ")
            .unwrap();
        first
            .execute(
                &root,
                "UPDATE repeatable_write_rows SET value = 12 WHERE id = 1",
            )
            .unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root_for_thread = root.clone();
        let second_owner = second.transaction_root.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = second.execute(
                &root_for_thread,
                "UPDATE repeatable_write_rows SET value = 13 WHERE id = 1",
            );
            let outcome = match result {
                Ok(_) => (None, second.status()),
                Err(error) => {
                    let sqlstate = error.sqlstate;
                    let status = second.status();
                    second.execute(&root_for_thread, "ROLLBACK").unwrap();
                    (sqlstate, status)
                }
            };
            done_tx.send(outcome).unwrap();
        });
        started_rx.recv().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let is_waiting = ROW_WRITE_LOCKS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .waits_for
                .contains_key(&second_owner);
            if is_waiting {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "same-row REPEATABLE READ UPDATE did not wait for the row lock"
            );
            std::thread::yield_now();
        }
        first.execute(&root, "COMMIT").unwrap();
        let (sqlstate, status) = done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(sqlstate.as_deref(), Some("40001"));
        assert_eq!(status, b'E');
        assert_eq!(
            open_table(&root, "repeatable_write_rows").unwrap().columns[1],
            vec![Scalar::Long(12), Scalar::Long(22)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn commit_and_rollback_chain_reopen_with_current_transaction_modes() {
        let root = data_dir();
        execute(&root, "CREATE TABLE chained_rows (id bigint)").unwrap();
        let mut session = Session::new();
        session
            .execute(
                &root,
                "BEGIN ISOLATION LEVEL REPEATABLE READ READ WRITE NOT DEFERRABLE",
            )
            .unwrap();
        session
            .execute(&root, "INSERT INTO chained_rows VALUES (1)")
            .unwrap();
        session.execute(&root, "COMMIT AND CHAIN").unwrap();
        assert_eq!(session.status(), b'T');
        assert!(matches!(
            session.isolation,
            TransactionIsolation::RepeatableRead
        ));
        assert!(!session.read_only);
        assert!(!session.deferrable);
        session
            .execute(&root, "INSERT INTO chained_rows VALUES (2)")
            .unwrap();
        session.execute(&root, "ROLLBACK WORK AND CHAIN").unwrap();
        assert_eq!(session.status(), b'T');
        assert!(matches!(
            session.isolation,
            TransactionIsolation::RepeatableRead
        ));
        assert_eq!(open_table(&root, "chained_rows").unwrap().row_count(), 1);
        session.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(session.status(), b'I');
        session.execute(&root, "BEGIN").unwrap();
        session.execute(&root, "COMMIT WORK AND NO CHAIN").unwrap();
        assert_eq!(session.status(), b'I');
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_transactions_allow_disjoint_writes_and_abort_read_write_cycles() {
        let root = data_dir();
        execute(&root, "CREATE TABLE ssi_left (id bigint, active boolean)").unwrap();
        execute(&root, "CREATE TABLE ssi_right (id bigint, active boolean)").unwrap();
        execute(&root, "INSERT INTO ssi_left VALUES (1, true)").unwrap();
        execute(&root, "INSERT INTO ssi_right VALUES (1, true)").unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        first
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        second
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        first
            .execute(&root, "SELECT count(*) FROM ssi_left")
            .unwrap();
        second
            .execute(&root, "SELECT count(*) FROM ssi_right")
            .unwrap();
        first
            .execute(&root, "UPDATE ssi_left SET active = false WHERE id = 1")
            .unwrap();
        second
            .execute(&root, "UPDATE ssi_right SET active = false WHERE id = 1")
            .unwrap();
        first.execute(&root, "COMMIT").unwrap();
        second.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "ssi_left").unwrap().columns[1],
            vec![Scalar::Boolean(false)]
        );
        assert_eq!(
            open_table(&root, "ssi_right").unwrap().columns[1],
            vec![Scalar::Boolean(false)]
        );

        execute(&root, "UPDATE ssi_left SET active = true").unwrap();
        execute(&root, "UPDATE ssi_right SET active = true").unwrap();
        let mut first = Session::new();
        let mut second = Session::new();
        first
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        second
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        for session in [&mut first, &mut second] {
            session
                .execute(&root, "SELECT count(*) FROM ssi_left WHERE active = true")
                .unwrap();
            session
                .execute(&root, "SELECT count(*) FROM ssi_right WHERE active = true")
                .unwrap();
        }
        first
            .execute(&root, "UPDATE ssi_left SET active = false WHERE id = 1")
            .unwrap();
        second
            .execute(&root, "UPDATE ssi_right SET active = false WHERE id = 1")
            .unwrap();
        first.execute(&root, "COMMIT").unwrap();
        let serialization_failure = second.execute(&root, "COMMIT");
        assert!(serialization_failure.is_err(), "{serialization_failure:?}");
        assert_eq!(second.status(), b'I');
        assert_eq!(
            open_table(&root, "ssi_left").unwrap().columns[1],
            vec![Scalar::Boolean(false)]
        );
        assert_eq!(
            open_table(&root, "ssi_right").unwrap().columns[1],
            vec![Scalar::Boolean(true)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_primary_key_points_avoid_false_table_level_cycles() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_point_rows (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_point_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_point_rows VALUES (1, true), (2, true)",
        )
        .unwrap();
        execute(&root, "INSERT INTO ssi_point_guard VALUES (1, true)").unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        first
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        second
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        first
            .execute(&root, "SELECT id FROM ssi_point_rows WHERE id = 1")
            .unwrap();
        second
            .execute(&root, "SELECT id FROM ssi_point_guard WHERE id = 1")
            .unwrap();
        first
            .execute(
                &root,
                "UPDATE ssi_point_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        second
            .execute(
                &root,
                "UPDATE ssi_point_rows SET active = false WHERE id = 2",
            )
            .unwrap();
        first.execute(&root, "COMMIT").unwrap();
        second.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "ssi_point_rows").unwrap().columns[1],
            vec![Scalar::Boolean(true), Scalar::Boolean(false)]
        );
        assert_eq!(
            open_table(&root, "ssi_point_guard").unwrap().columns[1],
            vec![Scalar::Boolean(false)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_unique_secondary_points_track_conflicting_values_only() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_unique_rows (id bigint PRIMARY KEY, tenant_id bigint, email text, active boolean, CONSTRAINT ssi_unique_rows_tenant_email_key UNIQUE (tenant_id, email))",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_unique_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(&root, "INSERT INTO ssi_unique_guard VALUES (1, true)").unwrap();

        let mut reader = Session::new();
        let mut writer = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        writer
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "SELECT id FROM ssi_unique_rows WHERE tenant_id = 7 AND email = 'future@example.test'",
            )
            .unwrap();
        writer
            .execute(&root, "SELECT active FROM ssi_unique_guard WHERE id = 1")
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_unique_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "INSERT INTO ssi_unique_rows VALUES (1, 7, 'future@example.test', true)",
            )
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        let serialization_failure = writer.execute(&root, "COMMIT");
        assert_eq!(
            serialization_failure.unwrap_err().sqlstate.as_deref(),
            Some("40001")
        );
        assert_eq!(writer.status(), b'I');
        assert_eq!(open_table(&root, "ssi_unique_rows").unwrap().row_count(), 0);

        execute(
            &root,
            "UPDATE ssi_unique_guard SET active = true WHERE id = 1",
        )
        .unwrap();
        let mut reader = Session::new();
        let mut writer = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        writer
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "SELECT id FROM ssi_unique_rows WHERE tenant_id = 7 AND email = 'future@example.test'",
            )
            .unwrap();
        writer
            .execute(&root, "SELECT active FROM ssi_unique_guard WHERE id = 1")
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_unique_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "INSERT INTO ssi_unique_rows VALUES (2, 8, 'other@example.test', true)",
            )
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        writer.execute(&root, "COMMIT").unwrap();
        assert_eq!(open_table(&root, "ssi_unique_rows").unwrap().row_count(), 1);

        execute(
            &root,
            "UPDATE ssi_unique_guard SET active = true WHERE id = 1",
        )
        .unwrap();
        let mut reader = Session::new();
        let mut updater = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        updater
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "SELECT id FROM ssi_unique_rows WHERE tenant_id = 8 AND email = 'updated@example.test'",
            )
            .unwrap();
        updater
            .execute(&root, "SELECT active FROM ssi_unique_guard WHERE id = 1")
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_unique_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        updater
            .execute(
                &root,
                "UPDATE ssi_unique_rows SET email = 'updated@example.test' WHERE id = 2",
            )
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            updater
                .execute(&root, "COMMIT")
                .unwrap_err()
                .sqlstate
                .as_deref(),
            Some("40001")
        );
        assert_eq!(
            open_table(&root, "ssi_unique_rows").unwrap().columns[2],
            vec![Scalar::Text("other@example.test".into())]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_unique_points_track_writes_without_primary_key() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_unique_heap (email text UNIQUE, note bigint)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_unique_heap_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(&root, "INSERT INTO ssi_unique_heap VALUES ('old', 1)").unwrap();
        execute(&root, "INSERT INTO ssi_unique_heap_guard VALUES (1, true)").unwrap();

        let mut reader = Session::new();
        let mut writer = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        writer
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "SELECT email FROM ssi_unique_heap WHERE email = 'old'",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "SELECT id FROM ssi_unique_heap_guard WHERE id = 1 AND active = true",
            )
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_unique_heap_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "UPDATE ssi_unique_heap SET email = 'new' WHERE email = 'old'",
            )
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        let conflict = writer.execute(&root, "COMMIT").unwrap_err();
        assert_eq!(conflict.sqlstate.as_deref(), Some("40001"));

        execute(&root, "UPDATE ssi_unique_heap_guard SET active = true").unwrap();
        let mut reader = Session::new();
        let mut writer = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        writer
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "SELECT email FROM ssi_unique_heap WHERE email = 'unrelated'",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "SELECT id FROM ssi_unique_heap_guard WHERE id = 1 AND active = true",
            )
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_unique_heap_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "UPDATE ssi_unique_heap SET email = 'changed' WHERE email = 'new'",
            )
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        writer.execute(&root, "COMMIT").unwrap();

        execute(&root, "UPDATE ssi_unique_heap_guard SET active = true").unwrap();
        let mut reader = Session::new();
        let mut writer = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        writer
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "SELECT email FROM ssi_unique_heap WHERE email = 'phantom'",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "SELECT id FROM ssi_unique_heap_guard WHERE id = 1 AND active = true",
            )
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_unique_heap_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        writer
            .execute(&root, "INSERT INTO ssi_unique_heap VALUES ('phantom', 3)")
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        let conflict = writer.execute(&root, "COMMIT").unwrap_err();
        assert_eq!(conflict.sqlstate.as_deref(), Some("40001"));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_unique_ranges_track_phantoms_without_primary_key() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_unique_range_heap (score bigint UNIQUE, note bigint)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_unique_range_heap_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_unique_range_heap VALUES (10, 1), (20, 2)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_unique_range_heap_guard VALUES (1, true)",
        )
        .unwrap();

        for (phantom, should_abort) in [(12, true), (30, false)] {
            execute(
                &root,
                "UPDATE ssi_unique_range_heap_guard SET active = true",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT score FROM ssi_unique_range_heap WHERE score BETWEEN 10 AND 15",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    "SELECT id FROM ssi_unique_range_heap_guard WHERE id = 1 AND active = true",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_unique_range_heap_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    &format!("INSERT INTO ssi_unique_range_heap VALUES ({phantom}, 9)"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = writer.execute(&root, "COMMIT");
            assert_eq!(outcome.is_err(), should_abort, "phantom score {phantom}");
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }

        execute(
            &root,
            "UPDATE ssi_unique_range_heap_guard SET active = true",
        )
        .unwrap();
        let mut reader = Session::new();
        let mut updater = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        updater
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "SELECT score FROM ssi_unique_range_heap WHERE score BETWEEN 10 AND 15",
            )
            .unwrap();
        updater
            .execute(
                &root,
                "SELECT id FROM ssi_unique_range_heap_guard WHERE id = 1 AND active = true",
            )
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_unique_range_heap_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        updater
            .execute(
                &root,
                "UPDATE ssi_unique_range_heap SET score = 12 WHERE score = 20",
            )
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            updater
                .execute(&root, "COMMIT")
                .unwrap_err()
                .sqlstate
                .as_deref(),
            Some("40001")
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_equality_predicates_track_heap_writes_without_indexes() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_heap_predicate (note bigint, payload text)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_heap_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(&root, "INSERT INTO ssi_heap_predicate VALUES (7, 'old')").unwrap();
        execute(&root, "INSERT INTO ssi_heap_guard VALUES (1, true)").unwrap();

        let mut reader = Session::new();
        let mut writer = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        writer
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "SELECT payload FROM ssi_heap_predicate WHERE note = 7",
            )
            .unwrap();
        writer
            .execute(&root, "SELECT active FROM ssi_heap_guard WHERE id = 1")
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_heap_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "UPDATE ssi_heap_predicate SET note = 8 WHERE note = 7",
            )
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            writer
                .execute(&root, "COMMIT")
                .unwrap_err()
                .sqlstate
                .as_deref(),
            Some("40001")
        );

        execute(
            &root,
            "UPDATE ssi_heap_guard SET active = true WHERE id = 1",
        )
        .unwrap();
        let mut reader = Session::new();
        let mut writer = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        writer
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "SELECT payload FROM ssi_heap_predicate WHERE note = 99",
            )
            .unwrap();
        writer
            .execute(&root, "SELECT active FROM ssi_heap_guard WHERE id = 1")
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_heap_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "UPDATE ssi_heap_predicate SET payload = 'changed' WHERE note = 7",
            )
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        writer.execute(&root, "COMMIT").unwrap();

        execute(
            &root,
            "UPDATE ssi_heap_guard SET active = true WHERE id = 1",
        )
        .unwrap();
        let mut reader = Session::new();
        let mut writer = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        writer
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "SELECT payload FROM ssi_heap_predicate WHERE note IN (10, 11)",
            )
            .unwrap();
        writer
            .execute(&root, "SELECT active FROM ssi_heap_guard WHERE id = 1")
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_heap_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "INSERT INTO ssi_heap_predicate VALUES (11, 'phantom')",
            )
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            writer
                .execute(&root, "COMMIT")
                .unwrap_err()
                .sqlstate
                .as_deref(),
            Some("40001")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_numeric_ranges_track_unindexed_heap_phantoms() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_heap_range (score bigint, payload text)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_heap_range_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_range VALUES (5, 'low'), (30, 'high')",
        )
        .unwrap();
        execute(&root, "INSERT INTO ssi_heap_range_guard VALUES (1, true)").unwrap();

        execute(
            &root,
            "INSERT INTO ssi_heap_range VALUES (12, 'delete target')",
        )
        .unwrap();
        for (score, should_abort) in [(12, true), (20, false)] {
            execute(
                &root,
                "UPDATE ssi_heap_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT payload FROM ssi_heap_range WHERE score >= 10 AND score < 15",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    &format!("INSERT INTO ssi_heap_range VALUES ({score}, 'new')"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = writer.execute(&root, "COMMIT");
            assert_eq!(outcome.is_err(), should_abort, "score {score}");
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }

        for (score, should_abort) in [(12, true), (20, false)] {
            execute(
                &root,
                "INSERT INTO ssi_heap_range VALUES (30, 'update source')",
            )
            .unwrap();
            execute(
                &root,
                "UPDATE ssi_heap_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut updater = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            updater
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT payload FROM ssi_heap_range WHERE score >= 10 AND score < 15",
                )
                .unwrap();
            updater
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            updater
                .execute(
                    &root,
                    &format!("UPDATE ssi_heap_range SET score = {score} WHERE score = 30"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = updater.execute(&root, "COMMIT");
            assert_eq!(outcome.is_err(), should_abort, "updated score {score}");
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }

        for (score, should_abort) in [(12, true), (20, false)] {
            execute(
                &root,
                "UPDATE ssi_heap_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut deleter = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            deleter
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT payload FROM ssi_heap_range WHERE score >= 10 AND score < 15",
                )
                .unwrap();
            deleter
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            deleter
                .execute(
                    &root,
                    &format!("DELETE FROM ssi_heap_range WHERE score = {score}"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = deleter.execute(&root, "COMMIT");
            assert_eq!(outcome.is_err(), should_abort, "deleted score {score}");
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_composite_points_track_heap_rows_without_false_column_conflicts() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_heap_composite (tenant bigint, score bigint, payload text)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_heap_composite_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_composite VALUES (1, 10, 'match')",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_composite_guard VALUES (1, true)",
        )
        .unwrap();

        for (tenant, score, should_abort) in [(1, 11, false), (1, 10, true), (2, 20, true)] {
            execute(
                &root,
                "UPDATE ssi_heap_composite_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT payload FROM ssi_heap_composite WHERE (tenant = 1 AND score = 10) OR (tenant = 2 AND score = 20)",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_composite_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_composite_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    &format!("INSERT INTO ssi_heap_composite VALUES ({tenant}, {score}, 'new')"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = writer.execute(&root, "COMMIT");
            assert_eq!(outcome.is_err(), should_abort, "composite score {score}");
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_composite_prefix_ranges_track_unindexed_heap_phantoms() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_heap_composite_range (score bigint, tenant bigint, payload text)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_heap_composite_range_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_composite_range VALUES (5, 1, 'low'), (30, 1, 'high'), (12, 2, 'other tenant')",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_composite_range_guard VALUES (1, true)",
        )
        .unwrap();

        for (tenant, score, should_abort) in [
            (1, 12, true),
            (1, 20, false),
            (1, 10, true),
            (1, 15, false),
            (4, 22, false),
            (2, 12, true),
            (3, 22, true),
        ] {
            execute(
                &root,
                "UPDATE ssi_heap_composite_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT payload FROM ssi_heap_composite_range WHERE (tenant IN (1, 2) AND score >= 10 AND score < 15) OR (tenant = 3 AND score BETWEEN 20 AND 25)",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_composite_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_composite_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    &format!(
                        "INSERT INTO ssi_heap_composite_range VALUES ({score}, {tenant}, 'new')"
                    ),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = writer.execute(&root, "COMMIT");
            assert_eq!(
                outcome.is_err(),
                should_abort,
                "tenant={tenant}, score={score}"
            );
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }

        for score in [12, 20] {
            execute(
                &root,
                &format!(
                    "INSERT INTO ssi_heap_composite_range VALUES ({score}, 1, 'delete target')"
                ),
            )
            .unwrap();
        }
        for (score, should_abort) in [(12, true), (20, false)] {
            execute(
                &root,
                "UPDATE ssi_heap_composite_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut deleter = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            deleter
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT payload FROM ssi_heap_composite_range WHERE (tenant IN (1, 2) AND score >= 10 AND score < 15) OR (tenant = 3 AND score BETWEEN 20 AND 25)",
                )
                .unwrap();
            deleter
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_composite_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_composite_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            deleter
                .execute(
                    &root,
                    &format!(
                        "DELETE FROM ssi_heap_composite_range WHERE tenant = 1 AND score = {score} AND payload = 'delete target'"
                    ),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = deleter.execute(&root, "COMMIT");
            assert_eq!(outcome.is_err(), should_abort, "deleted score {score}");
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }

        for (payload, score, should_abort) in [("move-in", 12, true), ("move-out", 20, false)] {
            execute(
                &root,
                &format!("INSERT INTO ssi_heap_composite_range VALUES (30, 1, '{payload}')"),
            )
            .unwrap();
            execute(
                &root,
                "UPDATE ssi_heap_composite_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut updater = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            updater
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT payload FROM ssi_heap_composite_range WHERE (tenant IN (1, 2) AND score >= 10 AND score < 15) OR (tenant = 3 AND score BETWEEN 20 AND 25)",
                )
                .unwrap();
            updater
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_composite_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_composite_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            updater
                .execute(
                    &root,
                    &format!(
                        "UPDATE ssi_heap_composite_range SET score = {score} WHERE tenant = 1 AND score = 30 AND payload = '{payload}'"
                    ),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = updater.execute(&root, "COMMIT");
            assert_eq!(outcome.is_err(), should_abort, "updated score {score}");
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_multiple_unindexed_ranges_track_matching_phantoms() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_heap_multi_range (a bigint, b bigint, payload text)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_heap_multi_range_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_multi_range VALUES (5, 3, 'low'), (25, 3, 'high')",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_multi_range_guard VALUES (1, true)",
        )
        .unwrap();

        for (a, b, should_abort) in [
            (12, 3, true),
            (12, 8, false),
            (25, 3, false),
            (10, 2, true),
            (20, 3, false),
        ] {
            execute(
                &root,
                "UPDATE ssi_heap_multi_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT payload FROM ssi_heap_multi_range WHERE a >= 10 AND a < 20 AND b BETWEEN 2 AND 5",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_multi_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_multi_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    &format!("INSERT INTO ssi_heap_multi_range VALUES ({a}, {b}, 'new')"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = writer.execute(&root, "COMMIT");
            assert_eq!(outcome.is_err(), should_abort, "a={a}, b={b}");
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }

        for (new_a, new_b, should_abort) in [(12, 3, true), (12, 8, false)] {
            let payload = if should_abort { "move-in" } else { "move-out" };
            execute(
                &root,
                &format!("INSERT INTO ssi_heap_multi_range VALUES (25, 3, '{payload}')"),
            )
            .unwrap();
            execute(
                &root,
                "UPDATE ssi_heap_multi_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut updater = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            updater
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT payload FROM ssi_heap_multi_range WHERE a >= 10 AND a < 20 AND b BETWEEN 2 AND 5",
                )
                .unwrap();
            updater
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_multi_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_multi_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            updater
                .execute(
                    &root,
                    &format!(
                        "UPDATE ssi_heap_multi_range SET a = {new_a}, b = {new_b} WHERE payload = '{payload}'"
                    ),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = updater.execute(&root, "COMMIT");
            assert_eq!(
                outcome.is_err(),
                should_abort,
                "updated a={new_a}, b={new_b}"
            );
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }

        for (a, b, should_abort) in [(12, 3, true), (12, 8, false)] {
            let payload = if should_abort {
                "delete-in"
            } else {
                "delete-out"
            };
            execute(
                &root,
                &format!("INSERT INTO ssi_heap_multi_range VALUES ({a}, {b}, '{payload}')"),
            )
            .unwrap();
            execute(
                &root,
                "UPDATE ssi_heap_multi_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut deleter = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            deleter
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT payload FROM ssi_heap_multi_range WHERE a >= 10 AND a < 20 AND b BETWEEN 2 AND 5",
                )
                .unwrap();
            deleter
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_multi_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_multi_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            deleter
                .execute(
                    &root,
                    &format!("DELETE FROM ssi_heap_multi_range WHERE payload = '{payload}'"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = deleter.execute(&root, "COMMIT");
            assert_eq!(outcome.is_err(), should_abort, "deleted a={a}, b={b}");
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_real_ranges_track_unindexed_float_phantoms() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_heap_real_range (score_real float, score_double double, payload text)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_heap_real_range_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_real_range VALUES (0.0, 0.0, 'origin')",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_real_range_guard VALUES (1, true)",
        )
        .unwrap();

        for (column, real, double, should_abort) in [
            ("score_real", 2.0, 100.0, true),
            ("score_real", 3.0, 100.0, false),
            ("score_real", 1.5, 100.0, true),
            ("score_real", 2.5, 100.0, false),
            ("score_double", 100.0, 2.0, true),
            ("score_double", 100.0, 3.0, false),
        ] {
            execute(
                &root,
                "UPDATE ssi_heap_real_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    &format!(
                        "SELECT payload FROM ssi_heap_real_range WHERE {column} >= 1.5 AND {column} < 2.5"
                    ),
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_real_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_real_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    &format!(
                        "INSERT INTO ssi_heap_real_range VALUES ({real:.1}, {double:.1}, 'new')"
                    ),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = writer.execute(&root, "COMMIT");
            assert_eq!(outcome.is_err(), should_abort, "{column}={real}/{double}");
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_temporal_ranges_track_unindexed_date_and_timestamp_phantoms() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_heap_temporal_range (event_date date, event_ts timestamp, payload text)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_heap_temporal_range_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_temporal_range VALUES ('2020-01-01T00:00:00Z', '2020-01-01T00:00:00Z', 'origin')",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_temporal_range_guard VALUES (1, true)",
        )
        .unwrap();

        let cases = [
            (
                "event_date",
                "event_date >= '2020-01-02T00:00:00Z' AND event_date < '2020-01-04T00:00:00Z'",
                "'2020-01-03T00:00:00Z', '2020-01-01T00:00:00Z'",
                true,
            ),
            (
                "event_date",
                "event_date >= '2020-01-02T00:00:00Z' AND event_date < '2020-01-04T00:00:00Z'",
                "'2020-01-04T00:00:00Z', '2020-01-01T00:00:00Z'",
                false,
            ),
            (
                "event_ts",
                "event_ts >= '2020-01-02T00:00:00Z' AND event_ts < '2020-01-03T00:00:00Z'",
                "'2020-01-02T00:00:00Z', '2020-01-02T12:00:00Z'",
                true,
            ),
            (
                "event_ts",
                "event_ts >= '2020-01-02T00:00:00Z' AND event_ts < '2020-01-03T00:00:00Z'",
                "'2020-01-03T00:00:00Z', '2020-01-03T00:00:00Z'",
                false,
            ),
        ];
        for (column, predicate, values, should_abort) in cases {
            execute(
                &root,
                "UPDATE ssi_heap_temporal_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    &format!("SELECT payload FROM ssi_heap_temporal_range WHERE {predicate}"),
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_temporal_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_temporal_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    &format!("INSERT INTO ssi_heap_temporal_range VALUES ({values}, 'new')"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = writer.execute(&root, "COMMIT");
            assert_eq!(outcome.is_err(), should_abort, "{column}: {values}");
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_text_predicates_track_unindexed_phantoms() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_heap_text_prefix (name text, payload text)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_heap_text_prefix_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_text_prefix VALUES ('origin', 'old')",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_text_prefix_guard VALUES (1, true)",
        )
        .unwrap();

        for (predicate, value, payload, should_abort) in [
            ("name LIKE 'al%'", "alice", "new", true),
            ("name LIKE 'al%'", "bob", "new", false),
            ("name LIKE 'alice'", "alice", "new", true),
            ("name LIKE 'alice'", "bob", "new", false),
            ("name >= 'm' AND name < 't'", "nora", "new", true),
            ("name >= 'm' AND name < 't'", "zeta", "new", false),
            (
                "name >= 'm' AND name < 't' AND payload >= 'a' AND payload < 'z'",
                "nora",
                "new",
                true,
            ),
            (
                "name >= 'm' AND name < 't' AND payload >= 'a' AND payload < 'z'",
                "nora",
                "zz",
                false,
            ),
            (
                "name >= 'm' AND name < 't' AND payload >= 'a' AND payload < 'z'",
                "zeta",
                "new",
                false,
            ),
        ] {
            execute(
                &root,
                "UPDATE ssi_heap_text_prefix_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    &format!("SELECT payload FROM ssi_heap_text_prefix WHERE {predicate}"),
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_text_prefix_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_text_prefix_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    &format!("INSERT INTO ssi_heap_text_prefix VALUES ('{value}', '{payload}')"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = writer.execute(&root, "COMMIT");
            assert_eq!(outcome.is_err(), should_abort, "{value}");
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_mixed_text_integer_ranges_track_heap_phantoms() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_heap_mixed_range (name text, score bigint, payload text)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_heap_mixed_range_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_mixed_range VALUES ('origin', 0, 'old')",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_mixed_range_guard VALUES (1, true)",
        )
        .unwrap();

        for (name, score, should_abort) in
            [("nora", 15, true), ("nora", 25, false), ("zeta", 15, false)]
        {
            execute(
                &root,
                "UPDATE ssi_heap_mixed_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT payload FROM ssi_heap_mixed_range WHERE name >= 'm' AND name < 't' AND score >= 10 AND score < 20",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_mixed_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_mixed_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    &format!("INSERT INTO ssi_heap_mixed_range VALUES ('{name}', {score}, 'new')"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = writer.execute(&root, "COMMIT");
            assert_eq!(outcome.is_err(), should_abort, "{name}/{score}");
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_mixed_text_real_ranges_track_heap_phantoms() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_heap_mixed_real_range (name text, score_float float, score_double double, payload text)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_heap_mixed_real_range_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_mixed_real_range VALUES ('origin', 0.0, 0.0, 'old')",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_heap_mixed_real_range_guard VALUES (1, true)",
        )
        .unwrap();

        for (name, float_score, double_score, should_abort) in [
            ("nora", "15.5", "15.5", true),
            ("nora", "25.0", "15.5", false),
            ("nora", "15.5", "25.0", false),
            ("zeta", "15.5", "15.5", false),
        ] {
            execute(
                &root,
                "UPDATE ssi_heap_mixed_real_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT payload FROM ssi_heap_mixed_real_range WHERE name >= 'm' AND name < 't' AND score_float >= 10.0 AND score_float < 20.0 AND score_double >= 10.0 AND score_double < 20.0",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    "SELECT active FROM ssi_heap_mixed_real_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_heap_mixed_real_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    &format!("INSERT INTO ssi_heap_mixed_real_range VALUES ('{name}', {float_score}, {double_score}, 'new')"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let outcome = writer.execute(&root, "COMMIT");
            assert_eq!(
                outcome.is_err(),
                should_abort,
                "{name}/{float_score}/{double_score}"
            );
            if should_abort {
                assert_eq!(outcome.unwrap_err().sqlstate.as_deref(), Some("40001"));
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_unique_secondary_ranges_detect_only_matching_phantoms() {
        fn run_range_cycle(
            root: &Path,
            predicate: &str,
            insert: &str,
            expect_serialization_failure: bool,
        ) {
            execute(
                root,
                "UPDATE ssi_unique_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    root,
                    &format!("SELECT id FROM ssi_unique_range_rows WHERE {predicate}"),
                )
                .unwrap();
            writer
                .execute(
                    root,
                    "SELECT active FROM ssi_unique_range_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    root,
                    "UPDATE ssi_unique_range_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer.execute(root, insert).unwrap();
            let reads = reader
                .serializable_read_rows
                .get(&OsString::from("ssi_unique_range_rows"));
            let writes = writer
                .serializable_write_rows
                .get(&OsString::from("ssi_unique_range_rows"));
            let conflicts = reads.is_some_and(|reads| {
                writes.is_some_and(|writes| {
                    reads.iter().any(|read| {
                        writes
                            .iter()
                            .any(|write| serializable_row_keys_conflict(read, write))
                    })
                })
            });
            assert!(conflicts == expect_serialization_failure);
            reader.execute(root, "COMMIT").unwrap();
            let commit = writer.execute(root, "COMMIT");
            if expect_serialization_failure {
                assert_eq!(commit.unwrap_err().sqlstate.as_deref(), Some("40001"));
                assert_eq!(writer.status(), b'I');
            } else {
                commit.unwrap_or_else(|error| {
                    panic!("unexpected serialization failure for {predicate}: {error:?}")
                });
            }
        }

        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_unique_range_rows (id bigint PRIMARY KEY, score bigint UNIQUE, bucket bigint, tenant text, ordinal bigint, active boolean, CONSTRAINT ssi_unique_range_tenant_bucket_ordinal_key UNIQUE (tenant, bucket, ordinal))",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_unique_range_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(&root, "INSERT INTO ssi_unique_range_guard VALUES (1, true)").unwrap();

        run_range_cycle(
            &root,
            "tenant = 'west' AND bucket >= 10 AND bucket < 20",
            "INSERT INTO ssi_unique_range_rows VALUES (1, 1015, 15, 'west', 15, true)",
            true,
        );
        run_range_cycle(
            &root,
            "tenant = 'west' AND bucket >= 10 AND bucket < 20",
            "INSERT INTO ssi_unique_range_rows VALUES (2, 1025, 25, 'west', 25, true)",
            false,
        );
        run_range_cycle(
            &root,
            "score >= 10 AND score < 20",
            "INSERT INTO ssi_unique_range_rows VALUES (3, 15, 15, 'east', 3, true)",
            true,
        );
        run_range_cycle(
            &root,
            "score >= 10 AND score < 20",
            "INSERT INTO ssi_unique_range_rows VALUES (4, 25, 25, 'east', 4, true)",
            false,
        );
        run_range_cycle(
            &root,
            "tenant = 'west' AND bucket >= 10 AND bucket < 20",
            "INSERT INTO ssi_unique_range_rows VALUES (5, 105, 15, 'west', 5, true)",
            true,
        );
        run_range_cycle(
            &root,
            "tenant = 'west' AND bucket >= 10 AND bucket < 20",
            "INSERT INTO ssi_unique_range_rows VALUES (6, 106, 25, 'west', 6, true)",
            false,
        );
        assert_eq!(
            open_table(&root, "ssi_unique_range_rows")
                .unwrap()
                .row_count(),
            3
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_unique_secondary_ranges_track_updates_into_and_out_of_range() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_unique_update_rows (id bigint PRIMARY KEY, score bigint UNIQUE, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_unique_update_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_unique_update_rows VALUES (1, 25, true)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_unique_update_guard VALUES (1, true)",
        )
        .unwrap();

        for (new_score, expect_serialization_failure) in [(15, true), (35, false)] {
            execute(
                &root,
                "UPDATE ssi_unique_update_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT id FROM ssi_unique_update_rows WHERE score >= 10 AND score < 20",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    "SELECT active FROM ssi_unique_update_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_unique_update_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    &format!("UPDATE ssi_unique_update_rows SET score = {new_score} WHERE id = 1"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let commit = writer.execute(&root, "COMMIT");
            if expect_serialization_failure {
                assert_eq!(commit.unwrap_err().sqlstate.as_deref(), Some("40001"));
                assert_eq!(writer.status(), b'I');
            } else {
                commit.unwrap();
            }
        }

        assert_eq!(
            open_table(&root, "ssi_unique_update_rows").unwrap().columns[1],
            vec![Scalar::Long(35)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_unique_secondary_ranges_track_deletes_into_and_out_of_range() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_unique_delete_rows (id bigint PRIMARY KEY, score bigint UNIQUE, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_unique_delete_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_unique_delete_rows VALUES (1, 15, true), (2, 25, true)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_unique_delete_guard VALUES (1, true)",
        )
        .unwrap();

        for (row_id, expect_serialization_failure) in [(1, true), (2, false)] {
            execute(
                &root,
                "UPDATE ssi_unique_delete_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT id FROM ssi_unique_delete_rows WHERE score >= 10 AND score < 20",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    "SELECT active FROM ssi_unique_delete_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_unique_delete_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    &format!("DELETE FROM ssi_unique_delete_rows WHERE id = {row_id}"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let commit = writer.execute(&root, "COMMIT");
            if expect_serialization_failure {
                assert_eq!(commit.unwrap_err().sqlstate.as_deref(), Some("40001"));
                assert_eq!(writer.status(), b'I');
            } else {
                commit.unwrap();
            }
        }

        assert_eq!(
            open_table(&root, "ssi_unique_delete_rows").unwrap().columns[0],
            vec![Scalar::Long(1)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_composite_unique_ranges_track_deletes_into_and_out_of_range() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_composite_unique_delete_rows (id bigint PRIMARY KEY, tenant text, bucket bigint, ordinal bigint, active boolean, CONSTRAINT ssi_composite_unique_delete_key UNIQUE (tenant, bucket, ordinal))",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_composite_unique_delete_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_composite_unique_delete_rows VALUES (1, 'west', 15, 15, true), (2, 'west', 25, 25, true)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_composite_unique_delete_guard VALUES (1, true)",
        )
        .unwrap();

        for (row_id, expect_serialization_failure) in [(1, true), (2, false)] {
            execute(
                &root,
                "UPDATE ssi_composite_unique_delete_guard SET active = true WHERE id = 1",
            )
            .unwrap();
            let mut reader = Session::new();
            let mut writer = Session::new();
            reader
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            writer
                .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
                .unwrap();
            reader
                .execute(
                    &root,
                    "SELECT id FROM ssi_composite_unique_delete_rows WHERE tenant = 'west' AND bucket >= 10 AND bucket < 20",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    "SELECT active FROM ssi_composite_unique_delete_guard WHERE id = 1",
                )
                .unwrap();
            reader
                .execute(
                    &root,
                    "UPDATE ssi_composite_unique_delete_guard SET active = false WHERE id = 1",
                )
                .unwrap();
            writer
                .execute(
                    &root,
                    &format!("DELETE FROM ssi_composite_unique_delete_rows WHERE id = {row_id}"),
                )
                .unwrap();
            reader.execute(&root, "COMMIT").unwrap();
            let commit = writer.execute(&root, "COMMIT");
            if expect_serialization_failure {
                assert_eq!(commit.unwrap_err().sqlstate.as_deref(), Some("40001"));
                assert_eq!(writer.status(), b'I');
            } else {
                commit.unwrap();
            }
        }

        assert_eq!(
            open_table(&root, "ssi_composite_unique_delete_rows")
                .unwrap()
                .columns[0],
            vec![Scalar::Long(1)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_composite_primary_key_points_track_full_tuples() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_composite_rows (a bigint, b bigint, active boolean, CONSTRAINT ssi_composite_rows_pk PRIMARY KEY (a, b))",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_composite_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_composite_rows VALUES (1, 1, true), (1, 2, true)",
        )
        .unwrap();
        execute(&root, "INSERT INTO ssi_composite_guard VALUES (1, true)").unwrap();

        let mut first = Session::new();
        let mut second = Session::new();
        first
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        second
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        first
            .execute(
                &root,
                "SELECT a FROM ssi_composite_rows WHERE a = 1 AND b = 1",
            )
            .unwrap();
        second
            .execute(&root, "SELECT id FROM ssi_composite_guard WHERE id = 1")
            .unwrap();
        first
            .execute(
                &root,
                "UPDATE ssi_composite_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        second
            .execute(
                &root,
                "UPDATE ssi_composite_rows SET active = false WHERE a = 1 AND b = 2",
            )
            .unwrap();
        first.execute(&root, "COMMIT").unwrap();
        second.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "ssi_composite_rows").unwrap().columns[2],
            vec![Scalar::Boolean(true), Scalar::Boolean(false)]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_primary_key_ranges_detect_phantom_inserts() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_range_rows (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_range_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(&root, "INSERT INTO ssi_range_rows VALUES (1, true)").unwrap();
        execute(&root, "INSERT INTO ssi_range_guard VALUES (1, true)").unwrap();

        let mut reader = Session::new();
        let mut writer = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        writer
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "SELECT id FROM ssi_range_rows WHERE id >= 10 AND id < 20",
            )
            .unwrap();
        writer
            .execute(&root, "SELECT id FROM ssi_range_guard WHERE id = 1")
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_range_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        writer
            .execute(&root, "INSERT INTO ssi_range_rows VALUES (15, true)")
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        let serialization_failure = writer.execute(&root, "COMMIT");
        assert!(serialization_failure.is_err(), "{serialization_failure:?}");
        assert_eq!(writer.status(), b'I');
        assert_eq!(open_table(&root, "ssi_range_rows").unwrap().row_count(), 1);

        let mut reader = Session::new();
        let mut writer = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        writer
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "SELECT id FROM ssi_range_rows WHERE id BETWEEN 10 AND 20",
            )
            .unwrap();
        writer
            .execute(&root, "SELECT id FROM ssi_range_guard WHERE id = 1")
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_range_guard SET active = true WHERE id = 1",
            )
            .unwrap();
        writer
            .execute(&root, "INSERT INTO ssi_range_rows VALUES (25, true)")
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        writer.execute(&root, "COMMIT").unwrap();
        assert_eq!(open_table(&root, "ssi_range_rows").unwrap().row_count(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_composite_primary_key_ranges_detect_only_matching_phantoms() {
        let root = data_dir();
        execute(
            &root,
            "CREATE TABLE ssi_composite_range_rows (tenant_id bigint, bucket_id bigint, sequence_id bigint, active boolean, PRIMARY KEY (tenant_id, bucket_id, sequence_id))",
        )
        .unwrap();
        execute(
            &root,
            "CREATE TABLE ssi_composite_range_guard (id bigint PRIMARY KEY, active boolean)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_composite_range_guard VALUES (1, true)",
        )
        .unwrap();
        execute(
            &root,
            "INSERT INTO ssi_composite_range_rows VALUES (7, 15, 1, true)",
        )
        .unwrap();

        let mut reader = Session::new();
        let mut writer = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        writer
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_composite_range_rows SET active = false WHERE (tenant_id = 7 AND bucket_id >= 10 AND bucket_id < 20) OR (tenant_id = 8 AND bucket_id >= 30 AND bucket_id < 40)",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "SELECT active FROM ssi_composite_range_guard WHERE id = 1",
            )
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_composite_range_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "INSERT INTO ssi_composite_range_rows VALUES (8, 35, 25, true)",
            )
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        let serialization_failure = writer.execute(&root, "COMMIT");
        assert_eq!(
            serialization_failure.unwrap_err().sqlstate.as_deref(),
            Some("40001")
        );
        assert_eq!(writer.status(), b'I');
        assert_eq!(
            open_table(&root, "ssi_composite_range_rows")
                .unwrap()
                .row_count(),
            1
        );

        execute(
            &root,
            "UPDATE ssi_composite_range_guard SET active = true WHERE id = 1",
        )
        .unwrap();
        let mut reader = Session::new();
        let mut writer = Session::new();
        reader
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        writer
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        reader
            .execute(
                &root,
                "SELECT sequence_id FROM ssi_composite_range_rows WHERE (tenant_id = 7 AND bucket_id >= 10 AND bucket_id < 20) OR (tenant_id = 8 AND bucket_id >= 30 AND bucket_id < 40)",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "SELECT active FROM ssi_composite_range_guard WHERE id = 1",
            )
            .unwrap();
        reader
            .execute(
                &root,
                "UPDATE ssi_composite_range_guard SET active = false WHERE id = 1",
            )
            .unwrap();
        writer
            .execute(
                &root,
                "INSERT INTO ssi_composite_range_rows VALUES (8, 25, 15, true)",
            )
            .unwrap();
        reader.execute(&root, "COMMIT").unwrap();
        writer.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            open_table(&root, "ssi_composite_range_rows")
                .unwrap()
                .row_count(),
            2
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_foreign_key_checks_track_implicit_reads() {
        let root = data_dir();
        execute(
            &root,
            "BEGIN; CREATE TABLE ssi_fk_parent (id bigint PRIMARY KEY); CREATE TABLE ssi_fk_child (id bigint PRIMARY KEY, parent_id bigint, CONSTRAINT ssi_fk_child_parent_fk FOREIGN KEY (parent_id) REFERENCES ssi_fk_parent(id)); INSERT INTO ssi_fk_parent VALUES (1); COMMIT",
        )
        .unwrap();

        let mut insert_child = Session::new();
        let mut delete_parent = Session::new();
        insert_child
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        delete_parent
            .execute(&root, "BEGIN ISOLATION LEVEL SERIALIZABLE")
            .unwrap();
        insert_child
            .execute(&root, "INSERT INTO ssi_fk_child VALUES (1, 1)")
            .unwrap();
        delete_parent
            .execute(&root, "DELETE FROM ssi_fk_parent WHERE id = 1")
            .unwrap();

        insert_child.execute(&root, "COMMIT").unwrap();
        let error = delete_parent.execute(&root, "COMMIT").unwrap_err();
        assert_eq!(error.sqlstate.as_deref(), Some("40001"));
        assert_eq!(delete_parent.status(), b'I');
        assert_eq!(open_table(&root, "ssi_fk_parent").unwrap().row_count(), 1);
        assert_eq!(open_table(&root, "ssi_fk_child").unwrap().row_count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_read_only_deferrable_waits_for_active_transactions() {
        use std::sync::mpsc;
        use std::time::Duration;

        let root = data_dir();
        execute(&root, "CREATE TABLE safe_snapshot_rows (id bigint)").unwrap();
        let mut active = Session::new();
        active.execute(&root, "BEGIN").unwrap();

        let thread_root = root.clone();
        let (started_tx, started_rx) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let deferrable = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let mut session = Session::new();
            let result = session
                .execute(
                    &thread_root,
                    "BEGIN ISOLATION LEVEL SERIALIZABLE READ ONLY DEFERRABLE",
                )
                .map(|_| session.status());
            result_tx.send(result).unwrap();
            if session.status() == b'T' {
                session.execute(&thread_root, "ROLLBACK").unwrap();
            }
        });
        started_rx.recv().unwrap();
        assert!(matches!(
            result_rx.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));

        active.execute(&root, "ROLLBACK").unwrap();
        assert_eq!(
            result_rx
                .recv_timeout(Duration::from_secs(30))
                .unwrap()
                .unwrap(),
            b'T'
        );
        deferrable.join().unwrap();

        let mut defaults = Session::new();
        defaults
            .execute(
                &root,
                "SET SESSION CHARACTERISTICS AS TRANSACTION ISOLATION LEVEL SERIALIZABLE READ ONLY DEFERRABLE",
            )
            .unwrap();
        defaults.execute(&root, "BEGIN").unwrap();
        assert!(matches!(
            defaults.isolation,
            TransactionIsolation::Serializable
        ));
        assert!(defaults.read_only);
        assert!(defaults.deferrable);
        defaults.execute(&root, "ROLLBACK").unwrap();

        let mut configured = Session::new();
        configured.execute(&root, "BEGIN").unwrap();
        configured
            .execute(
                &root,
                "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE READ ONLY DEFERRABLE",
            )
            .unwrap();
        assert!(configured.safe_snapshot_acquired);
        configured.execute(&root, "ROLLBACK").unwrap();

        let mut writer = Session::new();
        writer.execute(&root, "BEGIN").unwrap();
        writer
            .execute(&root, "INSERT INTO safe_snapshot_rows VALUES (1)")
            .unwrap();
        let mut reader = Session::new();
        reader
            .execute(
                &root,
                "SET SESSION CHARACTERISTICS AS TRANSACTION ISOLATION LEVEL SERIALIZABLE READ ONLY DEFERRABLE",
            )
            .unwrap();
        let reader_root = root.clone();
        let (read_started_tx, read_started_rx) = mpsc::channel();
        let (read_result_tx, read_result_rx) = mpsc::channel();
        let reader_thread = std::thread::spawn(move || {
            read_started_tx.send(()).unwrap();
            read_result_tx
                .send(reader.execute(&reader_root, "SELECT count(*) FROM safe_snapshot_rows"))
                .unwrap();
        });
        read_started_rx.recv().unwrap();
        assert!(matches!(
            read_result_rx.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        writer.execute(&root, "COMMIT").unwrap();
        assert_eq!(
            read_result_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(1)]]
        );
        reader_thread.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn session_transaction_characteristics_apply_to_future_transactions() {
        let root = data_dir();
        execute(&root, "CREATE TABLE session_modes (id bigint PRIMARY KEY)").unwrap();
        execute(
            &root,
            "CREATE TABLE session_modes_external (id bigint PRIMARY KEY)",
        )
        .unwrap();
        let mut session = Session::new();
        session
            .execute(
                &root,
                "SET SESSION CHARACTERISTICS AS TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ WRITE",
            )
            .unwrap();

        session.execute(&root, "BEGIN").unwrap();
        assert_eq!(
            session
                .execute(&root, "SELECT count(*) FROM session_modes_external")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(0)]]
        );
        execute(&root, "INSERT INTO session_modes_external VALUES (1)").unwrap();
        assert_eq!(
            session
                .execute(&root, "SELECT count(*) FROM session_modes_external")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(0)]]
        );
        session
            .execute(
                &root,
                "SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY",
            )
            .unwrap();
        session.execute(&root, "SAVEPOINT session_config").unwrap();
        session
            .execute(
                &root,
                "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
            )
            .unwrap();
        session
            .execute(&root, "ROLLBACK TO SAVEPOINT session_config")
            .unwrap();
        session
            .execute(&root, "INSERT INTO session_modes VALUES (2)")
            .unwrap();
        session.execute(&root, "COMMIT").unwrap();

        session.execute(&root, "BEGIN").unwrap();
        assert!(session
            .execute(&root, "INSERT INTO session_modes VALUES (3)")
            .is_err());
        session.execute(&root, "ROLLBACK").unwrap();

        session.execute(&root, "BEGIN").unwrap();
        session
            .execute(
                &root,
                "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
            )
            .unwrap();
        session.execute(&root, "ROLLBACK").unwrap();
        session.execute(&root, "BEGIN").unwrap();
        assert!(session
            .execute(&root, "INSERT INTO session_modes VALUES (4)")
            .is_err());
        session.execute(&root, "ROLLBACK").unwrap();

        assert_eq!(
            session
                .execute(&root, "SELECT count(*) FROM session_modes")
                .unwrap()
                .rows,
            vec![vec![Scalar::Long(1)]]
        );
        assert_eq!(session.status(), b'I');
        assert!(session
            .execute(&root, "INSERT INTO session_modes VALUES (5)")
            .is_err());
        assert_eq!(session.status(), b'I');
        session
            .execute(
                &root,
                "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
            )
            .unwrap();
        session
            .execute(&root, "INSERT INTO session_modes VALUES (5)")
            .unwrap();

        assert_eq!(open_table(&root, "session_modes").unwrap().row_count(), 2);
        assert_eq!(
            open_table(&root, "session_modes_external")
                .unwrap()
                .row_count(),
            1
        );
        fs::remove_dir_all(root).unwrap();
    }
}
