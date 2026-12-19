use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct RunningServer(Child);

impl RunningServer {
    fn start(data_dir: &std::path::Path, pg_address: &str) -> Self {
        let child = Command::new(env!("CARGO_BIN_EXE_qdb"))
            .arg("serve")
            .arg("--data-dir")
            .arg(data_dir)
            .arg("--http-bind")
            .arg("127.0.0.1:0")
            .arg("--pg-bind")
            .arg(pg_address)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self(child)
    }

    fn stop(mut self) {
        let _ = self.0.kill();
        self.0.wait().unwrap();
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn connect(address: &str, server: &mut RunningServer) -> TcpStream {
    let socket_address = address.to_socket_addrs().unwrap().next().unwrap();
    for _ in 0..100 {
        if let Some(status) = server.0.try_wait().unwrap() {
            panic!("qdb server exited before accepting PostgreSQL Wire: {status}");
        }
        if let Ok(mut stream) =
            TcpStream::connect_timeout(&socket_address, Duration::from_millis(100))
        {
            stream
                .set_read_timeout(Some(Duration::from_secs(15)))
                .unwrap();
            startup(&mut stream);
            return stream;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!("qdb server did not start PostgreSQL Wire at {address}");
}

fn startup(stream: &mut TcpStream) {
    let mut body = Vec::new();
    body.extend_from_slice(&196_608_i32.to_be_bytes());
    body.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
    let mut packet = Vec::new();
    packet.extend_from_slice(&((body.len() + 4) as i32).to_be_bytes());
    packet.extend_from_slice(&body);
    stream.write_all(&packet).unwrap();
    loop {
        let (kind, body) = read_message(stream);
        assert_ne!(
            kind,
            b'E',
            "startup error: {}",
            String::from_utf8_lossy(&body)
        );
        if kind == b'Z' {
            return;
        }
    }
}

fn read_message(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut kind = [0];
    stream.read_exact(&mut kind).unwrap();
    let mut length = [0; 4];
    stream.read_exact(&mut length).unwrap();
    let length = i32::from_be_bytes(length);
    assert!(length >= 4);
    let mut body = vec![0; length as usize - 4];
    stream.read_exact(&mut body).unwrap();
    (kind[0], body)
}

fn query(stream: &mut TcpStream, sql: &str) -> Vec<(u8, Vec<u8>)> {
    let mut body = sql.as_bytes().to_vec();
    body.push(0);
    stream.write_all(b"Q").unwrap();
    stream
        .write_all(&((body.len() + 4) as i32).to_be_bytes())
        .unwrap();
    stream.write_all(&body).unwrap();
    let mut messages = Vec::new();
    loop {
        let message = read_message(stream);
        let ready = message.0 == b'Z';
        messages.push(message);
        if ready {
            return messages;
        }
    }
}

fn selected_ids(messages: &[(u8, Vec<u8>)]) -> Vec<Vec<u8>> {
    messages
        .iter()
        .filter(|(kind, _)| *kind == b'D')
        .map(|(_, body)| {
            assert_eq!(i16::from_be_bytes(body[..2].try_into().unwrap()), 1);
            let length = i32::from_be_bytes(body[2..6].try_into().unwrap());
            assert!(length >= 0);
            body[6..6 + length as usize].to_vec()
        })
        .collect()
}

#[test]
fn correlated_in_with_reused_alias_over_postgres_wire() {
    let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("qdb-correlated-in-{}", std::process::id()));
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = probe.local_addr().unwrap().to_string();
    drop(probe);
    let mut server = RunningServer::start(&data_dir, &address);
    let mut connection = connect(&address, &mut server);

    for sql in [
        "CREATE TABLE v_articles (id int, user_id int)",
        "CREATE TABLE v_users (id int, active boolean)",
        "INSERT INTO v_articles VALUES (1, 10), (2, 20), (3, 10)",
        "INSERT INTO v_users VALUES (10, true)",
    ] {
        let messages = query(&mut connection, sql);
        assert!(
            messages.iter().all(|(kind, _)| *kind != b'E'),
            "{sql}: {messages:?}"
        );
    }

    for (sql, expected) in [
        (
            "SELECT t.id FROM v_articles t WHERE t.user_id IN (SELECT t.id FROM v_users t WHERE t.id = v_articles.user_id) ORDER BY t.id",
            vec![b"1".to_vec(), b"3".to_vec()],
        ),
        (
            "SELECT t.id FROM v_articles t WHERE t.user_id NOT IN (SELECT t.id FROM v_users AS t WHERE t.id = v_articles.user_id) ORDER BY t.id",
            vec![b"2".to_vec()],
        ),
        (
            "SELECT t.id FROM v_articles t WHERE EXISTS (SELECT 1 FROM v_users t WHERE t.id = v_articles.user_id AND t.active = true) ORDER BY t.id",
            vec![b"1".to_vec(), b"3".to_vec()],
        ),
    ] {
        let messages = query(&mut connection, sql);
        assert!(messages.iter().all(|(kind, _)| *kind != b'E'), "{sql}: {messages:?}");
        assert_eq!(selected_ids(&messages), expected, "{sql}");
    }
    server.stop();
    std::fs::remove_dir_all(data_dir).unwrap();
}

#[test]
fn startup_recovers_before_listening_and_parse_errors_abort_pending_writes() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("qdb-recovery-restart-{}", std::process::id()));
    qdb_storage::create_table_with_rows(
        &root,
        "events",
        &[qdb_storage::ColumnDefinition {
            name: "id".into(),
            type_tag: qdb_types::TAG_INT,
        }],
        -1,
        qdb_types::PARTITION_BY_NONE,
        &[vec![qdb_types::Scalar::Int(1)]],
    )
    .unwrap();
    let table = root.join("db/events");
    let intent = table.join(".qdb-rust-append.intent");
    let version = qdb_storage::open_table(&root, "events").unwrap().txn.txn;
    std::fs::write(
        &intent,
        [version.to_le_bytes().as_slice(), b"QDBS"].concat(),
    )
    .unwrap();
    std::fs::write(table.join(".qdb-rust-txn.tmp"), b"incomplete").unwrap();
    std::fs::rename(root.join("db"), root.join(".qdb-rust-db-old")).unwrap();
    std::fs::create_dir(root.join(".qdb-rust-db-new")).unwrap();
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = probe.local_addr().unwrap().to_string();
    drop(probe);
    let mut server = RunningServer::start(&root, &address);
    let mut connection = connect(&address, &mut server);
    assert!(table.is_dir());
    assert!(!intent.exists());
    assert!(!table.join(".qdb-rust-txn.tmp").exists());
    assert!(!root.join(".qdb-rust-db-new").exists());

    for (sql, status, error) in [
        ("BEGIN", b'T', false),
        ("INSERT INTO events VALUES (2)", b'T', false),
        ("SELECT 'unterminated", b'E', true),
        ("SELECT id FROM events", b'E', true),
        ("COMMIT", b'I', false),
        ("BEGIN", b'T', false),
        ("INSERT INTO events VALUES (3)", b'T', false),
        ("SAVEPOINT safe", b'T', false),
        ("INSERT INTO events VALUES (4)", b'T', false),
        ("INSERT INTO events VALUES (", b'E', true),
        ("ROLLBACK TO safe", b'T', false),
        ("COMMIT", b'I', false),
    ] {
        let messages = query(&mut connection, sql);
        assert_eq!(messages.last().unwrap().1, [status], "{sql}: {messages:?}");
        assert_eq!(
            messages.iter().any(|(kind, _)| *kind == b'E'),
            error,
            "{sql}: {messages:?}"
        );
    }
    server.stop();
    let mut server = RunningServer::start(&root, &address);
    let mut connection = connect(&address, &mut server);
    assert_eq!(
        selected_ids(&query(&mut connection, "SELECT id FROM events ORDER BY id")),
        [b"1".to_vec(), b"3".to_vec()]
    );
    server.stop();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn create_table_as_select_survives_restart_only_after_commit() {
    let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("qdb-ctas-restart-{}", std::process::id()));
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = probe.local_addr().unwrap().to_string();
    drop(probe);
    let mut server = RunningServer::start(&data_dir, &address);
    let mut connection = connect(&address, &mut server);

    for sql in [
        "CREATE TABLE ctas_source (id int)",
        "INSERT INTO ctas_source VALUES (1), (2)",
        "BEGIN",
        "SAVEPOINT before_ctas",
        "CREATE TABLE ctas_rolled_back AS (SELECT id FROM ctas_source)",
        "ROLLBACK TO SAVEPOINT before_ctas",
        "INSERT INTO ctas_source VALUES (3)",
        "CREATE TABLE ctas_committed AS (SELECT id AS copied_id FROM ctas_source)",
    ] {
        let messages = query(&mut connection, sql);
        assert!(
            messages.iter().all(|(kind, _)| *kind != b'E'),
            "{sql}: {messages:?}"
        );
    }
    let mut observer = connect(&address, &mut server);
    assert!(query(&mut observer, "SELECT * FROM ctas_committed")
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    for sql in [
        "COMMIT",
        "BEGIN",
        "CREATE TABLE ctas_uncommitted AS (SELECT id FROM ctas_source)",
    ] {
        let messages = query(&mut connection, sql);
        assert!(
            messages.iter().all(|(kind, _)| *kind != b'E'),
            "{sql}: {messages:?}"
        );
    }
    server.stop();

    let mut server = RunningServer::start(&data_dir, &address);
    let mut connection = connect(&address, &mut server);
    let committed = query(
        &mut connection,
        "SELECT copied_id FROM ctas_committed ORDER BY copied_id",
    );
    assert_eq!(
        selected_ids(&committed),
        [b"1".to_vec(), b"2".to_vec(), b"3".to_vec()]
    );
    for table in ["ctas_rolled_back", "ctas_uncommitted"] {
        let messages = query(&mut connection, &format!("SELECT * FROM {table}"));
        assert!(
            messages.iter().any(|(kind, _)| *kind == b'E'),
            "{table}: {messages:?}"
        );
    }
    server.stop();
    std::fs::remove_dir_all(data_dir).unwrap();
}

#[test]
fn committed_primary_key_survives_server_restart() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!(
            "qdb-server-restart-{}-{unique}",
            std::process::id()
        ));
    std::fs::create_dir_all(&data_dir).unwrap();

    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = probe.local_addr().unwrap().to_string();
    drop(probe);

