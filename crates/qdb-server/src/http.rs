use qdb_sql::{execute, QueryResult};
use qdb_types::{Error, Scalar};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::thread;
use std::time::Duration;

const MAX_REQUEST_BYTES: usize = 16 * 1024;

pub fn serve(data_dir: &Path, bind: &str) -> Result<(), Error> {
    let listener = TcpListener::bind(bind)
        .map_err(|error| Error::new(format!("could not bind HTTP listener `{bind}`: {error}")))?;
    println!("listening on {}", listener.local_addr().map_err(io_error)?);
    std::io::stdout().flush().map_err(io_error)?;
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let data_dir = data_dir.to_path_buf();
                thread::spawn(move || handle_connection(stream, &data_dir));
            }
            Err(error) => eprintln!("HTTP accept failed: {error}"),
        }
    }
    Ok(())
}

fn handle_connection(mut stream: TcpStream, data_dir: &Path) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let response = match read_request(&mut stream) {
        Ok(request) => route_request(&request, data_dir),
        Err(ReadRequestError::TooLarge) => {
            json_response(431, "{\"error\":\"request headers too large\"}")
        }
        Err(ReadRequestError::TimedOut) => json_response(408, "{\"error\":\"request timed out\"}"),
        Err(ReadRequestError::Truncated) => {
            json_response(400, "{\"error\":\"incomplete request headers\"}")
        }
        Err(ReadRequestError::InvalidUtf8) => {
            json_response(400, "{\"error\":\"request is not valid UTF-8\"}")
        }
        Err(ReadRequestError::Io(error)) => {
            json_response(400, &format!("{{\"error\":{}}}", json_string(&error)))
        }
    };
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

#[derive(Debug, PartialEq, Eq)]
enum ReadRequestError {
    TooLarge,
    TimedOut,
    Truncated,
    InvalidUtf8,
    Io(String),
}

fn read_request(stream: &mut TcpStream) -> Result<String, ReadRequestError> {
    let mut request = Vec::with_capacity(MAX_REQUEST_BYTES.min(1024));
    let mut chunk = [0_u8; 1024];
    loop {
        let remaining_with_overflow_probe = MAX_REQUEST_BYTES + 1 - request.len();
        let read_len = chunk.len().min(remaining_with_overflow_probe);
        let count = stream
            .read(&mut chunk[..read_len])
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
                    ReadRequestError::TimedOut
                }
                _ => ReadRequestError::Io(error.to_string()),
            })?;
        if count == 0 {
            return Err(ReadRequestError::Truncated);
        }
        request.extend_from_slice(&chunk[..count]);
        if request.windows(4).any(|window| window == b"\r\n\r\n") {
            if request.len() > MAX_REQUEST_BYTES {
                return Err(ReadRequestError::TooLarge);
            }
            return String::from_utf8(request).map_err(|_| ReadRequestError::InvalidUtf8);
        }
        if request.len() > MAX_REQUEST_BYTES {
            return Err(ReadRequestError::TooLarge);
        }
    }
}

fn route_request(request: &str, data_dir: &Path) -> String {
    let Some(request_line) = request.lines().next() else {
        return json_response(400, "{\"error\":\"empty request\"}");
    };
    let mut parts = request_line.split_ascii_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    if method != "GET" {
        return plain_response(405, "Method Not Allowed", "Method POST not supported\r\n");
    }
    if target == "/" || target == "/health" {
        return json_response(200, "{\"status\":\"ok\"}");
    }
    if target == "/exec" {
        return json_response(400, "{\"error\":\"missing or invalid query parameter\"}");
    }
    let Some(query_string) = target.strip_prefix("/exec?") else {
        return json_response(404, "{\"error\":\"not found\"}");
    };
    let query = query_string.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (percent_decode(key).ok()?.as_slice() == b"query")
            .then(|| percent_decode(value).ok())
            .flatten()
    });
    let Some(query) = query.and_then(|bytes| String::from_utf8(bytes).ok()) else {
        return json_response(400, "{\"error\":\"missing or invalid query parameter\"}");
    };
    let result =
        qdb_storage::DatabaseLock::shared(data_dir).and_then(|_lock| execute(data_dir, &query));
    match result {
        Ok(result) => json_response(200, &result_json(&query, &result)),
        Err(error) => {
            let unknown_column = error
                .message
                .strip_prefix("unknown column `")
                .and_then(|column| column.strip_suffix('`'));
            let message = unknown_column
                .map(|column| format!("Invalid column: {column}"))
                .unwrap_or_else(|| error.message.clone());
            let error_position = error
                .position
                .or_else(|| unknown_column.and_then(|column| query.find(column)));
            let position = error_position.map_or(String::from("null"), |value| value.to_string());
            json_response(
                400,
                &format!(
                    "{{\"query\":{},\"error\":{},\"position\":{}}}",
                    json_string(&query),
                    json_string(&message),
                    position,
                ),
            )
        }
    }
}

