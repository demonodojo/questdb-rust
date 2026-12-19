use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

fn fixture() -> String {
    format!("{}/../../tests/fixtures/h1", env!("CARGO_MANIFEST_DIR"))
}

fn get_query(address: &str, query: &str) -> String {
    let encoded = query.replace(' ', "+");
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    write!(
        stream,
        "GET /exec?query={encoded} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn raw_request(address: &str, request: &[u8]) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream.write_all(request).unwrap();
    stream.shutdown(Shutdown::Write).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn copy_tree(source: &Path, destination: &Path) {
    std::fs::create_dir_all(destination).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let output = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &output);
        } else {
            std::fs::copy(entry.path(), output).unwrap();
        }
    }
}

#[test]
fn http_exec_serves_read_only_query_json() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_qdb"))
        .arg("serve")
        .arg("--data-dir")
        .arg(fixture())
        .arg("--http-bind")
        .arg("127.0.0.1:0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let address = line.trim().strip_prefix("listening on ").unwrap();
    let response = get_query(address, "SELECT id FROM sensors WHERE id > 1");

    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    let body = response.split_once("\r\n\r\n").unwrap().1;
    assert_eq!(
        body,
        "{\"query\":\"SELECT id FROM sensors WHERE id > 1\",\"columns\":[{\"name\":\"id\",\"type\":\"LONG\"}],\"timestamp\":-1,\"dataset\":[[2]],\"count\":1}"
    );

    let response = get_query(address, "SELECT tag FROM sensors LIMIT 0");
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    let body = response.split_once("\r\n\r\n").unwrap().1;
    assert_eq!(
        body,
        "{\"query\":\"SELECT tag FROM sensors LIMIT 0\",\"columns\":[{\"name\":\"tag\",\"type\":\"VARCHAR\"}],\"timestamp\":-1,\"dataset\":[],\"count\":0}"
    );
    let response = get_query(address, "SELECT location FROM sensors LIMIT 0");
    assert!(
        response.contains(r#"{"name":"location","type":"SYMBOL"}"#),
        "{response}"
    );
    let response = get_query(address, "SELECT ts FROM sensors LIMIT 1");
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    let body = response.split_once("\r\n\r\n").unwrap().1;
    assert_eq!(
        body,
        "{\"query\":\"SELECT ts FROM sensors LIMIT 1\",\"columns\":[{\"name\":\"ts\",\"type\":\"TIMESTAMP\"}],\"timestamp\":0,\"dataset\":[[\"2020-01-02T03:04:05.000000Z\"]],\"count\":1}"
    );
    let response = get_query(address, "SELECT nope FROM sensors");
    assert!(
        response.starts_with("HTTP/1.1 400 Bad Request\r\n"),
        "{response}"
    );
    let body = response.split_once("\r\n\r\n").unwrap().1;
    assert_eq!(
        body,
        "{\"query\":\"SELECT nope FROM sensors\",\"error\":\"Invalid column: nope\",\"position\":7}"
    );

    let response = raw_request(address, b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
    let response = raw_request(address, b"GET /exec HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert!(
        response.starts_with("HTTP/1.1 400 Bad Request\r\n"),
        "{response}"
    );
    let response = raw_request(
        address,
        b"GET /exec?query=%Q0 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(
        response.starts_with("HTTP/1.1 400 Bad Request\r\n"),
        "{response}"
    );
    let response = raw_request(address, b"GET /health HTTP/1.1\r\nHost: local");
    assert!(
        response.starts_with("HTTP/1.1 400 Bad Request\r\n"),
        "{response}"
    );
    let response = raw_request(address, &vec![b'a'; 16 * 1024 + 1]);
    assert!(
        response.starts_with("HTTP/1.1 431 Request Header Fields Too Large\r\n"),
        "{response}"
    );
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn ilp_tcp_appends_fixed_string_varchar_and_new_symbol_values() {
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let data_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("qdb-ilp-test-{id}"));
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/h1_write/db/append_probe");
    copy_tree(&source, &data_dir.join("db/append_probe"));
    let symbol_source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/h1_write/db/tag_probe");
    copy_tree(&symbol_source, &data_dir.join("db/tag_probe"));
    let string_source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/h1_write/db/string_probe");
    copy_tree(&string_source, &data_dir.join("db/string_probe"));
    let varchar_source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/h1_write/db/varchar_probe");
    copy_tree(&varchar_source, &data_dir.join("db/varchar_probe"));

    let columns = [
        ("ts", qdb_types::TAG_TIMESTAMP),
        ("value", qdb_types::TAG_LONG),
    ]
    .map(|(name, type_tag)| qdb_storage::ColumnDefinition {
        name: name.into(),
        type_tag,
    });
    qdb_storage::create_wal_table(
        &data_dir,
        "wal_probe",
        &columns,
        0,
        qdb_types::PARTITION_BY_DAY,
        &[],
        &[],
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_qdb"))
        .arg("serve")
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("--http-bind")
        .arg("127.0.0.1:0")
        .arg("--ilp-bind")
        .arg("127.0.0.1:0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    let ilp_address = loop {
        line.clear();
        assert_ne!(
            stdout.read_line(&mut line).unwrap(),
            0,
            "server exited early"
        );
        if let Some(address) = line.trim().strip_prefix("line tcp listening on ") {
            break address.to_string();
        }
    };
    let mut stream = TcpStream::connect(&ilp_address).unwrap();
    stream
        .write_all(b"append_probe value=30i 1577836802000000")
        .unwrap();
    thread::sleep(Duration::from_millis(10));
    stream
        .write_all(
            b"000\nappend_probe value=40i 1577836803000000000\ntag_probe,site=north value=30i 1577836802000000000\nwal_probe value=2i 1577836802000000000\nwal_probe value=1i 1577836801000000000\n",
        )
        .unwrap();
    drop(stream);

    let mut appended = false;
    for _ in 0..500 {
        if qdb_storage::open_table(&data_dir, "append_probe")
            .is_ok_and(|table| table.row_count() == 4)
            && qdb_storage::open_table(&data_dir, "tag_probe")
                .is_ok_and(|table| table.row_count() == 3)
            && qdb_storage::wal_position(&data_dir, "wal_probe")
                .is_ok_and(|pos| pos.writer_txn == 2)
        {
            appended = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    if !appended {
        let _ = child.kill();
        let output = child.wait_with_output().unwrap();
        panic!(
            "ILP row was not committed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(
        qdb_storage::open_table(&data_dir, "wal_probe")
            .unwrap()
            .columns[1],
        [qdb_types::Scalar::Long(1), qdb_types::Scalar::Long(2)]
    );
    let table = qdb_storage::open_table(&data_dir, "append_probe").unwrap();
    assert_eq!(
        table.columns[1],
        vec![
            qdb_types::Scalar::Long(10),
            qdb_types::Scalar::Long(20),
            qdb_types::Scalar::Long(30),
            qdb_types::Scalar::Long(40)
        ]
    );
    assert_eq!(
        table.columns[0][2],
        qdb_types::Scalar::Timestamp(1_577_836_802_000_000)
    );
    let symbol_table = qdb_storage::open_table(&data_dir, "tag_probe").unwrap();
    assert_eq!(symbol_table.row_count(), 3);
    assert_eq!(symbol_table.txn.symbol_counts, vec![2]);
    assert_eq!(
        symbol_table.columns[1],
        vec![
            qdb_types::Scalar::Text("north".into()),
            qdb_types::Scalar::Text("south".into()),
            qdb_types::Scalar::Text("north".into())
        ]
    );

    let symbol_txn_path = data_dir.join("db/tag_probe/_txn");
    let mut new_symbol = TcpStream::connect(&ilp_address).unwrap();
    new_symbol
        .write_all(b"tag_probe,site=west value=40i 1577836803000000000\n")
        .unwrap();
    drop(new_symbol);
    let mut west_appended = false;
    for _ in 0..100 {
        if qdb_storage::open_table(&data_dir, "tag_probe")
            .is_ok_and(|table| table.row_count() == 4 && table.txn.symbol_counts == vec![3])
        {
            west_appended = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(west_appended, "ILP did not append a new SYMBOL key");
    assert_eq!(
        qdb_storage::open_table(&data_dir, "tag_probe")
            .unwrap()
            .columns[1][3],
        qdb_types::Scalar::Text("west".into())
    );
    let mut escaped_tag = TcpStream::connect(&ilp_address).unwrap();
    escaped_tag
        .write_all(b"tag_probe,site=west\\ bay value=50i 1577836804000000000\n")
        .unwrap();
    drop(escaped_tag);
    let mut escaped_appended = false;
    for _ in 0..100 {
        if qdb_storage::open_table(&data_dir, "tag_probe")
            .is_ok_and(|table| table.row_count() == 5 && table.txn.symbol_counts == vec![4])
        {
            escaped_appended = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(escaped_appended, "ILP did not append an escaped SYMBOL key");
    assert_eq!(
        qdb_storage::open_table(&data_dir, "tag_probe")
            .unwrap()
            .columns[1][4],
        qdb_types::Scalar::Text("west bay".into())
    );

    let symbol_txn_before_bad_escape = std::fs::read(&symbol_txn_path).unwrap();
    let mut bad_escape = TcpStream::connect(&ilp_address).unwrap();
    bad_escape
        .write_all(b"tag_probe,site=bad\\ value=60i 1577836805000000000\n")
        .unwrap();
    drop(bad_escape);
    thread::sleep(Duration::from_millis(30));
    assert_eq!(
        std::fs::read(&symbol_txn_path).unwrap(),
        symbol_txn_before_bad_escape
    );

    let mut string_line = TcpStream::connect(&ilp_address).unwrap();
    string_line
        .write_all("string_probe text=\"from ILP, café 🛰️\" 1577836801000000000\n".as_bytes())
        .unwrap();
    drop(string_line);
    let mut string_appended = false;
    for _ in 0..100 {
        if qdb_storage::open_table(&data_dir, "string_probe")
            .is_ok_and(|table| table.row_count() == 2)
        {
            string_appended = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    if !string_appended {
        let _ = child.kill();
        let output = child.wait_with_output().unwrap();
        panic!(
            "ILP STRING row was not committed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(
        qdb_storage::open_table(&data_dir, "string_probe")
            .unwrap()
            .columns[1],
        vec![
            qdb_types::Scalar::Text("seed".into()),
            qdb_types::Scalar::Text("from ILP, café 🛰️".into())
        ]
    );

    let mut varchar_line = TcpStream::connect(&ilp_address).unwrap();
    varchar_line
        .write_all("varchar_probe text=\"🚀, 123456\" 1577836801000000000\n".as_bytes())
        .unwrap();
    drop(varchar_line);
    let mut varchar_appended = false;
    for _ in 0..100 {
        if qdb_storage::open_table(&data_dir, "varchar_probe")
            .is_ok_and(|table| table.row_count() == 2)
        {
            varchar_appended = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(varchar_appended, "ILP VARCHAR row was not committed");
    assert_eq!(
        qdb_storage::open_table(&data_dir, "varchar_probe")
            .unwrap()
            .columns[1],
        vec![
            qdb_types::Scalar::Text("seed".into()),
            qdb_types::Scalar::Text("🚀, 123456".into())
        ]
    );

    let _ = child.kill();
    let _ = child.wait();
    let reopened = Command::new(env!("CARGO_BIN_EXE_qdb"))
        .arg("query")
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("--sql")
        .arg("SELECT value FROM append_probe ORDER BY ts")
        .output()
        .unwrap();
    assert!(reopened.status.success());
    assert_eq!(
        String::from_utf8(reopened.stdout).unwrap(),
        "value\n10\n20\n30\n40\n"
    );
    let reopened = Command::new(env!("CARGO_BIN_EXE_qdb"))
        .arg("query")
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("--sql")
        .arg("SELECT site FROM tag_probe ORDER BY ts")
        .output()
        .unwrap();
    assert!(reopened.status.success());
    assert_eq!(
        String::from_utf8(reopened.stdout).unwrap(),
        "site\nnorth\nsouth\nnorth\nwest\nwest bay\n"
    );
    let reopened = Command::new(env!("CARGO_BIN_EXE_qdb"))
        .arg("query")
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("--sql")
        .arg("SELECT text FROM string_probe ORDER BY ts")
        .output()
        .unwrap();
    assert!(reopened.status.success());
    assert_eq!(
        String::from_utf8(reopened.stdout).unwrap(),
        "text\nseed\nfrom ILP, café 🛰️\n"
    );
    let reopened = Command::new(env!("CARGO_BIN_EXE_qdb"))
        .arg("query")
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("--sql")
        .arg("SELECT text FROM varchar_probe ORDER BY ts")
        .output()
        .unwrap();
    assert!(reopened.status.success());
    assert_eq!(
        String::from_utf8(reopened.stdout).unwrap(),
        "text\nseed\n🚀, 123456\n"
    );
    std::fs::remove_dir_all(data_dir).unwrap();
}
