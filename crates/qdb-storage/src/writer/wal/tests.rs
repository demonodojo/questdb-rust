use super::*;
use qdb_types::{PARTITION_BY_DAY, TAG_INT, TAG_STRING, TAG_TIMESTAMP, TAG_VARCHAR};
use std::path::PathBuf;

fn database(keys: &[usize]) -> PathBuf {
    database_types(keys, TAG_INT, TAG_VARCHAR, TAG_STRING)
}

fn database_types(keys: &[usize], id_tag: i32, note_tag: i32, s_tag: i32) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../target/wal-{}-{nonce}", std::process::id()));
    let columns = [
        ("id", id_tag),
        ("ts", TAG_TIMESTAMP),
        ("note", note_tag),
        ("s", s_tag),
    ]
    .map(|(name, type_tag)| ColumnDefinition {
        name: name.into(),
        type_tag,
    });
    crate::create_wal_table(&root, "events", &columns, 1, PARTITION_BY_DAY, keys, &[]).unwrap();
    root
}

fn row(id: i32, day: i64, note: &str) -> Vec<Scalar> {
    vec![
        Scalar::Int(id),
        Scalar::Timestamp(day * 86_400_000_000),
        Scalar::Text(note.into()),
        Scalar::Null,
    ]
}

#[test]
fn wal_batch_o3_dedup_before_and_after_checkpoint() {
    for keys in [&[][..], &[1, 0]] {
        let root = database(keys);
        let read = || open_table(&root, "events").unwrap();
        let write = |rows: &[Vec<Scalar>]| append_wal_rows(&root, "events", rows);
        assert!(write(&[row(1, 1, "bad"), vec![Scalar::Null; 4]]).is_err());
        assert_eq!(read().row_count(), 0);
        write(&[row(2, 2, "dos"), row(1, 1, "uno")]).unwrap();
        assert_eq!(read().columns[0], [Scalar::Int(1), Scalar::Int(2)]);
        assert_eq!(apply_wal(&root, "events").unwrap(), 1);
        write(&[
            row(1, 1, "é"),
            row(3, 1, "texto largo 🎵"),
            row(1, 1, "último"),
            row(4, 0, ""),
        ])
        .unwrap();
        let pending = read();
        let expected = if keys.is_empty() {
            vec!["", "uno", "é", "texto largo 🎵", "último", "dos"]
        } else {
            vec!["", "último", "texto largo 🎵", "dos"]
        };
        assert_eq!(
            pending.columns[2],
            expected
                .into_iter()
                .map(|s| Scalar::Text(s.into()))
                .collect::<Vec<_>>()
        );
        assert_eq!(apply_wal(&root, "events").unwrap(), 1);
        assert_eq!(apply_wal(&root, "events").unwrap(), 0);
        let persisted = read();
        assert_eq!(persisted.columns, pending.columns);
        assert_eq!(persisted.txn.partitions.len(), 3);
        assert_eq!(persisted.txn.row_count().unwrap(), persisted.row_count());
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn wal_equal_timestamps_keep_arrival_order_and_dedup_last_value() {
    // Captured from QuestDB 10.1.0 in
    // tests/fixtures/wal/timestamp_ties_oracle.json, with each batch applied.
    let batches = [
        vec![row(1, 0, "first"), row(2, 0, "second"), row(1, 0, "winner")],
        vec![row(8, 0, "a"), row(7, 0, "b"), row(1, 0, "updated")],
        vec![row(0, 0, "zero"), row(-1, 0, "negative")],
    ];
    let plain = [
        vec![(1, "first"), (2, "second"), (1, "winner")],
        vec![
            (1, "first"),
            (2, "second"),
            (1, "winner"),
            (8, "a"),
            (7, "b"),
            (1, "updated"),
        ],
        vec![
            (1, "first"),
            (2, "second"),
            (1, "winner"),
            (8, "a"),
            (7, "b"),
            (1, "updated"),
            (0, "zero"),
            (-1, "negative"),
        ],
    ];
    let dedup = [
        vec![(1, "winner"), (2, "second")],
        vec![(1, "updated"), (2, "second"), (7, "b"), (8, "a")],
        vec![
            (1, "updated"),
            (2, "second"),
            (7, "b"),
            (8, "a"),
            (-1, "negative"),
            (0, "zero"),
        ],
    ];
    for (keys, expected) in [(&[][..], plain), (&[0, 1][..], dedup)] {
        let root = database(keys);
        for (batch, expected) in batches.iter().zip(expected) {
            append_wal_rows(&root, "events", batch).unwrap();
            let check = || {
                let table = open_table(&root, "events").unwrap();
                assert_eq!(
                    table.columns[0],
                    expected
                        .iter()
                        .map(|(id, _)| Scalar::Int(*id))
                        .collect::<Vec<_>>()
                );
                assert_eq!(table.columns[1], vec![Scalar::Timestamp(0); expected.len()]);
                assert_eq!(
                    table.columns[2],
                    expected
                        .iter()
                        .map(|(_, note)| Scalar::Text((*note).into()))
                        .collect::<Vec<_>>()
                );
            };
            check();
            apply_wal(&root, "events").unwrap();
            check();
        }
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn wal_composite_text_dedup_matches_oracle() {
    // tests/fixtures/wal/composite_text_keys_oracle.json
    for (id_tag, note_tag, s_tag) in [
        (TAG_INT, TAG_VARCHAR, TAG_STRING),
        (qdb_types::TAG_LONG, TAG_STRING, TAG_VARCHAR),
    ] {
        let root = database_types(&[0, 1, 2], id_tag, note_tag, s_tag);
        let row = |id: Option<i32>, note: Option<&str>, value: &str| {
            vec![
                id.map_or(Scalar::Null, |id| {
                    if id_tag == TAG_INT {
                        Scalar::Int(id)
                    } else {
                        Scalar::Long(i64::from(id))
                    }
                }),
                Scalar::Timestamp(0),
                note.map_or(Scalar::Null, |note| Scalar::Text(note.into())),
                Scalar::Text(value.into()),
            ]
        };
        let mut batch = vec![
            row(Some(2), Some("z"), "two"),
            row(Some(1), Some("zz"), "long"),
            row(Some(1), Some("a"), "first"),
            row(Some(1), None, "null"),
            row(Some(1), Some(""), "empty"),
            row(Some(1), Some("é"), "unicode"),
            row(Some(1), Some("z"), "short"),
            row(Some(1), Some("a"), "winner"),
        ];
        let mut expected = vec![
            row(Some(1), None, "null"),
            row(Some(1), Some(""), "empty"),
            row(Some(1), Some("a"), "winner"),
            row(Some(1), Some("z"), "short"),
            row(Some(1), Some("zz"), "long"),
            row(Some(1), Some("é"), "unicode"),
            row(Some(2), Some("z"), "two"),
        ];
        if note_tag == TAG_STRING {
            batch.push(row(None, Some("z"), "id null"));
            batch.push(row(Some(1), Some("Ā"), "utf16"));
            expected.insert(0, row(None, Some("z"), "id null"));
            expected.insert(3, row(Some(1), Some("Ā"), "utf16"));
            expected.swap(6, 7);
        }
        let check = |expected: &[Vec<Scalar>]| {
            let table = open_table(&root, "events").unwrap();
            assert_eq!(table.row_count(), expected.len());
            for col in 0..4 {
                assert_eq!(
                    table.columns[col],
                    expected
                        .iter()
                        .map(|row| row[col].clone())
                        .collect::<Vec<_>>()
                );
            }
        };
        append_wal_rows(&root, "events", &batch).unwrap();
        check(&expected);
        apply_wal(&root, "events").unwrap();
        check(&expected);
        if note_tag == TAG_VARCHAR {
            append_wal_rows(
                &root,
                "events",
                &[
                    row(Some(1), Some("b"), "new"),
                    row(Some(1), Some("a"), "updated"),
                    row(Some(1), None, "updated null"),
                    row(Some(-1), Some("long unicode 🎵"), "new key"),
                ],
            )
            .unwrap();
            expected[0] = row(Some(1), None, "updated null");
            expected[2] = row(Some(1), Some("a"), "updated");
            expected.push(row(Some(-1), Some("long unicode 🎵"), "new key"));
            expected.push(row(Some(1), Some("b"), "new"));
            check(&expected);
            apply_wal(&root, "events").unwrap();
            check(&expected);
        }
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn wal_checkpoint_reuses_untouched_partitions() {
    let root = database(&[]);
    let dir = root.join("db/events");
    append_wal_rows(&root, "events", &[row(1, 1, "old"), row(2, 2, "base")]).unwrap();
    apply_wal(&root, "events").unwrap();
    let before = open_table(&root, "events").unwrap();
    let keep = crate::table::partition_dir(&before.meta, &before.txn.partitions[0]).unwrap();
    let replace = crate::table::partition_dir(&before.meta, &before.txn.partitions[1]).unwrap();
    append_wal_rows(&root, "events", &[row(3, 2, "new")]).unwrap();
    let pending = open_table(&root, "events").unwrap();
    apply_wal(&root, "events").unwrap();
    let after = open_table(&root, "events").unwrap();
    assert_eq!(after.columns, pending.columns);
    assert_eq!(after.txn.partitions[0], before.txn.partitions[0]);
    assert_ne!(
        after.txn.partitions[1].name_txn,
        before.txn.partitions[1].name_txn
    );
    assert!(dir.join(keep).exists());
    assert!(!dir.join(replace).exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn wal_partition_checkpoint_matches_full_replay_after_replacements() {
    let root = database(&[0, 1]);
    append_wal_rows(
        &root,
        "events",
        &[row(1, 0, "old"), row(2, 1, "old"), row(3, 5, "old")],
    )
    .unwrap();
    apply_wal(&root, "events").unwrap();
    append_wal_rows(&root, "events", &[row(4, 3, "discard")]).unwrap();
    replace(
        &root,
        "events",
        &[row(7, 2, "first"), row(8, 2, "second"), row(9, 4, "last")],
    )
    .unwrap();
    append_wal_rows(&root, "events", &[row(7, 2, "winner"), row(10, 6, "next")]).unwrap();
    let pending = open_table(&root, "events").unwrap();
    assert_eq!(apply_wal(&root, "events").unwrap(), 3);
    let persisted = open_table(&root, "events").unwrap();
    assert_eq!(persisted.columns, pending.columns);
    assert_eq!(persisted.txn, pending.txn);
    assert_eq!(
        persisted.columns[0],
        [
            Scalar::Int(7),
            Scalar::Int(8),
            Scalar::Int(9),
            Scalar::Int(10)
        ]
    );
    replace(&root, "events", &[]).unwrap();
    append_wal_rows(&root, "events", &[row(11, 0, "new")]).unwrap();
    let pending = open_table(&root, "events").unwrap();
    apply_wal(&root, "events").unwrap();
    let persisted = open_table(&root, "events").unwrap();
    assert_eq!(persisted.columns, pending.columns);
    assert_eq!(persisted.txn, pending.txn);
    replace(&root, "events", &[]).unwrap();
    apply_wal(&root, "events").unwrap();
    let empty = open_table(&root, "events").unwrap();
    assert_eq!(empty.row_count(), 0);
    assert!(empty.txn.partitions.is_empty());
    assert_eq!(empty.txn.min_timestamp, i64::MAX);
    assert_eq!(empty.txn.max_timestamp, i64::MIN);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn wal_sigkill_at_persistence_barriers() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use Stage::*;
    const ROOT: &str = "QDB_TEST_WAL_ROOT";
    const POINT: &str = "QDB_TEST_WAL_POINT";
    let rows = [row(2, 2, "dos"), row(3, 3, "é")];
    if let Some(root) = std::env::var_os(ROOT) {
        let point = std::env::var(POINT).unwrap();
        let mut stop = |stage: Stage, after: bool| {
            if format!("{stage:?}-{after}") == point {
                println!("\nREADY");
                std::io::stdout().flush().unwrap();
                std::thread::sleep(std::time::Duration::from_secs(10));
                panic!("parent did not kill writer");
            }
        };
        append(Path::new(&root), "events", &rows, false, &mut stop).unwrap();
        apply(Path::new(&root), "events", &mut stop).unwrap();
        panic!("missing WAL barrier {point}");
    }
    for stage in [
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
    ] {
        for after in [false, true] {
            let root = database(&[]);
            let dir = root.join("db/events");
            let mut base = row(1, 2, "base");
            base[1] = Scalar::Timestamp(2 * 86_400_000_000 + 1);
            append_wal_rows(&root, "events", &[base]).unwrap();
            apply_wal(&root, "events").unwrap();
            let old_txn = fs::read(dir.join("_txn")).unwrap();
            let old_head = fs::read(dir.join(DIR).join(HEAD)).unwrap();
            let point = format!("{stage:?}-{after}");
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "writer::wal::tests::wal_sigkill_at_persistence_barriers",
                    "--nocapture",
                ])
                .env(ROOT, &root)
                .env(POINT, &point)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let ready = BufReader::new(child.stdout.take().unwrap())
                .lines()
                .any(|line| line.unwrap() == "READY");
            if ready {
                child.kill().unwrap();
            }
            let status = child.wait().unwrap();
            assert!(ready && !status.success(), "{point}: {status}");
            // Simulate loss of a rename whose containing directory had not
            // reached stable storage yet, as well as a plain process kill.
            if !after && stage == CheckpointDir {
                write_synced(&dir.join("_txn"), &old_txn).unwrap();
            }
            if !after && stage == HeadDir {
                write_synced(&dir.join(DIR).join(HEAD), &old_head).unwrap();
            }
            let committed =
                !matches!(stage, Segment | SegmentDir | Head) && (stage != HeadDir || after);
            let expected = if committed {
                vec![Scalar::Int(2), Scalar::Int(1), Scalar::Int(3)]
            } else {
                vec![Scalar::Int(1)]
            };
            for _ in 0..2 {
                crate::recover_data_directory(&root).unwrap();
                assert_eq!(
                    open_table(&root, "events").unwrap().columns[0],
                    expected,
                    "{point}"
                );
                assert_eq!(fs::read_dir(dir.join(DIR)).unwrap().count(), 1);
                let pos = wal_position(&root, "events").unwrap();
                assert_eq!(pos.sequencer_txn, pos.writer_txn);
            }
            if !committed {
                append_wal_rows(&root, "events", &rows).unwrap();
                assert_eq!(apply_wal_database(&root).unwrap(), 1);
                assert_eq!(open_table(&root, "events").unwrap().row_count(), 3);
            }
            fs::remove_dir_all(root).unwrap();
        }
    }
}

#[test]
fn wal_rejects_gaps_corruption_and_wrong_table_before_applying() {
    let root = database(&[]);
    let other = database(&[]);
    for db in [&root, &other] {
        for n in 1..=2 {
            append_wal_rows(db, "events", &[row(n, 1, "uno")]).unwrap();
        }
    }
    let dir = root.join("db/events");
    let wal = dir.join(DIR);
    let first = wal.join("1.wal");
    let original = fs::read(&first).unwrap();
    let txn = fs::read(dir.join("_txn")).unwrap();
    fs::remove_file(&first).unwrap();
    assert!(apply_wal_database(&root).is_err());
    let mut damaged = original.clone();
    damaged[35] ^= 1;
    let mut oversized = codec::verified(&original).unwrap().to_vec();
    oversized[32..40].copy_from_slice(&i64::MAX.to_le_bytes());
    for bytes in [
        damaged,
        original[..20].to_vec(),
        fs::read(wal.join("2.wal")).unwrap(),
        fs::read(other.join("db/events").join(DIR).join("1.wal")).unwrap(),
        codec::seal(oversized),
    ] {
        fs::write(&first, bytes).unwrap();
        assert!(open_table(&root, "events").is_err());
        assert!(apply_wal_database(&root).is_err());
        assert_eq!(fs::read(dir.join("_txn")).unwrap(), txn);
        assert!(wal.join("2.wal").exists());
    }
    fs::write(&first, original).unwrap();
    for file in [wal.join(HEAD), dir.join("_meta"), dir.join("_txn")] {
        let bytes = fs::read(&file).unwrap();
        fs::write(&file, &bytes[..7]).unwrap();
        assert!(open_table(&root, "events").is_err());
        assert!(apply_wal_database(&root).is_err());
        fs::write(&file, bytes).unwrap();
    }
    assert_eq!(apply_wal_database(&root).unwrap(), 2);
    assert_eq!(open_table(&root, "events").unwrap().row_count(), 2);
    let mut meta = fs::read(dir.join("_meta")).unwrap();
    meta[64..88].fill(0);
    fs::write(dir.join("_meta"), meta).unwrap();
    assert!(open_table(&root, "events").is_err());
    assert!(append_fixed_row(&root, "events", &row(3, 1, "no")).is_err());
    for db in [root, other] {
        fs::remove_dir_all(db).unwrap();
    }
}

#[test]
fn wal_multiple_writers_and_checkpoint_worker_share_one_order() {
    let root = database(&[]);
    std::thread::scope(|scope| {
        for id in 0..4 {
            let root = &root;
            scope.spawn(move || {
                for i in 0..5 {
                    append_wal_rows(root, "events", &[row(id * 5 + i, 1, "v")]).unwrap();
                }
            });
        }
        scope.spawn(|| {
            for _ in 0..5 {
                apply_wal(&root, "events").unwrap();
                let table = open_table(&root, "events").unwrap();
                assert_eq!(table.row_count(), table.txn.txn as usize);
            }
        });
    });
    apply_wal_database(&root).unwrap();
    let pos = wal_position(&root, "events").unwrap();
    assert_eq!((pos.writer_txn, pos.sequencer_txn), (20, 20));
    let table = open_table(&root, "events").unwrap();
    assert_eq!(table.row_count(), 20);
    for id in 0..20 {
        assert!(table.columns[0].contains(&Scalar::Int(id)));
    }
    fs::remove_dir_all(root).unwrap();
}