fn result_json(query: &str, result: &QueryResult) -> String {
    let columns = result
        .columns
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let tag = result
                .column_types
                .get(index)
                .copied()
                .map(qdb_types::type_name)
                .unwrap_or("UNSUPPORTED");
            format!(
                "{{\"name\":{},\"type\":{}}}",
                json_string(name),
                json_string(tag)
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let rows = result
        .rows
        .iter()
        .map(|row| {
            format!(
                "[{}]",
                row.iter().map(scalar_json).collect::<Vec<_>>().join(",")
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"query\":{},\"columns\":[{}],\"timestamp\":{},\"dataset\":[{}],\"count\":{}}}",
        json_string(query),
        columns,
        result.timestamp_index,
        rows,
        result.rows.len()
    )
}

fn scalar_json(value: &Scalar) -> String {
    match value {
        Scalar::Null => String::from("null"),
        Scalar::Boolean(value) => value.to_string(),
        Scalar::Byte(value) => value.to_string(),
        Scalar::Short(value) => value.to_string(),
        Scalar::Char(0) => String::from("\"\""),
        Scalar::Char(value) => char::from_u32(u32::from(*value))
            .map(|value| json_string(&value.to_string()))
            .unwrap_or_else(|| String::from("null")),
        Scalar::Int(value) => value.to_string(),
        Scalar::Long(value) => value.to_string(),
        Scalar::Float(value) if value.is_finite() => value.to_string(),
        Scalar::Double(value) if value.is_finite() => value.to_string(),
        Scalar::Float(_) | Scalar::Double(_) => String::from("null"),
        Scalar::Date(value) => json_string(&Scalar::Date(*value).to_string()),
        Scalar::Timestamp(value) => json_string(&Scalar::Timestamp(*value).to_string()),
        Scalar::Text(value) => json_string(value),
        Scalar::Long256(words) => json_string(&qdb_types::format_long256(*words)),
    }
}

fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            character if character <= '\u{1f}' => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", character as u32);
            }
            character => out.push(character),
        }
    }
    out.push('"');
    out
}