    let mut first_server = RunningServer::start(&data_dir, &address);
    let mut first_connection = connect(&address, &mut first_server);
    for sql in [
        "CREATE TABLE restart_rows (id bigint PRIMARY KEY, value bigint)",
        "CREATE TABLE restart_drop_target (id bigint PRIMARY KEY)",
        "INSERT INTO restart_drop_target VALUES (90)",
        "CREATE TABLE restart_alter_target (id bigint PRIMARY KEY, removable bigint)",
        "INSERT INTO restart_alter_target VALUES (91, 910)",
        "CREATE TABLE restart_drop_column_commit (id bigint PRIMARY KEY, removable bigint, retained text)",
        "INSERT INTO restart_drop_column_commit VALUES (1, 10, 'first')",
        "INSERT INTO restart_drop_column_commit VALUES (2, 20, 'second')",
        "ALTER TABLE restart_drop_column_commit ADD CONSTRAINT restart_drop_column_retained_unique UNIQUE (retained)",
        "INSERT INTO restart_rows (id) VALUES (2)",
        "INSERT INTO restart_rows (id) VALUES (31)",
        "INSERT INTO restart_rows (id) VALUES (60)",
        "INSERT INTO restart_rows (id) VALUES (61)",
        "CREATE TABLE restart_delete_parent (id bigint PRIMARY KEY)",
        "CREATE TABLE restart_delete_child (id bigint PRIMARY KEY, parent_id bigint NOT NULL, removable bigint, CONSTRAINT restart_delete_fk FOREIGN KEY (parent_id) REFERENCES restart_delete_parent(id) ON DELETE RESTRICT)",
        "CREATE TABLE restart_failed_ddl (id bigint PRIMARY KEY, parent_id bigint NOT NULL, removable bigint, CONSTRAINT restart_failed_ddl_fk FOREIGN KEY (parent_id) REFERENCES restart_delete_parent(id))",
        "CREATE TABLE restart_failed_add (id bigint PRIMARY KEY, parent_id bigint NOT NULL, value bigint, CONSTRAINT restart_failed_add_fk FOREIGN KEY (parent_id) REFERENCES restart_delete_parent(id))",
        "INSERT INTO restart_delete_parent VALUES (50)",
        "INSERT INTO restart_delete_parent VALUES (51)",
        "INSERT INTO restart_delete_child VALUES (1, 51, 777)",
        "INSERT INTO restart_failed_ddl VALUES (1, 51, 888)",
        "INSERT INTO restart_failed_add VALUES (1, 51, 999)",
    ] {
        let messages = query(&mut first_connection, sql);
        assert!(!messages.iter().any(|(kind, _)| *kind == b'E'), "{sql}");
        assert_eq!(messages.last().unwrap().0, b'Z');
        assert_eq!(messages.last().unwrap().1, [b'I']);
    }
    assert_eq!(
        query(&mut first_connection, "BEGIN").last().unwrap().1,
        [b'T']
    );
    let dml_before_foreign_key_drop = query(
        &mut first_connection,
        "INSERT INTO restart_delete_child VALUES (2, 51, 778)",
    );
    assert!(
        !dml_before_foreign_key_drop
            .iter()
            .any(|(kind, _)| *kind == b'E'),
        "DML before DROP COLUMN failed: {dml_before_foreign_key_drop:?}"
    );
    assert_eq!(dml_before_foreign_key_drop.last().unwrap().1, [b'T']);
    let rolled_back_foreign_key_drop = query(
        &mut first_connection,
        "ALTER TABLE restart_delete_child DROP COLUMN removable",
    );
    assert!(
        !rolled_back_foreign_key_drop
            .iter()
            .any(|(kind, _)| *kind == b'E'),
        "unexpected FK table DROP COLUMN response: {rolled_back_foreign_key_drop:?}"
    );
    assert_eq!(rolled_back_foreign_key_drop.last().unwrap().1, [b'T']);
    let dml_after_foreign_key_drop = query(
        &mut first_connection,
        "INSERT INTO restart_delete_child VALUES (3, 50)",
    );
    assert!(
        !dml_after_foreign_key_drop
            .iter()
            .any(|(kind, _)| *kind == b'E'),
        "DML after DROP COLUMN failed: {dml_after_foreign_key_drop:?}"
    );
    assert_eq!(dml_after_foreign_key_drop.last().unwrap().1, [b'T']);
    assert_eq!(
        query(&mut first_connection, "ROLLBACK").last().unwrap().1,
        [b'I']
    );
    let restored_fk_table_column = query(
        &mut first_connection,
        "SELECT removable FROM restart_delete_child WHERE id = 1",
    );
    assert!(
        !restored_fk_table_column
            .iter()
            .any(|(kind, _)| *kind == b'E'),
        "column was not restored by rollback: {restored_fk_table_column:?}"
    );
    assert_eq!(selected_ids(&restored_fk_table_column), [b"777".to_vec()]);
    let rolled_back_fk_table_rows = query(
        &mut first_connection,
        "SELECT id FROM restart_delete_child WHERE id IN (2, 3) ORDER BY id",
    );
    assert!(!rolled_back_fk_table_rows
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert!(selected_ids(&rolled_back_fk_table_rows).is_empty());
    assert_eq!(
        query(&mut first_connection, "BEGIN").last().unwrap().1,
        [b'T']
    );
    let dml_before_failed_post_ddl = query(
        &mut first_connection,
        "UPDATE restart_delete_child SET parent_id = 50 WHERE id = 1",
    );
    assert!(!dml_before_failed_post_ddl
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(dml_before_failed_post_ddl.last().unwrap().1, [b'T']);
    let drop_before_failed_post_ddl = query(
        &mut first_connection,
        "ALTER TABLE restart_delete_child DROP COLUMN removable",
    );
    assert!(!drop_before_failed_post_ddl
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(drop_before_failed_post_ddl.last().unwrap().1, [b'T']);
    let failed_dml_after_ddl = query(
        &mut first_connection,
        "INSERT INTO restart_delete_child VALUES (4, 404)",
    );
    assert!(failed_dml_after_ddl
        .iter()
        .any(|(kind, body)| *kind == b'E' && body.windows(5).any(|field| field == b"23503")));
    assert_eq!(failed_dml_after_ddl.last().unwrap().1, [b'E']);
    assert_eq!(
        query(&mut first_connection, "ROLLBACK").last().unwrap().1,
        [b'I']
    );
    let restored_parent_reference = query(
        &mut first_connection,
        "SELECT parent_id FROM restart_delete_child WHERE id = 1",
    );
    assert!(!restored_parent_reference
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(selected_ids(&restored_parent_reference), [b"51".to_vec()]);
    let restored_column_after_failed_dml = query(
        &mut first_connection,
        "SELECT removable FROM restart_delete_child WHERE id = 1",
    );
    assert!(!restored_column_after_failed_dml
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(
        selected_ids(&restored_column_after_failed_dml),
        [b"777".to_vec()]
    );
    let failed_dml_row = query(
        &mut first_connection,
        "SELECT id FROM restart_delete_child WHERE id = 4",
    );
    assert!(!failed_dml_row.iter().any(|(kind, _)| *kind == b'E'));
    assert!(selected_ids(&failed_dml_row).is_empty());
    let rejected_orphan_after_rollback = query(
        &mut first_connection,
        "INSERT INTO restart_delete_child VALUES (2, 404, NULL)",
    );
    assert!(rejected_orphan_after_rollback
        .iter()
        .any(|(kind, body)| *kind == b'E' && body.windows(5).any(|field| field == b"23503")));
    assert_eq!(rejected_orphan_after_rollback.last().unwrap().1, [b'I']);
    let valid_child_after_rollback = query(
        &mut first_connection,
        "INSERT INTO restart_delete_child VALUES (2, 50, NULL)",
    );
    assert!(
        !valid_child_after_rollback
            .iter()
            .any(|(kind, _)| *kind == b'E'),
        "valid write after rollback failed: {valid_child_after_rollback:?}"
    );
    assert_eq!(valid_child_after_rollback.last().unwrap().1, [b'I']);
    let remove_valid_child = query(
        &mut first_connection,
        "DELETE FROM restart_delete_child WHERE id = 2",
    );
    assert!(!remove_valid_child.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(remove_valid_child.last().unwrap().1, [b'I']);
    assert_eq!(
        query(&mut first_connection, "BEGIN").last().unwrap().1,
        [b'T']
    );
    let update_before_failed_ddl = query(
        &mut first_connection,
        "UPDATE restart_failed_ddl SET parent_id = 50 WHERE id = 1",
    );
    assert!(!update_before_failed_ddl
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    let drop_before_failed_ddl = query(
        &mut first_connection,
        "ALTER TABLE restart_failed_ddl DROP COLUMN removable",
    );
    assert!(!drop_before_failed_ddl.iter().any(|(kind, _)| *kind == b'E'));
    let failed_dml_after_drop = query(
        &mut first_connection,
        "INSERT INTO restart_failed_ddl VALUES (2, 404)",
    );
    assert!(failed_dml_after_drop
        .iter()
        .any(|(kind, body)| *kind == b'E' && body.windows(5).any(|field| field == b"23503")));
    assert_eq!(failed_dml_after_drop.last().unwrap().1, [b'E']);
    assert_eq!(
        query(&mut first_connection, "ROLLBACK").last().unwrap().1,
        [b'I']
    );
    assert_eq!(
        query(&mut first_connection, "BEGIN").last().unwrap().1,
        [b'T']
    );
    let update_before_failed_add = query(
        &mut first_connection,
        "UPDATE restart_failed_add SET parent_id = 50 WHERE id = 1",
    );
    assert!(!update_before_failed_add
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    let add_before_failed_dml = query(
        &mut first_connection,
        "ALTER TABLE restart_failed_add ADD COLUMN extra bigint",
    );
    assert!(!add_before_failed_dml.iter().any(|(kind, _)| *kind == b'E'));
    let failed_dml_after_add = query(
        &mut first_connection,
        "INSERT INTO restart_failed_add (id, parent_id, value, extra) VALUES (2, 404, 1000, 7)",
    );
    assert!(failed_dml_after_add
        .iter()
        .any(|(kind, body)| *kind == b'E' && body.windows(5).any(|field| field == b"23503")));
    assert_eq!(failed_dml_after_add.last().unwrap().1, [b'E']);
    assert_eq!(
        query(&mut first_connection, "ROLLBACK").last().unwrap().1,
        [b'I']
    );
    assert_eq!(
        query(&mut first_connection, "BEGIN").last().unwrap().1,
        [b'T']
    );
    let committed_foreign_key_drop = query(
        &mut first_connection,
        "ALTER TABLE restart_delete_child DROP COLUMN removable",
    );
    assert!(
        !committed_foreign_key_drop
            .iter()
            .any(|(kind, _)| *kind == b'E'),
        "unexpected FK table DROP COLUMN response: {committed_foreign_key_drop:?}"
    );
    assert_eq!(committed_foreign_key_drop.last().unwrap().1, [b'T']);
    let committed_foreign_key_drop = query(&mut first_connection, "COMMIT");
    assert_eq!(
        committed_foreign_key_drop.last().unwrap().1,
        [b'I'],
        "FK table DROP COLUMN COMMIT failed: {committed_foreign_key_drop:?}"
    );
    assert_eq!(
        query(&mut first_connection, "BEGIN").last().unwrap().1,
        [b'T']
    );
    let update = query(
        &mut first_connection,
        "UPDATE restart_rows SET id = 20 WHERE id = 2",
    );
    assert!(!update.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(update.last().unwrap().1, [b'T']);
    assert!(update
        .iter()
        .any(|(kind, body)| *kind == b'C' && body.starts_with(b"UPDATE 1\0")));
    let committed_insert = query(
        &mut first_connection,
        "INSERT INTO restart_rows (id) VALUES (21)",
    );
    assert!(!committed_insert.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(committed_insert.last().unwrap().1, [b'T']);
    assert!(committed_insert
        .iter()
        .any(|(kind, body)| *kind == b'C' && body.starts_with(b"INSERT 0 1\0")));
    let committed_multirow_update = query(
        &mut first_connection,
        "UPDATE restart_rows SET value = 7 WHERE id IN (20, 31)",
    );
    assert!(!committed_multirow_update
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(committed_multirow_update.last().unwrap().1, [b'T']);
    assert!(committed_multirow_update
        .iter()
        .any(|(kind, body)| *kind == b'C' && body.starts_with(b"UPDATE 2\0")));
    let committed_multirow_delete = query(
        &mut first_connection,
        "DELETE FROM restart_rows WHERE id IN (60, 61)",
    );
    assert!(!committed_multirow_delete
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(committed_multirow_delete.last().unwrap().1, [b'T']);
    assert!(committed_multirow_delete
        .iter()
        .any(|(kind, body)| *kind == b'C' && body.starts_with(b"DELETE 2\0")));
    let drop_column_commit = query(&mut first_connection, "COMMIT");
    assert_eq!(
        drop_column_commit.last().unwrap().1,
        [b'I'],
        "DROP COLUMN COMMIT failed: {drop_column_commit:?}"
    );
    assert_eq!(
        query(&mut first_connection, "BEGIN").last().unwrap().1,
        [b'T']
    );
    let dml_before_committed_drop_column = query(
        &mut first_connection,
        "UPDATE restart_drop_column_commit SET retained = 'second-updated' WHERE id = 2",
    );
    assert!(
        !dml_before_committed_drop_column
            .iter()
            .any(|(kind, _)| *kind == b'E'),
        "DML before committed DROP COLUMN failed: {dml_before_committed_drop_column:?}"
    );
    assert_eq!(dml_before_committed_drop_column.last().unwrap().1, [b'T']);
    let committed_drop_column = query(
        &mut first_connection,
        "ALTER TABLE restart_drop_column_commit DROP COLUMN removable",
    );
    assert!(
        !committed_drop_column.iter().any(|(kind, _)| *kind == b'E'),
        "unexpected DROP COLUMN response: {committed_drop_column:?}"
    );
    assert_eq!(
        committed_drop_column.last().unwrap().1,
        [b'T'],
        "DROP COLUMN statement failed: {committed_drop_column:?}"
    );
    let dml_after_committed_drop_column = query(
        &mut first_connection,
        "INSERT INTO restart_drop_column_commit (id, retained) VALUES (3, 'third')",
    );
    assert!(
        !dml_after_committed_drop_column
            .iter()
            .any(|(kind, _)| *kind == b'E'),
        "DML after committed DROP COLUMN failed: {dml_after_committed_drop_column:?}"
    );
    assert_eq!(dml_after_committed_drop_column.last().unwrap().1, [b'T']);
    let committed_drop_result = query(&mut first_connection, "COMMIT");
    assert_eq!(
        committed_drop_result.last().unwrap().1,
        [b'I'],
        "DROP COLUMN COMMIT failed: {committed_drop_result:?}"
    );
    assert_eq!(
        query(&mut first_connection, "BEGIN").last().unwrap().1,
        [b'T']
    );
    let rolled_back_insert = query(
        &mut first_connection,
        "INSERT INTO restart_rows (id) VALUES (30)",
    );
    assert!(!rolled_back_insert.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(rolled_back_insert.last().unwrap().1, [b'T']);
    assert!(rolled_back_insert
        .iter()
        .any(|(kind, body)| *kind == b'C' && body.starts_with(b"INSERT 0 1\0")));
    assert_eq!(
        query(&mut first_connection, "ROLLBACK").last().unwrap().1,
        [b'I']
    );
    assert_eq!(
        query(&mut first_connection, "BEGIN").last().unwrap().1,
        [b'T']
    );
    let conflicting_multirow_update = query(
        &mut first_connection,
        "UPDATE restart_rows SET id = 31 WHERE id > 19 AND id < 22",
    );
    assert!(conflicting_multirow_update
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert!(conflicting_multirow_update
        .iter()
        .any(|(kind, body)| { *kind == b'E' && body.windows(5).any(|field| field == b"23505") }));
    assert_eq!(conflicting_multirow_update.last().unwrap().1, [b'E']);
    assert_eq!(
        query(&mut first_connection, "ROLLBACK").last().unwrap().1,
        [b'I']
    );
    assert_eq!(
        query(&mut first_connection, "BEGIN").last().unwrap().1,
        [b'T']
    );
    let first_batch_insert = query(
        &mut first_connection,
        "INSERT INTO restart_rows (id) VALUES (40)",
    );
    assert!(!first_batch_insert.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(first_batch_insert.last().unwrap().1, [b'T']);
    let duplicate_batch_insert = query(
        &mut first_connection,
        "INSERT INTO restart_rows (id) VALUES (40)",
    );
    assert!(duplicate_batch_insert.iter().any(|(kind, _)| *kind == b'E'));
    assert!(duplicate_batch_insert
        .iter()
        .any(|(kind, body)| { *kind == b'E' && body.windows(5).any(|field| field == b"23505") }));
    assert_eq!(duplicate_batch_insert.last().unwrap().1, [b'E']);
    assert_eq!(
        query(&mut first_connection, "ROLLBACK").last().unwrap().1,
        [b'I']
    );
    assert_eq!(
        query(&mut first_connection, "BEGIN").last().unwrap().1,
        [b'T']
    );
    let conflicting_update = query(
        &mut first_connection,
        "UPDATE restart_rows SET id = 21 WHERE id = 20",
    );
    assert!(conflicting_update.iter().any(|(kind, _)| *kind == b'E'));
    assert!(conflicting_update
        .iter()
        .any(|(kind, body)| { *kind == b'E' && body.windows(5).any(|field| field == b"23505") }));
    assert_eq!(conflicting_update.last().unwrap().1, [b'E']);
    assert_eq!(
        query(&mut first_connection, "ROLLBACK").last().unwrap().1,
        [b'I']
    );
    assert_eq!(
        query(&mut first_connection, "BEGIN").last().unwrap().1,
        [b'T']
    );
    let write_before_failed_delete = query(
        &mut first_connection,
        "UPDATE restart_rows SET value = 9 WHERE id = 20",
    );
    assert!(!write_before_failed_delete
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(write_before_failed_delete.last().unwrap().1, [b'T']);
    assert!(write_before_failed_delete
        .iter()
        .any(|(kind, body)| *kind == b'C' && body.starts_with(b"UPDATE 1\0")));
    let conflicting_multirow_delete = query(
        &mut first_connection,
        "DELETE FROM restart_delete_parent WHERE id IN (50, 51)",
    );
    assert!(conflicting_multirow_delete
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert!(conflicting_multirow_delete.iter().any(|(kind, body)| {
        *kind == b'E'
            && body
                .windows(b"referenced by".len())
                .any(|field| field == b"referenced by")
    }));
    assert_eq!(conflicting_multirow_delete.last().unwrap().1, [b'E']);
    let mut unfailed_connection = connect(&address, &mut first_server);
    assert_eq!(
        query(&mut unfailed_connection, "BEGIN").last().unwrap().1,
        [b'T']
    );
    let uncommitted_table_create = query(
        &mut unfailed_connection,
        "CREATE TABLE restart_uncommitted (id bigint PRIMARY KEY)",
    );
    assert!(!uncommitted_table_create
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(uncommitted_table_create.last().unwrap().1, [b'T']);
    let uncommitted_table_insert = query(
        &mut unfailed_connection,
        "INSERT INTO restart_uncommitted VALUES (1)",
    );
    assert!(!uncommitted_table_insert
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(uncommitted_table_insert.last().unwrap().1, [b'T']);
    assert!(uncommitted_table_insert
        .iter()
        .any(|(kind, body)| *kind == b'C' && body.starts_with(b"INSERT 0 1\0")));
    let uncommitted_drop = query(&mut unfailed_connection, "DROP TABLE restart_drop_target");
    assert!(!uncommitted_drop.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(uncommitted_drop.last().unwrap().1, [b'T']);
    let uncommitted_alter = query(
        &mut unfailed_connection,
        "ALTER TABLE restart_alter_target ADD COLUMN extra bigint",
    );
    assert!(!uncommitted_alter.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(uncommitted_alter.last().unwrap().1, [b'T']);
    let uncommitted_drop_column = query(
        &mut unfailed_connection,
        "ALTER TABLE restart_alter_target DROP COLUMN removable",
    );
    assert!(
        !uncommitted_drop_column
            .iter()
            .any(|(kind, _)| *kind == b'E'),
        "unexpected DROP COLUMN response: {uncommitted_drop_column:?}"
    );
    assert_eq!(uncommitted_drop_column.last().unwrap().1, [b'T']);
    let uncommitted_update = query(
        &mut unfailed_connection,
        "UPDATE restart_rows SET value = 8 WHERE id = 31",
    );
    assert!(!uncommitted_update.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(uncommitted_update.last().unwrap().1, [b'T']);
    assert!(uncommitted_update
        .iter()
        .any(|(kind, body)| *kind == b'C' && body.starts_with(b"UPDATE 1\0")));
    let uncommitted_insert = query(
        &mut unfailed_connection,
        "INSERT INTO restart_rows (id) VALUES (80)",
    );
    assert!(!uncommitted_insert.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(uncommitted_insert.last().unwrap().1, [b'T']);
    assert!(uncommitted_insert
        .iter()
        .any(|(kind, body)| *kind == b'C' && body.starts_with(b"INSERT 0 1\0")));
    let uncommitted_delete = query(
        &mut unfailed_connection,
        "DELETE FROM restart_rows WHERE id = 21",
    );
    assert!(!uncommitted_delete.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(uncommitted_delete.last().unwrap().1, [b'T']);
    assert!(uncommitted_delete
        .iter()
        .any(|(kind, body)| *kind == b'C' && body.starts_with(b"DELETE 1\0")));
    // Stop the process with both transactions open; do not send COMMIT or ROLLBACK.
    first_server.stop();
    drop(first_connection);
    drop(unfailed_connection);

    let mut restarted_server = RunningServer::start(&data_dir, &address);
    let mut restarted_connection = connect(&address, &mut restarted_server);
    let dropped_fk_table_column = query(
        &mut restarted_connection,
        "SELECT removable FROM restart_delete_child",
    );
    assert!(dropped_fk_table_column
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    let surviving_foreign_key = query(
        &mut restarted_connection,
        "INSERT INTO restart_delete_child VALUES (2, 404)",
    );
    assert!(surviving_foreign_key
        .iter()
        .any(|(kind, body)| *kind == b'E' && body.windows(5).any(|field| field == b"23503")));
    assert_eq!(surviving_foreign_key.last().unwrap().1, [b'I']);
    let restored_parent_reference_after_restart = query(
        &mut restarted_connection,
        "SELECT parent_id FROM restart_delete_child WHERE id = 1",
    );
    assert!(!restored_parent_reference_after_restart
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(
        selected_ids(&restored_parent_reference_after_restart),
        [b"51".to_vec()]
    );
    let rolled_back_fk_dml_after_restart = query(
        &mut restarted_connection,
        "SELECT id FROM restart_delete_child WHERE id IN (2, 3, 4) ORDER BY id",
    );
    assert!(!rolled_back_fk_dml_after_restart
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert!(selected_ids(&rolled_back_fk_dml_after_restart).is_empty());
    let failed_ddl_schema_after_restart = query(
        &mut restarted_connection,
        "SELECT removable FROM restart_failed_ddl WHERE id = 1",
    );
    assert!(!failed_ddl_schema_after_restart
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(
        selected_ids(&failed_ddl_schema_after_restart),
        [b"888".to_vec()]
    );
    let failed_ddl_prior_update_after_restart = query(
        &mut restarted_connection,
        "SELECT parent_id FROM restart_failed_ddl WHERE id = 1",
    );
    assert_eq!(
        selected_ids(&failed_ddl_prior_update_after_restart),
        [b"51".to_vec()]
    );
    let failed_ddl_insert_after_restart = query(
        &mut restarted_connection,
        "SELECT id FROM restart_failed_ddl WHERE id = 2",
    );
    assert!(selected_ids(&failed_ddl_insert_after_restart).is_empty());
    let failed_add_schema_after_restart = query(
        &mut restarted_connection,
        "SELECT extra FROM restart_failed_add",
    );
    assert!(failed_add_schema_after_restart
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    let failed_add_prior_update_after_restart = query(
        &mut restarted_connection,
        "SELECT parent_id FROM restart_failed_add WHERE id = 1",
    );
    assert!(!failed_add_prior_update_after_restart
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(
        selected_ids(&failed_add_prior_update_after_restart),
        [b"51".to_vec()]
    );
    let failed_add_insert_after_restart = query(
        &mut restarted_connection,
        "SELECT id FROM restart_failed_add WHERE id = 2",
    );
    assert!(selected_ids(&failed_add_insert_after_restart).is_empty());
    let dropped_column_schema = query(
        &mut restarted_connection,
        "SELECT removable FROM restart_drop_column_commit",
    );
    assert!(dropped_column_schema.iter().any(|(kind, _)| *kind == b'E'));
    let remaining_primary_key_rows = query(
        &mut restarted_connection,
        "SELECT id FROM restart_drop_column_commit ORDER BY id",
    );
    assert!(
        !remaining_primary_key_rows
            .iter()
            .any(|(kind, _)| *kind == b'E'),
        "remaining primary key column missing after restart: {remaining_primary_key_rows:?}"
    );
    assert_eq!(
        selected_ids(&remaining_primary_key_rows),
        [b"1".to_vec(), b"2".to_vec(), b"3".to_vec()]
    );
    let committed_pre_ddl_update = query(
        &mut restarted_connection,
        "SELECT id FROM restart_drop_column_commit WHERE retained = 'second-updated'",
    );
    assert!(!committed_pre_ddl_update
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(selected_ids(&committed_pre_ddl_update), [b"2".to_vec()]);
    let committed_post_ddl_insert = query(
        &mut restarted_connection,
        "SELECT id FROM restart_drop_column_commit WHERE retained = 'third'",
    );
    assert!(!committed_post_ddl_insert
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(selected_ids(&committed_post_ddl_insert), [b"3".to_vec()]);
    let retained_primary_key_constraint = query(
        &mut restarted_connection,
        "INSERT INTO restart_drop_column_commit (id) VALUES (1)",
    );
    assert!(retained_primary_key_constraint
        .iter()
        .any(|(kind, body)| *kind == b'E' && body.windows(5).any(|field| field == b"23505")));
    assert_eq!(retained_primary_key_constraint.last().unwrap().1, [b'I']);
    let retained_unique_constraint = query(
        &mut restarted_connection,
        "INSERT INTO restart_drop_column_commit (id, retained) VALUES (3, 'first')",
    );
    assert!(retained_unique_constraint
        .iter()
        .any(|(kind, body)| *kind == b'E' && body.windows(5).any(|field| field == b"23505")));
    assert_eq!(retained_unique_constraint.last().unwrap().1, [b'I']);
    let new_key = query(
        &mut restarted_connection,
        "SELECT id FROM restart_rows WHERE id = 20",
    );
    assert!(!new_key.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(selected_ids(&new_key), [b"20".to_vec()]);
    let second_committed_key = query(
        &mut restarted_connection,
        "SELECT id FROM restart_rows WHERE id = 21",
    );
    assert!(!second_committed_key.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(selected_ids(&second_committed_key), [b"21".to_vec()]);
    let updated_multirow_keys = query(
        &mut restarted_connection,
        "SELECT id FROM restart_rows WHERE value = 7 ORDER BY id",
    );
    assert!(!updated_multirow_keys.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(
        selected_ids(&updated_multirow_keys),
        [b"20".to_vec(), b"31".to_vec()]
    );
    let rolled_back_pre_delete_write = query(
        &mut restarted_connection,
        "SELECT id FROM restart_rows WHERE value = 9",
    );
    assert!(!rolled_back_pre_delete_write
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert!(selected_ids(&rolled_back_pre_delete_write).is_empty());
    let uncommitted_write = query(
        &mut restarted_connection,
        "SELECT id FROM restart_rows WHERE value = 8",
    );
    assert!(!uncommitted_write.iter().any(|(kind, _)| *kind == b'E'));
    assert!(selected_ids(&uncommitted_write).is_empty());
    let uncommitted_insert_key = query(
        &mut restarted_connection,
        "SELECT id FROM restart_rows WHERE id = 80",
    );
    assert!(!uncommitted_insert_key.iter().any(|(kind, _)| *kind == b'E'));
    assert!(selected_ids(&uncommitted_insert_key).is_empty());
    let uncommitted_table_read = query(
        &mut restarted_connection,
        "SELECT id FROM restart_uncommitted",
    );
    assert!(uncommitted_table_read.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(uncommitted_table_read.last().unwrap().1, [b'I']);
    let uncommitted_dropped_table = query(
        &mut restarted_connection,
        "SELECT id FROM restart_drop_target WHERE id = 90",
    );
    assert!(!uncommitted_dropped_table
        .iter()
        .any(|(kind, _)| *kind == b'E'));
    assert_eq!(selected_ids(&uncommitted_dropped_table), [b"90".to_vec()]);
    let uncommitted_alter_row = query(
        &mut restarted_connection,
        "SELECT id FROM restart_alter_target WHERE id = 91",
    );
    assert!(!uncommitted_alter_row.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(selected_ids(&uncommitted_alter_row), [b"91".to_vec()]);
    let restored_column = query(
        &mut restarted_connection,
        "SELECT removable FROM restart_alter_target WHERE id = 91",
    );
    assert!(!restored_column.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(selected_ids(&restored_column), [b"910".to_vec()]);
    let uncommitted_column = query(
        &mut restarted_connection,
        "SELECT extra FROM restart_alter_target",
    );
    assert!(uncommitted_column.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(uncommitted_column.last().unwrap().1, [b'I']);
    let collision_target_key = query(
        &mut restarted_connection,
        "SELECT id FROM restart_rows WHERE id = 31",
    );
    assert!(!collision_target_key.iter().any(|(kind, _)| *kind == b'E'));
    assert_eq!(selected_ids(&collision_target_key), [b"31".to_vec()]);
    for (table, id) in [
        ("restart_delete_parent", "50"),
        ("restart_delete_parent", "51"),
        ("restart_delete_child", "1"),
    ] {
        let rows = query(
            &mut restarted_connection,
            &format!("SELECT id FROM {table} WHERE id = {id}"),
        );
        assert!(!rows.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(selected_ids(&rows), [id.as_bytes().to_vec()]);
    }
    let old_key = query(
        &mut restarted_connection,
        "SELECT id FROM restart_rows WHERE id = 2",
    );
    assert!(!old_key.iter().any(|(kind, _)| *kind == b'E'));
    assert!(selected_ids(&old_key).is_empty());
    let rolled_back_key = query(
        &mut restarted_connection,
        "SELECT id FROM restart_rows WHERE id = 30",
    );
    assert!(!rolled_back_key.iter().any(|(kind, _)| *kind == b'E'));
    assert!(selected_ids(&rolled_back_key).is_empty());
    let failed_batch_key = query(
        &mut restarted_connection,
        "SELECT id FROM restart_rows WHERE id = 40",
    );
    assert!(!failed_batch_key.iter().any(|(kind, _)| *kind == b'E'));
    assert!(selected_ids(&failed_batch_key).is_empty());
    let committed_deleted_keys = query(
        &mut restarted_connection,
        "SELECT id FROM restart_rows WHERE id IN (60, 61)",
    );
    assert!(!committed_deleted_keys.iter().any(|(kind, _)| *kind == b'E'));
    assert!(selected_ids(&committed_deleted_keys).is_empty());

    restarted_connection
        .shutdown(std::net::Shutdown::Both)
        .unwrap();
    restarted_server.stop();
    std::fs::remove_dir_all(data_dir).unwrap();
}

#[test]
fn wal_startup_replays_commits_and_discards_private_batches() {
    use qdb_types::Scalar;
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../target/wal-restart-{id}"));
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = probe.local_addr().unwrap().to_string();
    drop(probe);
    let mut server = RunningServer::start(&root, &address);
    let mut conn = connect(&address, &mut server);
    for sql in [
        "CREATE TABLE events (id INT,ts TIMESTAMP) TIMESTAMP(ts) PARTITION BY DAY WAL",
        "BEGIN",
        "INSERT INTO events VALUES (2,'2021-01-02T00:00:00Z'),(1,'2021-01-01T00:00:00Z')",
        "COMMIT",
        "BEGIN",
        "INSERT INTO events VALUES (9,'2021-01-03T00:00:00Z')",
    ] {
        let reply = query(&mut conn, sql);
        assert!(
            reply.iter().all(|(kind, _)| *kind != b'E'),
            "{sql}: {reply:?}"
        );
    }
    server.stop();
    // Guarantee a committed but unapplied event, regardless of worker timing.
    let send = |id| {
        qdb_storage::append_wal_rows(
            &root,
            "events",
            &[vec![Scalar::Int(id), Scalar::Timestamp(0)]],
        )
        .unwrap()
    };
    send(0);
    let mut server = RunningServer::start(&root, &address);
    let mut conn = connect(&address, &mut server);
    assert_eq!(
        qdb_storage::wal_position(&root, "events")
            .unwrap()
            .writer_txn,
        2
    );
    assert_eq!(
        selected_ids(&query(&mut conn, "SELECT id FROM events ORDER BY ts")),
        [b"0".to_vec(), b"1".to_vec(), b"2".to_vec()]
    );
    assert_eq!(
        selected_ids(&query(&mut conn, "SELECT writerTxn FROM wal_tables()")),
        [b"2".to_vec()]
    );
    server.stop();
    send(4);
    for expected in [b"1\n", b"0\n"] {
        let output = Command::new(env!("CARGO_BIN_EXE_qdb"))
            .args(["wal-apply", "--data-dir"])
            .arg(&root)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, expected);
    }
    assert_eq!(
        qdb_storage::open_table(&root, "events")
            .unwrap()
            .row_count(),
        4
    );
    std::fs::remove_dir_all(root).unwrap();
}