fn percent_decode(value: &str) -> Result<Vec<u8>, ()> {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => output.push(b' '),
            b'%' if index + 2 < bytes.len() => {
                let high = hex(bytes[index + 1]).ok_or(())?;
                let low = hex(bytes[index + 2]).ok_or(())?;
                output.push((high << 4) | low);
                index += 2;
            }
            b'%' => return Err(()),
            byte => output.push(byte),
        }
        index += 1;
    }
    Ok(output)
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn json_response(status: u16, body: &str) -> String {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        408 => "Request Timeout",
        404 => "Not Found",
        405 => "Method Not Allowed",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    };
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn plain_response(status: u16, reason: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn io_error(error: std::io::Error) -> Error {
    Error::new(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{
        percent_decode, read_request, result_json, route_request, ReadRequestError,
        MAX_REQUEST_BYTES,
    };
    use qdb_sql::QueryResult;
    use qdb_types::Scalar;
    use std::io::Write;
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::thread;
    use std::time::Duration;

    fn tcp_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let client = TcpStream::connect(address).unwrap();
        let (server, _) = listener.accept().unwrap();
        (client, server)
    }

    #[test]
    fn decodes_query_parameters_and_utf8() {
        assert_eq!(
            percent_decode("SELECT+%CE%B2").unwrap(),
            "SELECT β".as_bytes()
        );
        assert!(percent_decode("%Q0").is_err());
    }

    #[test]
    fn query_waits_for_publication_instead_of_recovering_an_active_writer() {
        use qdb_storage::{create_table_with_rows, ColumnDefinition, DatabaseLock};
        use std::{fs, path::Path, sync::mpsc};
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-http-publication-{}", std::process::id()));
        let lock = DatabaseLock::exclusive(&root).unwrap();
        let columns = [ColumnDefinition {
            name: "id".into(),
            type_tag: qdb_types::TAG_INT,
        }];
        let create = |id| {
            create_table_with_rows(
                &root,
                "events",
                &columns,
                -1,
                qdb_types::PARTITION_BY_NONE,
                &[vec![Scalar::Int(id)]],
            )
            .unwrap()
        };
        create(1);
        let db = root.join("db");
        let old = root.join(".qdb-rust-db-old");
        fs::rename(&db, &old).unwrap();
        let (sent, received) = mpsc::channel();
        let reader = root.clone();
        let worker = thread::spawn(move || {
            let response = route_request(
                "GET /exec?query=SELECT+id+FROM+events HTTP/1.1\r\n\r\n",
                &reader,
            );
            sent.send(response).unwrap();
        });
        assert!(received.recv_timeout(Duration::from_millis(100)).is_err());
        assert!(!db.exists());
        create(2);
        fs::remove_dir_all(old).unwrap();
        drop(lock);
        let response = received.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.join().unwrap();
        assert!(response.contains(r#""dataset":[[2]]"#), "{response}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn emits_valid_json_for_text_and_non_finite_values() {
        let result = QueryResult {
            columns: vec!["tag".into(), "reading".into()],
            column_types: vec![qdb_types::TAG_SYMBOL, qdb_types::TAG_DOUBLE],
            timestamp_index: -1,
            rows: vec![vec![Scalar::Text("a\"β".into()), Scalar::Double(f64::NAN)]],
        };
        assert_eq!(
            result_json("select", &result),
            "{\"query\":\"select\",\"columns\":[{\"name\":\"tag\",\"type\":\"SYMBOL\"},{\"name\":\"reading\",\"type\":\"DOUBLE\"}],\"timestamp\":-1,\"dataset\":[[\"a\\\"β\",null]],\"count\":1}"
        );
    }

    #[test]
    fn post_exec_matches_questdb_method_rejection() {
        let response = route_request(
            "POST /exec HTTP/1.1\r\nHost: localhost\r\n\r\n",
            std::path::Path::new("."),
        );
        assert!(response.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"));
        assert!(response.ends_with("\r\n\r\nMethod POST not supported\r\n"));
    }

    #[test]
    fn reads_fragmented_headers_and_rejects_truncated_or_oversized_requests() {
        let (mut client, mut server) = tcp_pair();
        let writer = thread::spawn(move || {
            client.write_all(b"GET /health HTTP/1.1\r\nHo").unwrap();
            thread::sleep(Duration::from_millis(10));
            client.write_all(b"st: localhost\r\n\r\n").unwrap();
        });
        assert_eq!(
            read_request(&mut server).unwrap(),
            "GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n"
        );
        writer.join().unwrap();

        let (mut client, mut server) = tcp_pair();
        client
            .write_all(b"GET /health HTTP/1.1\r\nHost: local")
            .unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        assert_eq!(read_request(&mut server), Err(ReadRequestError::Truncated));

        let (mut client, mut server) = tcp_pair();
        let writer = thread::spawn(move || {
            client
                .write_all(&vec![b'a'; MAX_REQUEST_BYTES + 1])
                .unwrap();
        });
        assert_eq!(read_request(&mut server), Err(ReadRequestError::TooLarge));
        writer.join().unwrap();
    }
}
