use crate::crud::Session;
use qdb_sql::QueryResult;
use qdb_types::{Error, Scalar};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::thread;

const PROTOCOL_V3: i32 = 196_608;
const SSL_REQUEST: i32 = 80877103;
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

#[derive(Clone)]
struct PreparedStatement {
    query: String,
    parameter_types: Vec<i32>,
}

#[derive(Clone)]
struct BoundPortal {
    statement_name: String,
    query: String,
    parameters: Vec<Option<String>>,
    parameter_types: Vec<i32>,
    executed_query: Option<String>,
    result: Option<QueryResult>,
    next_row: usize,
    result_formats: Vec<i16>,
}

pub fn bind(address: &str) -> Result<TcpListener, Error> {
    TcpListener::bind(address).map_err(|error| {
        Error::new(format!(
            "could not bind PostgreSQL listener `{address}`: {error}"
        ))
    })
}

pub fn serve(listener: TcpListener, data_dir: &Path) {
    if let Ok(address) = listener.local_addr() {
        println!("PostgreSQL Wire listening on {address}");
        let _ = std::io::stdout().flush();
    }
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let data_dir = data_dir.to_path_buf();
                thread::spawn(move || handle_connection(stream, &data_dir));
            }
            Err(error) => eprintln!("PostgreSQL accept failed: {error}"),
        }
    }
}

fn handle_connection(mut stream: TcpStream, data_dir: &Path) {
    if let Err(error) = connection_loop(&mut stream, data_dir) {
        eprintln!("PostgreSQL connection ended: {error}");
    }
}

fn connection_loop(stream: &mut TcpStream, data_dir: &Path) -> std::io::Result<()> {
    let mut statements = HashMap::<String, PreparedStatement>::new();
    let mut portals = HashMap::<String, BoundPortal>::new();
    let mut session = Session::new();
    let mut ignore_until_sync = false;
    loop {
        let length = read_i32(stream)? as usize;
        if !(8..=MAX_MESSAGE).contains(&length) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid startup packet length",
            ));
        }
        let mut packet = vec![0; length - 4];
        stream.read_exact(&mut packet)?;
        let code = i32::from_be_bytes(packet[..4].try_into().unwrap());
        if code == SSL_REQUEST {
            stream.write_all(b"N")?;
            continue;
        }
        if code != PROTOCOL_V3 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "unsupported PostgreSQL protocol",
            ));
        }
        break;
    }

    send_auth_ok(stream)?;
    send_parameter(stream, "server_version", "10.1.0")?;
    send_parameter(stream, "client_encoding", "UTF8")?;
    send_parameter(stream, "DateStyle", "ISO, MDY")?;
    send_parameter(stream, "TimeZone", "UTC")?;
    send_message(stream, b'K', &[0; 8])?;
    send_message(stream, b'Z', b"I")?;

    loop {
        let mut kind = [0];
        match stream.read_exact(&mut kind) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error),
        }
        let length = read_i32(stream)? as usize;
        if !(4..=MAX_MESSAGE).contains(&length) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid frontend message length",
            ));
        }
        let mut body = vec![0; length - 4];
        stream.read_exact(&mut body)?;
        if ignore_until_sync {
            if kind[0] == b'S' {
                ignore_until_sync = false;
                send_message(stream, b'Z', &[session.status()])?;
            } else if kind[0] == b'X' {
                return Ok(());
            }
            continue;
        }
        match kind[0] {
            b'Q' => {
                let query = cstr(&body).unwrap_or("");
                if query.trim().is_empty() {
                    send_message(stream, b'I', &[0])?;
                } else {
                    match session.execute_simple_query_message(data_dir, query) {
                        Ok(outcome) => {
                            for (statement, result) in outcome.completed {
                                send_result(stream, &statement, &result)?;
                            }
                            if let Some(error) = outcome.error {
                                send_error(stream, &error)?;
                            }
                        }
                        Err(error) => send_error(stream, &error)?,
                    }
                }
                send_message(stream, b'Z', &[session.status()])?;
            }
            b'P' => match parse_message(&body) {
                Ok((name, statement)) => {
                    if !name.is_empty() && statements.contains_key(&name) {
                        session.fail_transaction();
                        send_error(stream, &Error::new("prepared statement already exists"))?;
                        ignore_until_sync = true;
                        continue;
                    }
                    portals.retain(|_, portal| portal.statement_name != name);
                    statements.insert(name, statement);
                    send_message(stream, b'1', &[])?;
                }
                Err(error) => {
                    session.fail_transaction();
                    send_error(stream, &error)?;
                    ignore_until_sync = true;
                }
            },
            b'B' => match bind_message(&body, &statements) {
                Ok((name, portal)) => {
                    if !name.is_empty() && portals.contains_key(&name) {
                        session.fail_transaction();
                        send_error(stream, &Error::new("portal already exists"))?;
                        ignore_until_sync = true;
                        continue;
                    }
                    portals.insert(name, portal);
                    send_message(stream, b'2', &[])?;
                }
                Err(error) => {
                    session.fail_transaction();
                    send_error(stream, &error)?;
                    ignore_until_sync = true;
                }
            },
            b'D' => {
                match describe_message(stream, data_dir, &body, &statements, &portals, &mut session)
                {
                    Ok(()) => {}
                    Err(error) => {
                        session.fail_transaction();
                        send_error(stream, &error)?;
                        ignore_until_sync = true;
                    }
                }
            }
            b'E' => match execute_portal(stream, data_dir, &body, &mut portals, &mut session) {
                Ok(()) => {}
                Err(error) => {
                    session.fail_transaction();
                    send_error(stream, &error)?;
                    ignore_until_sync = true;
                }
            },
            b'C' => match close_message(&body, &mut statements, &mut portals) {
                Ok(()) => send_message(stream, b'3', &[])?,
                Err(error) => {
                    session.fail_transaction();
                    send_error(stream, &error)?;
                    ignore_until_sync = true;
                }
            },
            b'S' => send_message(stream, b'Z', &[session.status()])?,
            b'H' => stream.flush()?,
            b'X' => return Ok(()),
            _ => {
                session.fail_transaction();
                send_error(
                    stream,
                    &Error::new("only PostgreSQL simple-query messages are supported"),
                )?;
                ignore_until_sync = true;
            }
        }
    }
}

fn send_result(stream: &mut TcpStream, query: &str, result: &QueryResult) -> std::io::Result<()> {
    if !result.columns.is_empty() {
        send_row_description(stream, result, &[])?;
    }
    send_rows_and_complete(stream, query, result, &[])
}

fn send_rows_and_complete(
    stream: &mut TcpStream,
    query: &str,
    result: &QueryResult,
    formats: &[i16],
) -> std::io::Result<()> {
    if !result.columns.is_empty() {
        for row in &result.rows {
            send_data_row(stream, row, &result.column_types, formats)?;
        }
    }
    send_command_complete(stream, query, result.rows.len())
}

fn send_data_row(
    stream: &mut TcpStream,
    row: &[Scalar],
    column_types: &[i32],
    formats: &[i16],
) -> std::io::Result<()> {
    if !formats.is_empty() && formats.len() != 1 && formats.len() != row.len() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "PostgreSQL result format count does not match row columns",
        ));
    }
    let mut data = Vec::new();
    put_i16(&mut data, row.len() as i16);
    for (index, value) in row.iter().enumerate() {
        let tag = column_types.get(index).copied().unwrap_or(0);
        let format = match formats.len() {
            0 => 0,
            1 => formats[0],
            _ => *formats.get(index).unwrap_or(&0),
        };
        let value = if matches!(value, Scalar::Null) {
            None
        } else if format == 1 {
            Some(value_binary(value, tag).map_err(|error| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, error.message)
            })?)
        } else {
            value_text(value, tag).map(|value| value.into_bytes())
        };
        match value {
            None => put_i32(&mut data, -1),
            Some(value) => {
                put_i32(&mut data, value.len() as i32);
                data.extend_from_slice(&value);
            }
        }
    }
    send_message(stream, b'D', &data)
}

fn send_command_complete(
    stream: &mut TcpStream,
    query: &str,
    row_count: usize,
) -> std::io::Result<()> {
    let upper = crate::crud::final_statement(query)
        .unwrap_or(query)
        .trim_start()
        .to_ascii_uppercase();
    let command = if upper.starts_with("SELECT") {
        format!("SELECT {row_count}")
    } else if upper.starts_with("INSERT")
        || upper.starts_with("WITH INS AS (")
        || upper.starts_with("WITH W AS (INSERT")
    {
        format!("INSERT 0 {}", row_count.max(1))
    } else if upper.starts_with("UPDATE")
        || upper.starts_with("WITH UPD AS (")
        || upper.starts_with("WITH W AS (UPDATE")
    {
        format!("UPDATE {row_count}")
    } else if upper.starts_with("DELETE") || upper.starts_with("WITH D AS (") {
        format!("DELETE {row_count}")
    } else if upper.starts_with("CREATE TABLE") {
        "CREATE TABLE".to_string()
    } else if upper.starts_with("DROP TABLE") {
        "DROP TABLE".to_string()
    } else if upper.starts_with("BEGIN") {
        "BEGIN".to_string()
    } else if upper.starts_with("START TRANSACTION") {
        "START TRANSACTION".to_string()
    } else if upper.starts_with("COMMIT") || upper.starts_with("END") {
        "COMMIT".to_string()
    } else if upper.starts_with("ROLLBACK") || upper.starts_with("ABORT") {
        "ROLLBACK".to_string()
    } else if upper.starts_with("SAVEPOINT") {
        "SAVEPOINT".to_string()
    } else if upper.starts_with("RELEASE") {
        "RELEASE".to_string()
    } else if upper.starts_with("SET TRANSACTION")
        || upper.starts_with("SET SESSION CHARACTERISTICS")
    {
        "SET".to_string()
    } else if upper.starts_with("SET CONSTRAINTS") {
        "SET CONSTRAINTS".to_string()
    } else if upper.starts_with("SET ") {
        "SET".to_string()
    } else if upper.starts_with("RESET ") {
        "RESET".to_string()
    } else {
        "OK".to_string()
    };
    let mut complete = Vec::new();
    put_cstr(&mut complete, &command);
    send_message(stream, b'C', &complete)
}

fn send_row_description(
    stream: &mut TcpStream,
    result: &QueryResult,
    formats: &[i16],
) -> std::io::Result<()> {
    if !formats.is_empty() && formats.len() != 1 && formats.len() != result.columns.len() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "PostgreSQL result format count does not match result columns",
        ));
    }
    let mut description = Vec::new();
    put_i16(&mut description, result.columns.len() as i16);
    for (index, name) in result.columns.iter().enumerate() {
        put_cstr(&mut description, name);
        put_i32(&mut description, 0);
        put_i16(&mut description, 0);
        put_i32(
            &mut description,
            pg_oid(result.column_types.get(index).copied().unwrap_or(0)),
        );
        put_i16(
            &mut description,
            pg_type_size(result.column_types.get(index).copied().unwrap_or(0)),
        );
        put_i32(&mut description, -1);
        put_i16(
            &mut description,
            match formats.len() {
                0 => 0,
                1 => formats[0],
                _ => *formats.get(index).unwrap_or(&0),
            },
        );
    }
    send_message(stream, b'T', &description)
}

fn parse_message(body: &[u8]) -> Result<(String, PreparedStatement), Error> {
    let mut at = 0;
    let name = read_cstr(body, &mut at)?;
    let query = read_cstr(body, &mut at)?;
    let count = read_i16_at(body, &mut at)?;
    if count < 0 {
        return Err(Error::new("negative PostgreSQL parameter type count"));
    }
    let mut parameter_types = Vec::with_capacity(count as usize);
    for _ in 0..count {
        parameter_types.push(read_i32_at(body, &mut at)?);
    }
    ensure_consumed(body, at)?;
    let inferred_count = max_parameter_index(&query);
    if parameter_types.is_empty() {
        parameter_types.resize(inferred_count, 0);
    } else if parameter_types.len() < inferred_count {
        return Err(Error::new("PostgreSQL parameter type list is too short"));
    }
    Ok((
        name,
        PreparedStatement {
            query,
            parameter_types,
        },
    ))
}

fn bind_message(
    body: &[u8],
    statements: &HashMap<String, PreparedStatement>,
) -> Result<(String, BoundPortal), Error> {
    let mut at = 0;
    let portal_name = read_cstr(body, &mut at)?;
    let statement_name = read_cstr(body, &mut at)?;
    let statement = statements
        .get(&statement_name)
        .ok_or_else(|| Error::new("prepared statement does not exist"))?;
    let format_count = read_i16_at(body, &mut at)?;
    if format_count < 0 {
        return Err(Error::new("negative PostgreSQL parameter format count"));
    }
    let mut formats = Vec::with_capacity(format_count as usize);
    for _ in 0..format_count {
        formats.push(read_i16_at(body, &mut at)?);
    }
    if !formats.is_empty() && formats.len() != 1 && formats.len() != statement.parameter_types.len()
    {
        return Err(Error::new("invalid PostgreSQL parameter format count"));
    }
    if formats.iter().any(|format| *format != 0 && *format != 1) {
        return Err(Error::new("invalid PostgreSQL parameter format code"));
    }
    let parameter_count = read_i16_at(body, &mut at)?;
    if parameter_count < 0 || parameter_count as usize != statement.parameter_types.len() {
        return Err(Error::new(
            "PostgreSQL parameter count does not match statement",
        ));
    }
    let mut parameters = Vec::with_capacity(parameter_count as usize);
    for index in 0..parameter_count as usize {
        let length = read_i32_at(body, &mut at)?;
        if length == -1 {
            parameters.push(None);
            continue;
        }
        if length < 0 {
            return Err(Error::new("invalid PostgreSQL parameter length"));
        }
        let end = at
            .checked_add(length as usize)
            .ok_or_else(|| Error::new("PostgreSQL parameter length overflow"))?;
        let bytes = body
            .get(at..end)
            .ok_or_else(|| Error::new("truncated PostgreSQL parameter"))?;
        at = end;
        let type_oid = statement.parameter_types[index];
        let format = match formats.len() {
            0 => 0,
            1 => formats[0],
            _ => formats[index],
        };
        let literal = if format == 0 {
            let text = std::str::from_utf8(bytes)
                .map_err(|_| Error::new("PostgreSQL text parameter is not UTF-8"))?;
            parameter_literal(type_oid, text)?
        } else if format == 1 {
            binary_parameter_literal(type_oid, bytes)?
        } else {
            return Err(Error::new("invalid PostgreSQL parameter format code"));
        };
        parameters.push(Some(literal));
    }
    let result_format_count = read_i16_at(body, &mut at)?;
    if result_format_count < 0 {
        return Err(Error::new("negative PostgreSQL result format count"));
    }
    let mut result_formats = Vec::with_capacity(result_format_count as usize);
    for _ in 0..result_format_count {
        let format = read_i16_at(body, &mut at)?;
        if format != 0 && format != 1 {
            return Err(Error::new("invalid PostgreSQL result format code"));
        }
        result_formats.push(format);
    }
    ensure_consumed(body, at)?;
    Ok((
        portal_name,
        BoundPortal {
            query: statement.query.clone(),
            statement_name,
            parameters,
            parameter_types: statement.parameter_types.clone(),
            executed_query: None,
            result: None,
            next_row: 0,
            result_formats,
        },
    ))
}

fn describe_message(
    stream: &mut TcpStream,
    data_dir: &Path,
    body: &[u8],
    statements: &HashMap<String, PreparedStatement>,
    portals: &HashMap<String, BoundPortal>,
    session: &mut Session,
) -> Result<(), Error> {
    let (&target, rest) = body
        .split_first()
        .ok_or_else(|| Error::new("empty PostgreSQL Describe message"))?;
    let mut at = 0;
    let name = read_cstr(rest, &mut at)?;
    ensure_consumed(rest, at)?;
    let (query, parameters, parameter_types, result_formats) = match target {
        b'S' => {
            let statement = statements
                .get(&name)
                .ok_or_else(|| Error::new("prepared statement does not exist"))?;
            let mut description = Vec::new();
            put_i16(&mut description, statement.parameter_types.len() as i16);
            for oid in &statement.parameter_types {
                put_i32(&mut description, *oid);
            }
            send_message(stream, b't', &description).map_err(|error| {
                Error::new(format!("cannot write PostgreSQL response: {error}"))
            })?;
            (
                statement.query.clone(),
                vec![None; statement.parameter_types.len()],
                statement.parameter_types.clone(),
                Vec::new(),
            )
        }
        b'P' => {
            let portal = portals
                .get(&name)
                .ok_or_else(|| Error::new("portal does not exist"))?;
            (
                portal.query.clone(),
                portal.parameters.clone(),
                portal.parameter_types.clone(),
                portal.result_formats.clone(),
            )
        }
        _ => return Err(Error::new("invalid PostgreSQL Describe target")),
    };
    match describe_bound(session, data_dir, &query, &parameters, &parameter_types) {
        Ok(result) if result.columns.is_empty() => send_message(stream, b'n', &[])
            .map_err(|error| Error::new(format!("cannot write PostgreSQL response: {error}"))),
        Ok(result) => send_row_description(stream, &result, &result_formats)
            .map_err(|error| Error::new(format!("cannot write PostgreSQL response: {error}"))),
        Err(_) if target == b'S' => send_message(stream, b'n', &[])
            .map_err(|error| Error::new(format!("cannot write PostgreSQL response: {error}"))),
        Err(error) => Err(error),
    }
}

fn execute_portal(
    stream: &mut TcpStream,
    data_dir: &Path,
    body: &[u8],
    portals: &mut HashMap<String, BoundPortal>,
    session: &mut Session,
) -> Result<(), Error> {
    let mut at = 0;
    let name = read_cstr(body, &mut at)?;
    let max_rows = read_i32_at(body, &mut at)?;
    ensure_consumed(body, at)?;
    if max_rows < 0 {
        return Err(Error::new("negative PostgreSQL Execute row limit"));
    }
    let portal = portals
        .get_mut(&name)
        .ok_or_else(|| Error::new("portal does not exist"))?;
    if portal.result.is_none() {
        let prepared = portal
            .parameters
            .iter()
            .map(|parameter| parameter.as_deref())
            .collect::<Vec<_>>();
        let sql = substitute_parameters(&portal.query, &prepared)?;
        let aborted_commit = session.status() == b'E'
            && ["commit", "end"].iter().any(|keyword| {
                sql.trim_start()
                    .get(..keyword.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(keyword))
            });
        portal.result = Some(session.execute(data_dir, &sql)?);
        portal.executed_query = Some(if aborted_commit {
            "ROLLBACK".to_owned()
        } else {
            sql
        });
    }
    let result = portal.result.as_ref().unwrap();
    if result.columns.is_empty() {
        let query = portal.executed_query.as_deref().unwrap_or(&portal.query);
        return send_command_complete(stream, query, result.rows.len())
            .map_err(|error| Error::new(format!("cannot write PostgreSQL response: {error}")));
    }
    let total_rows = result.rows.len();
    let start = portal.next_row;
    let end = if max_rows == 0 {
        total_rows
    } else {
        start.saturating_add(max_rows as usize).min(total_rows)
    };
    if !result.columns.is_empty() {
        for row in &result.rows[start..end] {
            send_data_row(stream, row, &result.column_types, &portal.result_formats).map_err(
                |error| Error::new(format!("cannot write PostgreSQL response: {error}")),
            )?;
        }
    }
    portal.next_row = end;
    if end < total_rows {
        send_message(stream, b's', &[])
            .map_err(|error| Error::new(format!("cannot write PostgreSQL response: {error}")))
    } else {
        let query = portal.executed_query.as_deref().unwrap_or(&portal.query);
        send_command_complete(stream, query, end)
            .map_err(|error| Error::new(format!("cannot write PostgreSQL response: {error}")))
    }
}

fn close_message(
    body: &[u8],
    statements: &mut HashMap<String, PreparedStatement>,
    portals: &mut HashMap<String, BoundPortal>,
) -> Result<(), Error> {
    let (&target, rest) = body
        .split_first()
        .ok_or_else(|| Error::new("empty PostgreSQL Close message"))?;
    let mut at = 0;
    let name = read_cstr(rest, &mut at)?;
    ensure_consumed(rest, at)?;
    match target {
        b'S' => {
            statements.remove(&name);
            portals.retain(|_, portal| portal.statement_name != name);
        }
        b'P' => {
            portals.remove(&name);
        }
        _ => return Err(Error::new("invalid PostgreSQL Close target")),
    }
    Ok(())
}

fn describe_bound(
    session: &mut Session,
    data_dir: &Path,
    query: &str,
    parameters: &[Option<String>],
    _parameter_types: &[i32],
) -> Result<QueryResult, Error> {
    let params = parameters
        .iter()
        .map(|parameter| parameter.as_deref())
        .collect::<Vec<_>>();
    session.describe(data_dir, &substitute_parameters(query, &params)?)
}

fn substitute_parameters(query: &str, parameters: &[Option<&str>]) -> Result<String, Error> {
    let mut result = String::with_capacity(query.len());
    let mut chars = query.chars().peekable();
    let mut in_string = false;
    let mut in_identifier = false;
    let mut in_line_comment = false;
    let mut block_comment_depth = 0_usize;
    while let Some(ch) = chars.next() {
        if in_line_comment {
            result.push(ch);
            if ch == '\n' || ch == '\r' {
                in_line_comment = false;
            }
            continue;
        }
        if block_comment_depth > 0 {
            result.push(ch);
            if ch == '/' && chars.peek() == Some(&'*') {
                result.push(chars.next().unwrap());
                block_comment_depth += 1;
            } else if ch == '*' && chars.peek() == Some(&'/') {
                result.push(chars.next().unwrap());
                block_comment_depth -= 1;
            }
            continue;
        }
        if ch == '\'' {
            result.push(ch);
            if in_string && chars.peek() == Some(&'\'') {
                result.push(chars.next().unwrap());
                continue;
            }
            in_string = !in_string;
            continue;
        }
        if ch == '"' && !in_string {
            result.push(ch);
            if in_identifier && chars.peek() == Some(&'"') {
                result.push(chars.next().unwrap());
            } else {
                in_identifier = !in_identifier;
            }
            continue;
        }
        if !in_string && !in_identifier && ch == '-' && chars.peek() == Some(&'-') {
            result.push(ch);
            result.push(chars.next().unwrap());
            in_line_comment = true;
            continue;
        }
        if !in_string && !in_identifier && ch == '/' && chars.peek() == Some(&'*') {
            result.push(ch);
            result.push(chars.next().unwrap());
            block_comment_depth = 1;
            continue;
        }
        if ch == '$'
            && !in_string
            && !in_identifier
            && chars.peek().is_some_and(char::is_ascii_digit)
        {
            let mut index = 0_usize;
            while let Some(next) = chars.peek().copied() {
                if !next.is_ascii_digit() {
                    break;
                }
                chars.next();
                index = index
                    .checked_mul(10)
                    .and_then(|value| value.checked_add(next as usize - '0' as usize))
                    .ok_or_else(|| Error::new("PostgreSQL parameter index overflow"))?;
            }
            if index == 0 {
                return Err(Error::new("PostgreSQL parameter indexes start at one"));
            }
            let value = parameters
                .get(index - 1)
                .ok_or_else(|| Error::new(format!("PostgreSQL parameter ${index} is missing")))?;
            match value {
                Some(value) => result.push_str(value),
                None => result.push_str("NULL"),
            }
        } else {
            result.push(ch);
        }
    }
    Ok(result)
}

fn parameter_literal(type_oid: i32, value: &str) -> Result<String, Error> {
    if type_oid == 16 {
        return match value.to_ascii_lowercase().as_str() {
            "t" | "true" | "1" => Ok("TRUE".into()),
            "f" | "false" | "0" => Ok("FALSE".into()),
            _ => Err(Error::new("invalid boolean PostgreSQL parameter")),
        };
    }
    let numeric_type = matches!(type_oid, 20 | 21 | 23 | 26 | 700 | 701 | 1700);
    if numeric_type || (type_oid == 0 && is_safe_numeric_literal(value)) {
        if !is_safe_numeric_literal(value) {
            return Err(Error::new("invalid numeric PostgreSQL parameter"));
        }
        return Ok(value.to_string());
    }
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            quoted.push('\'');
        }
        quoted.push(ch);
    }
    quoted.push('\'');
    Ok(quoted)
}

fn is_safe_numeric_literal(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let mut at = usize::from(matches!(bytes[0], b'+' | b'-'));
    let mut digits = 0;
    while bytes.get(at).is_some_and(u8::is_ascii_digit) {
        at += 1;
        digits += 1;
    }
    if bytes.get(at) == Some(&b'.') {
        at += 1;
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return false;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(bytes.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        let exponent_start = at;
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        if at == exponent_start {
            return false;
        }
    }
    at == bytes.len()
}

fn max_parameter_index(query: &str) -> usize {
    let mut chars = query.chars().peekable();
    let mut in_string = false;
    let mut in_identifier = false;
    let mut in_line_comment = false;
    let mut block_comment_depth = 0_usize;
    let mut maximum = 0_usize;
    while let Some(ch) = chars.next() {
        if in_line_comment {
            if ch == '\n' || ch == '\r' {
                in_line_comment = false;
            }
            continue;
        }
        if block_comment_depth > 0 {
            if ch == '/' && chars.peek() == Some(&'*') {
                chars.next();
                block_comment_depth += 1;
            } else if ch == '*' && chars.peek() == Some(&'/') {
                chars.next();
                block_comment_depth -= 1;
            }
            continue;
        }
        if ch == '\'' {
            if in_string && chars.peek() == Some(&'\'') {
                chars.next();
                continue;
            }
            in_string = !in_string;
        } else if ch == '"' && !in_string {
            if in_identifier && chars.peek() == Some(&'"') {
                chars.next();
            } else {
                in_identifier = !in_identifier;
            }
        } else if !in_string && !in_identifier && ch == '-' && chars.peek() == Some(&'-') {
            chars.next();
            in_line_comment = true;
        } else if !in_string && !in_identifier && ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            block_comment_depth = 1;
        } else if ch == '$'
            && !in_string
            && !in_identifier
            && chars.peek().is_some_and(char::is_ascii_digit)
        {
            let mut index = 0_usize;
            while let Some(next) = chars.peek().copied() {
                if !next.is_ascii_digit() {
                    break;
                }
                chars.next();
                index = index
                    .saturating_mul(10)
                    .saturating_add(next as usize - '0' as usize);
            }
            maximum = maximum.max(index);
        }
    }
    maximum
}

fn read_cstr(body: &[u8], at: &mut usize) -> Result<String, Error> {
    let tail = body
        .get(*at..)
        .ok_or_else(|| Error::new("truncated PostgreSQL string"))?;
    let length = tail
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(|| Error::new("unterminated PostgreSQL string"))?;
    let value = std::str::from_utf8(&tail[..length])
        .map_err(|_| Error::new("PostgreSQL string is not UTF-8"))?
        .to_string();
    *at += length + 1;
    Ok(value)
}

fn read_i16_at(body: &[u8], at: &mut usize) -> Result<i16, Error> {
    let end = (*at)
        .checked_add(2)
        .ok_or_else(|| Error::new("PostgreSQL message offset overflow"))?;
    let bytes = body
        .get(*at..end)
        .ok_or_else(|| Error::new("truncated PostgreSQL message"))?;
    *at = end;
    Ok(i16::from_be_bytes(bytes.try_into().unwrap()))
}

fn read_i32_at(body: &[u8], at: &mut usize) -> Result<i32, Error> {
    let end = (*at)
        .checked_add(4)
        .ok_or_else(|| Error::new("PostgreSQL message offset overflow"))?;
    let bytes = body
        .get(*at..end)
        .ok_or_else(|| Error::new("truncated PostgreSQL message"))?;
    *at = end;
    Ok(i32::from_be_bytes(bytes.try_into().unwrap()))
}

fn ensure_consumed(body: &[u8], at: usize) -> Result<(), Error> {
    if at == body.len() {
        Ok(())
    } else {
        Err(Error::new("unexpected trailing PostgreSQL message bytes"))
    }
}

fn value_text(value: &Scalar, tag: i32) -> Option<String> {
    if matches!(value, Scalar::Null) {
        return None;
    }
    Some(match value {
        Scalar::Boolean(value) => {
            if *value {
                "t".into()
            } else {
                "f".into()
            }
        }
        Scalar::Char(0) => String::new(),
        Scalar::Float(value) if !value.is_finite() => "NaN".into(),
        Scalar::Double(value) if !value.is_finite() => "NaN".into(),
        Scalar::Timestamp(_) | Scalar::Date(_) => value.to_string(),
        _ => {
            let _ = tag;
            value.to_string()
        }
    })
}

fn pg_oid(tag: i32) -> i32 {
    match qdb_types::type_tag(tag) {
        qdb_types::TAG_BOOLEAN => 16,
        qdb_types::TAG_BYTE | qdb_types::TAG_SHORT => 21,
        qdb_types::TAG_INT => 23,
        qdb_types::TAG_LONG => 20,
        qdb_types::TAG_FLOAT => 700,
        qdb_types::TAG_DOUBLE => 701,
        qdb_types::TAG_DATE => 1082,
        qdb_types::TAG_TIMESTAMP => 1114,
        _ => 25,
    }
}

fn pg_type_size(tag: i32) -> i16 {
    match qdb_types::type_tag(tag) {
        qdb_types::TAG_BOOLEAN => 1,
        qdb_types::TAG_BYTE | qdb_types::TAG_SHORT => 2,
        qdb_types::TAG_INT | qdb_types::TAG_FLOAT | qdb_types::TAG_DATE => 4,
        qdb_types::TAG_LONG | qdb_types::TAG_DOUBLE | qdb_types::TAG_TIMESTAMP => 8,
        _ => -1,
    }
}

fn value_binary(value: &Scalar, tag: i32) -> Result<Vec<u8>, Error> {
    use qdb_types::*;
    let bytes = match (type_tag(tag), value) {
        (TAG_BOOLEAN, Scalar::Boolean(value)) => vec![u8::from(*value)],
        (TAG_BYTE, Scalar::Byte(value)) => i16::from(*value).to_be_bytes().to_vec(),
        (TAG_SHORT, Scalar::Short(value)) => value.to_be_bytes().to_vec(),
        (TAG_INT, Scalar::Int(value)) => value.to_be_bytes().to_vec(),
        (TAG_LONG, Scalar::Long(value)) => value.to_be_bytes().to_vec(),
        (TAG_FLOAT, Scalar::Float(value)) => value.to_bits().to_be_bytes().to_vec(),
        (TAG_DOUBLE, Scalar::Double(value)) => value.to_bits().to_be_bytes().to_vec(),
        (TAG_DATE, Scalar::Date(value)) => {
            let days = value.div_euclid(86_400_000) - 10_957;
            let days = i32::try_from(days)
                .map_err(|_| Error::new("DATE is outside PostgreSQL binary range"))?;
            days.to_be_bytes().to_vec()
        }
        (TAG_TIMESTAMP, Scalar::Timestamp(value)) => {
            let micros = value
                .checked_sub(946_684_800_000_000)
                .ok_or_else(|| Error::new("TIMESTAMP is outside PostgreSQL binary range"))?;
            micros.to_be_bytes().to_vec()
        }
        (_, Scalar::Char(0)) => Vec::new(),
        (_, Scalar::Char(value)) => char::from_u32(u32::from(*value))
            .ok_or_else(|| Error::new("invalid CHAR value in PostgreSQL binary result"))?
            .to_string()
            .into_bytes(),
        (_, Scalar::Text(value)) => value.as_bytes().to_vec(),
        _ => {
            return Err(Error::new(format!(
                "PostgreSQL binary result is not supported for {}",
                type_name(type_tag(tag))
            )))
        }
    };
    Ok(bytes)
}

fn binary_parameter_literal(type_oid: i32, bytes: &[u8]) -> Result<String, Error> {
    let invalid = || {
        Error::new(format!(
            "invalid binary PostgreSQL parameter for OID {type_oid}"
        ))
    };
    let numeric = match type_oid {
        16 => match bytes {
            [0] => return Ok("FALSE".into()),
            [1] => return Ok("TRUE".into()),
            _ => return Err(invalid()),
        },
        21 if bytes.len() == 2 => i16::from_be_bytes(bytes.try_into().unwrap()).to_string(),
        23 | 26 if bytes.len() == 4 => i32::from_be_bytes(bytes.try_into().unwrap()).to_string(),
        20 if bytes.len() == 8 => i64::from_be_bytes(bytes.try_into().unwrap()).to_string(),
        700 if bytes.len() == 4 => {
            let value = f32::from_bits(u32::from_be_bytes(bytes.try_into().unwrap()));
            if !value.is_finite() {
                return Err(Error::new(
                    "non-finite binary float parameter is unsupported",
                ));
            }
            value.to_string()
        }
        701 if bytes.len() == 8 => {
            let value = f64::from_bits(u64::from_be_bytes(bytes.try_into().unwrap()));
            if !value.is_finite() {
                return Err(Error::new(
                    "non-finite binary float parameter is unsupported",
                ));
            }
            value.to_string()
        }
        25 | 1042 | 1043 => {
            let text = std::str::from_utf8(bytes)
                .map_err(|_| Error::new("binary text PostgreSQL parameter is not UTF-8"))?;
            return parameter_literal(type_oid, text);
        }
        _ => return Err(invalid()),
    };
    Ok(numeric)
}

fn send_error(stream: &mut TcpStream, error: &Error) -> std::io::Result<()> {
    let mut body = Vec::new();
    body.push(b'S');
    put_cstr(&mut body, "ERROR");
    body.push(b'V');
    put_cstr(&mut body, "ERROR");
    body.push(b'C');
    // Preserve QuestDB's generic SQLSTATE unless a PostgreSQL transaction
    // semantic has an explicit SQLSTATE (for example serialization_failure).
    put_cstr(&mut body, error.sqlstate.as_deref().unwrap_or("00000"));
    body.push(b'M');
    put_cstr(&mut body, &error.message);
    if let Some(position) = error.position {
        body.push(b'P');
        put_cstr(&mut body, &(position + 1).to_string());
    }
    body.push(0);
    send_message(stream, b'E', &body)
}

fn send_auth_ok(stream: &mut TcpStream) -> std::io::Result<()> {
    send_message(stream, b'R', &0_i32.to_be_bytes())
}
fn send_parameter(stream: &mut TcpStream, key: &str, value: &str) -> std::io::Result<()> {
    let mut body = Vec::new();
    put_cstr(&mut body, key);
    put_cstr(&mut body, value);
    send_message(stream, b'S', &body)
}
fn send_message(stream: &mut TcpStream, kind: u8, body: &[u8]) -> std::io::Result<()> {
    stream.write_all(&[kind])?;
    stream.write_all(&((body.len() as i32 + 4).to_be_bytes()))?;
    stream.write_all(body)
}
fn read_i32(stream: &mut TcpStream) -> std::io::Result<i32> {
    let mut bytes = [0; 4];
    stream.read_exact(&mut bytes)?;
    Ok(i32::from_be_bytes(bytes))
}
fn put_i16(out: &mut Vec<u8>, value: i16) {
    out.extend_from_slice(&value.to_be_bytes());
}
fn put_i32(out: &mut Vec<u8>, value: i32) {
    out.extend_from_slice(&value.to_be_bytes());
}
fn put_cstr(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(value.as_bytes());
    out.push(0);
}
fn cstr(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes.split(|byte| *byte == 0).next()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::path::PathBuf;

    fn read_until_ready(stream: &mut TcpStream) -> Vec<(u8, Vec<u8>)> {
        let mut messages = Vec::new();
        loop {
            let mut kind = [0];
            stream.read_exact(&mut kind).unwrap();
            let length = read_i32(stream).unwrap() as usize;
            let mut body = vec![0; length - 4];
            stream.read_exact(&mut body).unwrap();
            let ready = kind[0] == b'Z';
            messages.push((kind[0], body));
            if ready {
                return messages;
            }
        }
    }

    #[test]
    fn explicit_sqlstate_is_sent_in_error_response() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let sender = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            send_error(
                &mut stream,
                &Error::with_sqlstate("40001", "serialization failure"),
            )
            .unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut kind = [0];
        client.read_exact(&mut kind).unwrap();
        assert_eq!(kind[0], b'E');
        let length = read_i32(&mut client).unwrap() as usize;
        let mut body = vec![0; length - 4];
        client.read_exact(&mut body).unwrap();
        assert!(body
            .windows(b"C40001\0".len())
            .any(|field| field == b"C40001\0"));
        sender.join().unwrap();
    }

    #[test]
    fn parameter_literals_cannot_inject_sql() {
        assert_eq!(parameter_literal(23, "-1.25e+2").unwrap(), "-1.25e+2");
        assert_eq!(parameter_literal(25, "O'Reilly").unwrap(), "'O''Reilly'");
        assert!(parameter_literal(23, "1; DROP TABLE sensors").is_err());
        assert!(parameter_literal(23, "--1").is_err());
    }

    #[test]
    fn parameter_substitution_skips_quoted_text_identifiers_and_comments() {
        let query = "SELECT '$1', \"$2\" /* $3 */ -- $4\n FROM sensors WHERE id = $5";
        assert_eq!(max_parameter_index(query), 5);
        assert_eq!(
            substitute_parameters(query, &[None, None, None, None, Some("7")]).unwrap(),
            "SELECT '$1', \"$2\" /* $3 */ -- $4\n FROM sensors WHERE id = 7"
        );
    }

    #[test]
    fn postgres_binary_parameters_and_results_use_network_byte_order() {
        assert_eq!(
            binary_parameter_literal(23, &[1, 2, 3, 4]).unwrap(),
            "16909060"
        );
        assert_eq!(binary_parameter_literal(21, &[0xff, 0xfe]).unwrap(), "-2");
        assert_eq!(binary_parameter_literal(16, &[1]).unwrap(), "TRUE");
        assert!(binary_parameter_literal(23, &[1, 2]).is_err());
        assert_eq!(
            value_binary(&Scalar::Int(0x0102_0304), qdb_types::TAG_INT).unwrap(),
            [1, 2, 3, 4]
        );
        assert_eq!(
            value_binary(&Scalar::Byte(-2), qdb_types::TAG_BYTE).unwrap(),
            [0xff, 0xfe]
        );
        assert_eq!(
            value_binary(&Scalar::Boolean(true), qdb_types::TAG_BOOLEAN).unwrap(),
            [1]
        );
        assert_eq!(
            value_binary(&Scalar::Float(1.5), qdb_types::TAG_FLOAT).unwrap(),
            1.5_f32.to_bits().to_be_bytes()
        );
        assert_eq!(
            value_binary(&Scalar::Double(-2.5), qdb_types::TAG_DOUBLE).unwrap(),
            (-2.5_f64).to_bits().to_be_bytes()
        );
        assert_eq!(
            value_binary(
                &Scalar::Timestamp(946_684_800_000_000),
                qdb_types::TAG_TIMESTAMP
            )
            .unwrap(),
            [0; 8]
        );
        assert_eq!(
            i32::from_be_bytes(
                value_binary(&Scalar::Date(0), qdb_types::TAG_DATE)
                    .unwrap()
                    .try_into()
                    .unwrap()
            ),
            -10_957
        );
        assert_eq!(pg_oid(qdb_types::TAG_DATE), 1082);
        assert_eq!(pg_type_size(qdb_types::TAG_BOOLEAN), 1);
        assert_eq!(pg_type_size(qdb_types::TAG_LONG), 8);
        assert_eq!(pg_type_size(qdb_types::TAG_VARCHAR), -1);
    }

    #[test]
    fn bind_decodes_binary_int4_and_keeps_binary_result_format() {
        let mut statements = HashMap::new();
        statements.insert(
            "stmt".into(),
            PreparedStatement {
                query: "SELECT id FROM sensors WHERE id = $1".into(),
                parameter_types: vec![23],
            },
        );
        let mut body = Vec::new();
        put_cstr(&mut body, "portal");
        put_cstr(&mut body, "stmt");
        put_i16(&mut body, 1);
        put_i16(&mut body, 1);
        put_i16(&mut body, 1);
        put_i32(&mut body, 4);
        body.extend_from_slice(&1_i32.to_be_bytes());
        put_i16(&mut body, 1);
        put_i16(&mut body, 1);

        let (name, portal) = bind_message(&body, &statements).unwrap();
        assert_eq!(name, "portal");
        assert_eq!(portal.parameters, vec![Some("1".into())]);
        assert_eq!(portal.result_formats, vec![1]);
    }

    #[test]
    fn close_of_missing_names_is_a_noop_and_statement_close_discards_its_portals() {
        let mut statements = HashMap::from([(
            "stmt".to_string(),
            PreparedStatement {
                query: "SELECT 1".into(),
                parameter_types: Vec::new(),
            },
        )]);
        let portal = BoundPortal {
            statement_name: "stmt".into(),
            query: "SELECT 1".into(),
            parameters: Vec::new(),
            parameter_types: Vec::new(),
            executed_query: None,
            result: None,
            next_row: 0,
            result_formats: Vec::new(),
        };
        let mut portals = HashMap::from([("portal".to_string(), portal)]);

        let mut close_missing = vec![b'S'];
        put_cstr(&mut close_missing, "missing");
        close_message(&close_missing, &mut statements, &mut portals).unwrap();
        assert_eq!(portals.len(), 1);

        let mut close_statement = vec![b'S'];
        put_cstr(&mut close_statement, "stmt");
        close_message(&close_statement, &mut statements, &mut portals).unwrap();
        assert!(statements.is_empty());
        assert!(portals.is_empty());

        let mut close_missing_portal = vec![b'P'];
        put_cstr(&mut close_missing_portal, "missing");
        close_message(&close_missing_portal, &mut statements, &mut portals).unwrap();
    }

    #[test]
    fn simple_query_returns_rows_over_postgres_wire() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/h1");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &fixture).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        let mut saw_ready = false;
        while !saw_ready {
            let mut kind = [0];
            client.read_exact(&mut kind).unwrap();
            let length = read_i32(&mut client).unwrap() as usize;
            let mut body = vec![0; length - 4];
            client.read_exact(&mut body).unwrap();
            saw_ready = kind[0] == b'Z';
        }
        let mut query = Vec::new();
        put_cstr(&mut query, "SELECT id FROM sensors ORDER BY id LIMIT 1");
        send_message(&mut client, b'Q', &query).unwrap();
        let mut saw_description = false;
        let mut saw_row = false;
        saw_ready = false;
        while !saw_ready {
            let mut kind = [0];
            client.read_exact(&mut kind).unwrap();
            let length = read_i32(&mut client).unwrap() as usize;
            let mut body = vec![0; length - 4];
            client.read_exact(&mut body).unwrap();
            match kind[0] {
                b'T' => saw_description = true,
                b'D' => saw_row = true,
                b'E' => panic!(
                    "server returned error: {}",
                    cstr(&body).unwrap_or("invalid")
                ),
                b'Z' => saw_ready = true,
                _ => {}
            }
        }
        assert!(saw_description);
        assert!(saw_row);

        let mut set_timeout = Vec::new();
        put_cstr(&mut set_timeout, "SET lock_timeout = '20ms'");
        send_message(&mut client, b'Q', &set_timeout).unwrap();
        let messages = read_until_ready(&mut client);
        assert!(messages.iter().all(|(kind, _)| *kind != b'E'));

        let mut show_timeout = Vec::new();
        put_cstr(&mut show_timeout, "SHOW lock_timeout");
        send_message(&mut client, b'Q', &show_timeout).unwrap();
        let messages = read_until_ready(&mut client);
        assert!(messages.iter().any(|(kind, _)| *kind == b'T'));
        let row = messages
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("SHOW lock_timeout should return one DataRow");
        assert_eq!(i16::from_be_bytes(row[0..2].try_into().unwrap()), 1);
        assert_eq!(i32::from_be_bytes(row[2..6].try_into().unwrap()), 4);
        assert_eq!(&row[6..], b"20ms");

        let mut current_setting = Vec::new();
        put_cstr(
            &mut current_setting,
            "SELECT current_setting('lock_timeout')",
        );
        send_message(&mut client, b'Q', &current_setting).unwrap();
        let messages = read_until_ready(&mut client);
        let row = messages
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("current_setting should return one DataRow");
        assert_eq!(&row[6..], b"20ms");

        let mut current_setting_with_from = Vec::new();
        put_cstr(
            &mut current_setting_with_from,
            "SELECT current_setting('lock_timeout', true) FROM sensors LIMIT 1",
        );
        send_message(&mut client, b'Q', &current_setting_with_from).unwrap();
        let messages = read_until_ready(&mut client);
        let row = messages
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("current_setting with FROM should return one DataRow");
        assert_eq!(&row[6..], b"20ms");

        let mut set_default_isolation = Vec::new();
        put_cstr(
            &mut set_default_isolation,
            "SET default_transaction_isolation = 'repeatable read'",
        );
        send_message(&mut client, b'Q', &set_default_isolation).unwrap();
        let messages = read_until_ready(&mut client);
        assert!(messages
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("SET")));

        let mut transaction_setting = Vec::new();
        put_cstr(
            &mut transaction_setting,
            "SELECT pg_catalog.current_setting('default_transaction_isolation', true)",
        );
        send_message(&mut client, b'Q', &transaction_setting).unwrap();
        let messages = read_until_ready(&mut client);
        let row = messages
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("current_setting should expose the session transaction default");
        assert_eq!(&row[6..], b"repeatable read");

        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn local_lock_timeout_follows_savepoint_scope_over_postgres_wire() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-wire-local-timeout-{}", std::process::id()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &server_root).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        read_until_ready(&mut client);

        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        let current_setting = |client: &mut TcpStream| {
            let messages = query(client, "SELECT current_setting('lock_timeout')");
            let row = messages
                .iter()
                .find_map(|(kind, body)| (*kind == b'D').then_some(body))
                .expect("current_setting should return a DataRow");
            String::from_utf8(row[6..].to_vec()).unwrap()
        };
        let run_ok = |client: &mut TcpStream, sql: &str, expected_status: u8| {
            let messages = query(client, sql);
            assert!(!messages.iter().any(|(kind, _)| *kind == b'E'), "{sql}");
            assert_eq!(messages.last().unwrap().1, [expected_status], "{sql}");
        };

        run_ok(&mut client, "SET lock_timeout = '20ms'", b'I');
        run_ok(&mut client, "BEGIN", b'T');
        run_ok(&mut client, "SAVEPOINT before_local", b'T');
        run_ok(&mut client, "SET LOCAL lock_timeout = '1s'", b'T');
        assert_eq!(current_setting(&mut client), "1000ms");
        run_ok(&mut client, "SAVEPOINT nested_local", b'T');
        run_ok(&mut client, "SET LOCAL lock_timeout = '2s'", b'T');
        assert_eq!(current_setting(&mut client), "2000ms");
        run_ok(&mut client, "ROLLBACK TO SAVEPOINT nested_local", b'T');
        assert_eq!(current_setting(&mut client), "1000ms");
        run_ok(&mut client, "ROLLBACK TO SAVEPOINT before_local", b'T');
        assert_eq!(current_setting(&mut client), "20ms");
        run_ok(&mut client, "SET LOCAL lock_timeout = '3s'", b'T');
        assert_eq!(current_setting(&mut client), "3000ms");
        run_ok(&mut client, "RELEASE SAVEPOINT before_local", b'T');
        assert_eq!(current_setting(&mut client), "3000ms");
        run_ok(&mut client, "ROLLBACK", b'I');
        assert_eq!(current_setting(&mut client), "20ms");

        run_ok(&mut client, "BEGIN", b'T');
        run_ok(&mut client, "SET LOCAL lock_timeout = '4s'", b'T');
        assert_eq!(current_setting(&mut client), "4000ms");
        run_ok(&mut client, "COMMIT", b'I');
        assert_eq!(current_setting(&mut client), "20ms");

        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn simple_query_multistatement_message_commits_or_rolls_back_as_one_unit() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-implicit-txn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &server_root).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        read_until_ready(&mut client);

        for (query, should_error) in [
            ("CREATE TABLE implicit_rows (id bigint PRIMARY KEY)", false),
            (
                "INSERT INTO implicit_rows VALUES (1); INSERT INTO implicit_rows VALUES (1); INSERT INTO implicit_rows VALUES (2)",
                true,
            ),
            (
                "INSERT INTO implicit_rows VALUES (3); INSERT INTO implicit_rows VALUES (4); SELECT count(*) FROM implicit_rows",
                false,
            ),
            (
                "INSERT INTO implicit_rows VALUES (5); BEGIN; INSERT INTO implicit_rows VALUES (6); ROLLBACK; INSERT INTO implicit_rows VALUES (7); SELECT count(*) FROM implicit_rows",
                false,
            ),
            (
                "BEGIN; INSERT INTO implicit_rows VALUES (8); COMMIT; INSERT INTO implicit_rows VALUES (9); SELECT count(*) FROM implicit_rows",
                false,
            ),
            (
                "INSERT INTO implicit_rows VALUES (10); SELECT missing FROM implicit_rows; INSERT INTO implicit_rows VALUES (11)",
                true,
            ),
        ] {
            let mut body = Vec::new();
            put_cstr(&mut body, query);
            send_message(&mut client, b'Q', &body).unwrap();
            let messages = read_until_ready(&mut client);
            assert_eq!(messages.last().unwrap().1, [b'I'], "{query}");
            assert_eq!(messages.iter().any(|(kind, _)| *kind == b'E'), should_error);
            if query.starts_with("INSERT INTO implicit_rows VALUES (3)") {
                assert!(messages
                    .iter()
                    .any(|(kind, body)| *kind == b'D' && body.ends_with(b"2")));
                assert_eq!(
                    messages.iter().filter(|(kind, _)| *kind == b'C').count(),
                    3
                );
            }
            if query.starts_with("INSERT INTO implicit_rows VALUES (5)") {
                assert!(messages
                    .iter()
                    .any(|(kind, body)| *kind == b'D' && body.ends_with(b"3")));
            }
            if query.starts_with("BEGIN; INSERT INTO implicit_rows VALUES (8)") {
                assert!(messages
                    .iter()
                    .any(|(kind, body)| *kind == b'D' && body.ends_with(b"5")));
                assert_eq!(
                    messages.iter().filter(|(kind, _)| *kind == b'C').count(),
                    5
                );
            }
            if query.starts_with("INSERT INTO implicit_rows VALUES (10)") {
                assert!(messages.iter().any(|(kind, _)| *kind == b'E'));
                assert_eq!(
                    messages.iter().filter(|(kind, _)| *kind == b'C').count(),
                    1
                );
            }
        }

        let mut body = Vec::new();
        put_cstr(
            &mut body,
            "BEGIN; INSERT INTO implicit_rows VALUES (12); SELECT missing FROM implicit_rows; ROLLBACK",
        );
        send_message(&mut client, b'Q', &body).unwrap();
        let messages = read_until_ready(&mut client);
        assert!(messages.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(messages.iter().filter(|(kind, _)| *kind == b'C').count(), 2);
        assert_eq!(messages.last().unwrap().1, [b'E']);
        let mut rollback = Vec::new();
        put_cstr(&mut rollback, "ROLLBACK");
        send_message(&mut client, b'Q', &rollback).unwrap();
        let messages = read_until_ready(&mut client);
        assert_eq!(messages.last().unwrap().1, [b'I']);

        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();

        assert_eq!(
            qdb_storage::open_table(&root, "implicit_rows")
                .unwrap()
                .columns[0],
            vec![
                Scalar::Long(3),
                Scalar::Long(4),
                Scalar::Long(7),
                Scalar::Long(8),
                Scalar::Long(9),
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn extended_query_multirow_constant_defaults_commit_and_unique_failure_abort_batch() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-defaults-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &server_root).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        read_until_ready(&mut client);

        let mut create = Vec::new();
        put_cstr(
            &mut create,
            "CREATE TABLE default_rows (id bigint PRIMARY KEY, code bigint DEFAULT (2 + 3 * 4) UNIQUE, note text)",
        );
        send_message(&mut client, b'Q', &create).unwrap();
        let created = read_until_ready(&mut client);
        assert!(created
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("CREATE TABLE")));

        let mut begin = Vec::new();
        put_cstr(&mut begin, "BEGIN");
        send_message(&mut client, b'Q', &begin).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'T']);

        let sql =
            "INSERT INTO default_rows (id, code, note) VALUES ($1, DEFAULT, $2), ($3, $4, $5)";
        let mut parse = Vec::new();
        put_cstr(&mut parse, "batch");
        put_cstr(&mut parse, sql);
        put_i16(&mut parse, 0);
        send_message(&mut client, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "batch_portal");
        put_cstr(&mut bind, "batch");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 5);
        for value in ["1", "first", "2", "15", "second"] {
            put_i32(&mut bind, value.len() as i32);
            bind.extend_from_slice(value.as_bytes());
        }
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "batch_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let inserted = read_until_ready(&mut client);
        assert_eq!(inserted.last().unwrap().1, [b'T']);
        assert!(inserted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 2")));

        let mut rollback = Vec::new();
        put_cstr(&mut rollback, "ROLLBACK");
        send_message(&mut client, b'Q', &rollback).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'I']);

        let mut begin = Vec::new();
        put_cstr(&mut begin, "BEGIN");
        send_message(&mut client, b'Q', &begin).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'T']);
        let mut bind = Vec::new();
        put_cstr(&mut bind, "committed_portal");
        put_cstr(&mut bind, "batch");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 5);
        for value in ["1", "first", "2", "15", "second"] {
            put_i32(&mut bind, value.len() as i32);
            bind.extend_from_slice(value.as_bytes());
        }
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "committed_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let inserted = read_until_ready(&mut client);
        assert_eq!(inserted.last().unwrap().1, [b'T']);
        assert!(inserted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 2")));

        let mut commit = Vec::new();
        put_cstr(&mut commit, "COMMIT");
        send_message(&mut client, b'Q', &commit).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'I']);

        let mut begin = Vec::new();
        put_cstr(&mut begin, "BEGIN");
        send_message(&mut client, b'Q', &begin).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'T']);

        let mut parse = Vec::new();
        put_cstr(&mut parse, "conflict");
        put_cstr(&mut parse, sql);
        put_i16(&mut parse, 0);
        send_message(&mut client, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "conflict_portal");
        put_cstr(&mut bind, "conflict");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 5);
        for value in ["3", "third", "4", "16", "fourth"] {
            put_i32(&mut bind, value.len() as i32);
            bind.extend_from_slice(value.as_bytes());
        }
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "conflict_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let failed = read_until_ready(&mut client);
        assert_eq!(failed.last().unwrap().1, [b'E']);
        let error = failed
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| String::from_utf8_lossy(body).into_owned())
            .unwrap();
        assert!(error.contains("23505"), "{error}");

        let mut rollback = Vec::new();
        put_cstr(&mut rollback, "ROLLBACK");
        send_message(&mut client, b'Q', &rollback).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'I']);
        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();

        let table = qdb_storage::open_table(&root, "default_rows").unwrap();
        assert_eq!(table.columns[0], vec![Scalar::Long(1), Scalar::Long(2)]);
        assert_eq!(table.columns[1], vec![Scalar::Long(14), Scalar::Long(15)]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn extended_query_update_and_delete_commit_or_rollback_as_one_transaction() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-update-delete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &server_root).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        read_until_ready(&mut client);

        let mut create = Vec::new();
        put_cstr(
            &mut create,
            "CREATE TABLE wire_rows (id bigint PRIMARY KEY, value text NOT NULL)",
        );
        send_message(&mut client, b'Q', &create).unwrap();
        assert!(read_until_ready(&mut client)
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("CREATE TABLE")));
        let mut seed = Vec::new();
        put_cstr(
            &mut seed,
            "INSERT INTO wire_rows (id, value) VALUES (1, 'one'), (2, 'two')",
        );
        send_message(&mut client, b'Q', &seed).unwrap();
        assert!(read_until_ready(&mut client)
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 2")));

        let run_extended =
            |client: &mut TcpStream, statement: &str, portal: &str, sql: &str, values: &[&str]| {
                let mut parse = Vec::new();
                put_cstr(&mut parse, statement);
                put_cstr(&mut parse, sql);
                put_i16(&mut parse, 0);
                send_message(client, b'P', &parse).unwrap();
                let mut bind = Vec::new();
                put_cstr(&mut bind, portal);
                put_cstr(&mut bind, statement);
                put_i16(&mut bind, 0);
                put_i16(&mut bind, values.len() as i16);
                for value in values {
                    put_i32(&mut bind, value.len() as i32);
                    bind.extend_from_slice(value.as_bytes());
                }
                put_i16(&mut bind, 0);
                send_message(client, b'B', &bind).unwrap();
                let mut execute = Vec::new();
                put_cstr(&mut execute, portal);
                put_i32(&mut execute, 0);
                send_message(client, b'E', &execute).unwrap();
                send_message(client, b'S', &[]).unwrap();
                read_until_ready(client)
            };
        let update_sql = "UPDATE wire_rows SET value = $1 WHERE id = $2";
        let delete_sql = "DELETE FROM wire_rows WHERE id = $1";

        let mut begin = Vec::new();
        put_cstr(&mut begin, "BEGIN");
        send_message(&mut client, b'Q', &begin).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'T']);
        let updated = run_extended(
            &mut client,
            "rollback_update",
            "rollback_update_portal",
            update_sql,
            &["rolled back", "1"],
        );
        assert_eq!(updated.last().unwrap().1, [b'T']);
        assert!(updated
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let deleted = run_extended(
            &mut client,
            "rollback_delete",
            "rollback_delete_portal",
            delete_sql,
            &["2"],
        );
        assert_eq!(deleted.last().unwrap().1, [b'T']);
        assert!(deleted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));
        let mut rollback = Vec::new();
        put_cstr(&mut rollback, "ROLLBACK");
        send_message(&mut client, b'Q', &rollback).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'I']);

        let mut begin = Vec::new();
        put_cstr(&mut begin, "BEGIN");
        send_message(&mut client, b'Q', &begin).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'T']);
        let updated = run_extended(
            &mut client,
            "commit_update",
            "commit_update_portal",
            update_sql,
            &["committed", "1"],
        );
        assert_eq!(updated.last().unwrap().1, [b'T']);
        assert!(updated
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let deleted = run_extended(
            &mut client,
            "commit_delete",
            "commit_delete_portal",
            delete_sql,
            &["2"],
        );
        assert_eq!(deleted.last().unwrap().1, [b'T']);
        assert!(deleted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));
        let mut commit = Vec::new();
        put_cstr(&mut commit, "COMMIT");
        send_message(&mut client, b'Q', &commit).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'I']);
        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();

        let table = qdb_storage::open_table(&root, "wire_rows").unwrap();
        assert_eq!(table.columns[0], vec![Scalar::Long(1)]);
        assert_eq!(table.columns[1], vec![Scalar::Text("committed".into())]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn extended_query_savepoint_restores_update_delete_and_release_commits_changes() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-savepoint-crud-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &server_root).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        read_until_ready(&mut client);

        let mut create = Vec::new();
        put_cstr(
            &mut create,
            "CREATE TABLE savepoint_rows (id bigint PRIMARY KEY, value text NOT NULL)",
        );
        send_message(&mut client, b'Q', &create).unwrap();
        assert!(read_until_ready(&mut client)
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("CREATE TABLE")));
        let mut seed = Vec::new();
        put_cstr(
            &mut seed,
            "INSERT INTO savepoint_rows (id, value) VALUES (1, 'initial'), (2, 'two')",
        );
        send_message(&mut client, b'Q', &seed).unwrap();
        assert!(read_until_ready(&mut client)
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 2")));

        let run_query = |client: &mut TcpStream, query: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, query);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        let run_extended =
            |client: &mut TcpStream, statement: &str, portal: &str, sql: &str, values: &[&str]| {
                let mut parse = Vec::new();
                put_cstr(&mut parse, statement);
                put_cstr(&mut parse, sql);
                put_i16(&mut parse, 0);
                send_message(client, b'P', &parse).unwrap();
                let mut bind = Vec::new();
                put_cstr(&mut bind, portal);
                put_cstr(&mut bind, statement);
                put_i16(&mut bind, 0);
                put_i16(&mut bind, values.len() as i16);
                for value in values {
                    put_i32(&mut bind, value.len() as i32);
                    bind.extend_from_slice(value.as_bytes());
                }
                put_i16(&mut bind, 0);
                send_message(client, b'B', &bind).unwrap();
                let mut execute = Vec::new();
                put_cstr(&mut execute, portal);
                put_i32(&mut execute, 0);
                send_message(client, b'E', &execute).unwrap();
                send_message(client, b'S', &[]).unwrap();
                read_until_ready(client)
            };
        let check_command = |messages: &[(u8, Vec<u8>)], tag: &str| {
            assert_eq!(messages.last().unwrap().1, [b'T']);
            assert!(messages
                .iter()
                .any(|(kind, body)| *kind == b'C' && cstr(body) == Some(tag)));
        };

        check_command(&run_query(&mut client, "BEGIN"), "BEGIN");
        let updated = run_extended(
            &mut client,
            "outer_update",
            "outer_update_portal",
            "UPDATE savepoint_rows SET value = $1 WHERE id = $2",
            &["outer", "1"],
        );
        check_command(&updated, "UPDATE 1");
        check_command(
            &run_query(&mut client, "SAVEPOINT before_inner"),
            "SAVEPOINT",
        );
        let updated = run_extended(
            &mut client,
            "inner_update",
            "inner_update_portal",
            "UPDATE savepoint_rows SET value = $1 WHERE id = $2",
            &["inner", "1"],
        );
        check_command(&updated, "UPDATE 1");
        let deleted = run_extended(
            &mut client,
            "inner_delete",
            "inner_delete_portal",
            "DELETE FROM savepoint_rows WHERE id = $1",
            &["2"],
        );
        check_command(&deleted, "DELETE 1");
        check_command(
            &run_query(&mut client, "ROLLBACK TO SAVEPOINT before_inner"),
            "ROLLBACK",
        );

        let restored = run_extended(
            &mut client,
            "inspect_restored_update",
            "inspect_restored_update_portal",
            "SELECT value FROM savepoint_rows WHERE id = $1",
            &["1"],
        );
        assert_eq!(restored.last().unwrap().1, [b'T'], "{restored:?}");
        let row = restored.iter().find(|(kind, _)| *kind == b'D').unwrap();
        assert!(row.1.windows(5).any(|window| window == b"outer"), "{row:?}");
        let restored_delete = run_extended(
            &mut client,
            "inspect_restored_delete",
            "inspect_restored_delete_portal",
            "SELECT value FROM savepoint_rows WHERE id = $1",
            &["2"],
        );
        assert_eq!(restored_delete.last().unwrap().1, [b'T']);
        let row = restored_delete
            .iter()
            .find(|(kind, _)| *kind == b'D')
            .unwrap();
        assert!(row.1.windows(3).any(|window| window == b"two"), "{row:?}");

        check_command(
            &run_query(&mut client, "SAVEPOINT released_changes"),
            "SAVEPOINT",
        );
        let updated = run_extended(
            &mut client,
            "released_update",
            "released_update_portal",
            "UPDATE savepoint_rows SET value = $1 WHERE id = $2",
            &["released", "1"],
        );
        check_command(&updated, "UPDATE 1");
        let deleted = run_extended(
            &mut client,
            "released_delete",
            "released_delete_portal",
            "DELETE FROM savepoint_rows WHERE id = $1",
            &["2"],
        );
        check_command(&deleted, "DELETE 1");
        check_command(
            &run_query(&mut client, "RELEASE SAVEPOINT released_changes"),
            "RELEASE",
        );
        let committed = run_query(&mut client, "COMMIT");
        assert_eq!(committed.last().unwrap().1, [b'I']);
        assert!(committed
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));
        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();

        let table = qdb_storage::open_table(&root, "savepoint_rows").unwrap();
        assert_eq!(table.columns[0], vec![Scalar::Long(1)]);
        assert_eq!(table.columns[1], vec![Scalar::Text("released".into())]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn extended_query_nested_savepoints_rollback_and_commit_atomically() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-savepoint-unique-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &server_root).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        read_until_ready(&mut client);

        let mut create = Vec::new();
        put_cstr(
            &mut create,
            "CREATE TABLE savepoint_unique_rows (id bigint PRIMARY KEY, code bigint UNIQUE, value text NOT NULL)",
        );
        send_message(&mut client, b'Q', &create).unwrap();
        assert!(read_until_ready(&mut client)
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("CREATE TABLE")));
        let mut seed = Vec::new();
        put_cstr(
            &mut seed,
            "INSERT INTO savepoint_unique_rows VALUES (1, 10, 'first'), (2, 20, 'second'), (3, 30, 'third')",
        );
        send_message(&mut client, b'Q', &seed).unwrap();
        assert!(read_until_ready(&mut client)
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 3")));

        let run_query = |client: &mut TcpStream, query: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, query);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        for sql in [
            "CREATE TABLE savepoint_fk_parents (id bigint PRIMARY KEY)",
            "INSERT INTO savepoint_fk_parents VALUES (1)",
            "CREATE TABLE savepoint_fk_children (id bigint PRIMARY KEY, parent_id bigint NOT NULL, value text NOT NULL, CONSTRAINT savepoint_fk_children_parent_fk FOREIGN KEY (parent_id) REFERENCES savepoint_fk_parents(id) DEFERRABLE INITIALLY IMMEDIATE)",
            "INSERT INTO savepoint_fk_children VALUES (1, 1, 'committed')",
            "CREATE TABLE savepoint_deferred_fk_children (id bigint PRIMARY KEY, parent_id bigint NOT NULL, value text NOT NULL, CONSTRAINT savepoint_deferred_fk_children_parent_fk FOREIGN KEY (parent_id) REFERENCES savepoint_fk_parents(id) DEFERRABLE INITIALLY DEFERRED)",
            "CREATE TABLE savepoint_deferred_unique_rows (id bigint PRIMARY KEY, code bigint, CONSTRAINT savepoint_deferred_unique_rows_code_key UNIQUE (code) DEFERRABLE INITIALLY DEFERRED)",
        ] {
            let result = run_query(&mut client, sql);
            assert!(!result.iter().any(|(kind, _)| *kind == b'E'), "{sql}");
            assert_eq!(result.last().unwrap().1, [b'I']);
        }
        let run_extended =
            |client: &mut TcpStream, statement: &str, portal: &str, sql: &str, values: &[&str]| {
                let mut parse = Vec::new();
                put_cstr(&mut parse, statement);
                put_cstr(&mut parse, sql);
                put_i16(&mut parse, 0);
                send_message(client, b'P', &parse).unwrap();
                let mut bind = Vec::new();
                put_cstr(&mut bind, portal);
                put_cstr(&mut bind, statement);
                put_i16(&mut bind, 0);
                put_i16(&mut bind, values.len() as i16);
                for value in values {
                    put_i32(&mut bind, value.len() as i32);
                    bind.extend_from_slice(value.as_bytes());
                }
                put_i16(&mut bind, 0);
                send_message(client, b'B', &bind).unwrap();
                let mut execute = Vec::new();
                put_cstr(&mut execute, portal);
                put_i32(&mut execute, 0);
                send_message(client, b'E', &execute).unwrap();
                send_message(client, b'S', &[]).unwrap();
                read_until_ready(client)
            };

        let begun = run_query(&mut client, "BEGIN");
        assert_eq!(begun.last().unwrap().1, [b'T']);
        let updated = run_extended(
            &mut client,
            "prior_write",
            "prior_write_portal",
            "UPDATE savepoint_unique_rows SET value = $1 WHERE id = $2",
            &["kept", "1"],
        );
        assert_eq!(updated.last().unwrap().1, [b'T']);
        assert!(updated
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        assert!(run_query(&mut client, "SAVEPOINT outer_mark")
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("SAVEPOINT")));
        let updated_in_outer = run_extended(
            &mut client,
            "outer_write",
            "outer_write_portal",
            "UPDATE savepoint_unique_rows SET value = $1 WHERE id = $2",
            &["outer", "2"],
        );
        assert_eq!(updated_in_outer.last().unwrap().1, [b'T']);
        assert!(updated_in_outer
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let deleted_in_outer = run_extended(
            &mut client,
            "outer_delete",
            "outer_delete_portal",
            "DELETE FROM savepoint_unique_rows WHERE id = $1",
            &["3"],
        );
        assert_eq!(deleted_in_outer.last().unwrap().1, [b'T']);
        assert!(deleted_in_outer
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));
        assert!(run_query(&mut client, "SAVEPOINT inner_mark")
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("SAVEPOINT")));
        let updated_in_inner = run_extended(
            &mut client,
            "inner_write",
            "inner_write_portal",
            "UPDATE savepoint_unique_rows SET value = $1 WHERE id = $2",
            &["inner", "2"],
        );
        assert_eq!(updated_in_inner.last().unwrap().1, [b'T']);
        assert!(updated_in_inner
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let released_inner = run_query(&mut client, "RELEASE SAVEPOINT inner_mark");
        assert_eq!(released_inner.last().unwrap().1, [b'T']);
        assert!(released_inner
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("RELEASE")));

        let failed = run_extended(
            &mut client,
            "conflicting_write",
            "conflicting_write_portal",
            "UPDATE savepoint_unique_rows SET code = $1 WHERE id = $2",
            &["10", "2"],
        );
        assert_eq!(failed.last().unwrap().1, [b'E']);
        let error = failed
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| String::from_utf8_lossy(body).into_owned())
            .unwrap();
        assert!(error.contains("23505"), "{error}");

        let rolled_back_to = run_query(&mut client, "ROLLBACK TO SAVEPOINT outer_mark");
        assert_eq!(rolled_back_to.last().unwrap().1, [b'T']);
        assert!(rolled_back_to
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));
        let restored_update = run_extended(
            &mut client,
            "inspect_outer_rollback",
            "inspect_outer_rollback_portal",
            "SELECT value FROM savepoint_unique_rows WHERE id = $1",
            &["2"],
        );
        assert_eq!(restored_update.last().unwrap().1, [b'T']);
        let row = restored_update
            .iter()
            .find(|(kind, _)| *kind == b'D')
            .unwrap();
        assert!(
            row.1.windows(6).any(|window| window == b"second"),
            "{row:?}"
        );
        let restored_delete = run_extended(
            &mut client,
            "inspect_outer_delete_rollback",
            "inspect_outer_delete_rollback_portal",
            "SELECT value FROM savepoint_unique_rows WHERE id = $1",
            &["3"],
        );
        assert_eq!(restored_delete.last().unwrap().1, [b'T']);
        let row = restored_delete
            .iter()
            .find(|(kind, _)| *kind == b'D')
            .unwrap();
        assert!(row.1.windows(5).any(|window| window == b"third"), "{row:?}");
        let recovered = run_extended(
            &mut client,
            "recovered_write",
            "recovered_write_portal",
            "UPDATE savepoint_unique_rows SET value = $1 WHERE id = $2",
            &["recovered", "3"],
        );
        assert_eq!(recovered.last().unwrap().1, [b'T']);
        assert!(recovered
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let committed = run_query(&mut client, "COMMIT");
        assert_eq!(committed.last().unwrap().1, [b'I']);

        let begun = run_query(&mut client, "BEGIN");
        assert_eq!(begun.last().unwrap().1, [b'T']);
        let savepoint = run_query(&mut client, "SAVEPOINT tx_changes");
        assert!(savepoint
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("SAVEPOINT")));
        let updated = run_extended(
            &mut client,
            "transaction_update",
            "transaction_update_portal",
            "UPDATE savepoint_unique_rows SET value = $1 WHERE id = $2",
            &["transaction rollback", "1"],
        );
        assert_eq!(updated.last().unwrap().1, [b'T']);
        assert!(updated
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let nested = run_query(&mut client, "SAVEPOINT released_changes");
        assert!(nested
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("SAVEPOINT")));
        let deleted = run_extended(
            &mut client,
            "transaction_delete",
            "transaction_delete_portal",
            "DELETE FROM savepoint_unique_rows WHERE id = $1",
            &["2"],
        );
        assert_eq!(deleted.last().unwrap().1, [b'T']);
        assert!(deleted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));
        let release_nested = run_query(&mut client, "RELEASE SAVEPOINT released_changes");
        assert!(release_nested
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("RELEASE")));
        let release_outer = run_query(&mut client, "RELEASE SAVEPOINT tx_changes");
        assert!(release_outer
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("RELEASE")));
        let rolled_back = run_query(&mut client, "ROLLBACK");
        assert_eq!(rolled_back.last().unwrap().1, [b'I']);
        assert!(rolled_back
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));

        assert_eq!(run_query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(
            run_query(&mut client, "SAVEPOINT released_parent")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert_eq!(
            run_query(&mut client, "SAVEPOINT released_child")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let nested_update = run_extended(
            &mut client,
            "nested_release_update",
            "nested_release_update_portal",
            "UPDATE savepoint_unique_rows SET value = $1 WHERE id = $2",
            &["released parent", "1"],
        );
        assert_eq!(nested_update.last().unwrap().1, [b'T']);
        let released_parent = run_query(&mut client, "RELEASE SAVEPOINT released_parent");
        assert_eq!(released_parent.last().unwrap().1, [b'T']);
        assert!(released_parent
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("RELEASE")));
        let released_child_rollback =
            run_query(&mut client, "ROLLBACK TO SAVEPOINT released_child");
        assert_eq!(released_child_rollback.last().unwrap().1, [b'E']);
        let failed_savepoint_recovery = run_query(&mut client, "SELECT 1");
        assert_eq!(failed_savepoint_recovery.last().unwrap().1, [b'E']);
        assert!(failed_savepoint_recovery.iter().any(|(kind, body)| {
            *kind == b'E'
                && body
                    .windows(b"C25P02\0".len())
                    .any(|field| field == b"C25P02\0")
        }));
        assert_eq!(run_query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);

        assert_eq!(run_query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(
            run_query(&mut client, "SAVEPOINT repeated_mark")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let outer_duplicate_update = run_extended(
            &mut client,
            "duplicate_outer_update",
            "duplicate_outer_update_portal",
            "UPDATE savepoint_unique_rows SET value = $1 WHERE id = $2",
            &["outer duplicate", "1"],
        );
        assert_eq!(outer_duplicate_update.last().unwrap().1, [b'T']);
        assert_eq!(
            run_query(&mut client, "SAVEPOINT repeated_mark")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let inner_duplicate_update = run_extended(
            &mut client,
            "duplicate_inner_update",
            "duplicate_inner_update_portal",
            "UPDATE savepoint_unique_rows SET value = $1 WHERE id = $2",
            &["inner duplicate", "1"],
        );
        assert_eq!(inner_duplicate_update.last().unwrap().1, [b'T']);
        assert_eq!(
            run_query(&mut client, "RELEASE SAVEPOINT repeated_mark")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert_eq!(
            run_query(&mut client, "ROLLBACK TO SAVEPOINT repeated_mark")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let duplicate_name_outer_restored = run_extended(
            &mut client,
            "duplicate_name_outer_inspect",
            "duplicate_name_outer_inspect_portal",
            "SELECT value FROM savepoint_unique_rows WHERE id = $1",
            &["1"],
        );
        let restored_row = duplicate_name_outer_restored
            .iter()
            .find(|(kind, _)| *kind == b'D')
            .unwrap();
        assert!(restored_row
            .1
            .windows(b"kept".len())
            .any(|value| value == b"kept"));
        assert_eq!(run_query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);

        assert_eq!(run_query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(
            run_query(&mut client, "SAVEPOINT repeated_rollback")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let before_inner = run_extended(
            &mut client,
            "repeated_rollback_outer_update",
            "repeated_rollback_outer_update_portal",
            "UPDATE savepoint_unique_rows SET value = $1 WHERE id = $2",
            &["outer state", "1"],
        );
        assert_eq!(before_inner.last().unwrap().1, [b'T']);
        assert_eq!(
            run_query(&mut client, "SAVEPOINT repeated_rollback")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let after_inner = run_extended(
            &mut client,
            "repeated_rollback_inner_update",
            "repeated_rollback_inner_update_portal",
            "UPDATE savepoint_unique_rows SET value = $1 WHERE id = $2",
            &["inner state", "1"],
        );
        assert_eq!(after_inner.last().unwrap().1, [b'T']);
        for (iteration, expected_value) in ["outer state", "outer state"].into_iter().enumerate() {
            assert_eq!(
                run_query(&mut client, "ROLLBACK TO SAVEPOINT repeated_rollback")
                    .last()
                    .unwrap()
                    .1,
                [b'T']
            );
            let inspect_name = format!("repeated_rollback_inspect_{iteration}");
            let inspect_portal = format!("{inspect_name}_portal");
            let inspect = run_extended(
                &mut client,
                &inspect_name,
                &inspect_portal,
                "SELECT value FROM savepoint_unique_rows WHERE id = $1",
                &["1"],
            );
            let row = inspect.iter().find(|(kind, _)| *kind == b'D').unwrap();
            assert!(row
                .1
                .windows(expected_value.len())
                .any(|value| value == expected_value.as_bytes()));
            let update_name = format!("repeated_rollback_inner_update_again_{iteration}");
            let update_portal = format!("{update_name}_portal");
            let another_inner_update = run_extended(
                &mut client,
                &update_name,
                &update_portal,
                "UPDATE savepoint_unique_rows SET value = $1 WHERE id = $2",
                &["inner state again", "1"],
            );
            assert_eq!(another_inner_update.last().unwrap().1, [b'T']);
        }
        assert_eq!(run_query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);

        assert_eq!(run_query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let inspect_savepoint_value =
            |client: &mut TcpStream, suffix: &str, expected_value: &str| {
                let statement = format!("three_repeated_savepoints_inspect_{suffix}");
                let portal = format!("{statement}_portal");
                let result = run_extended(
                    client,
                    &statement,
                    &portal,
                    "SELECT value FROM savepoint_unique_rows WHERE id = $1",
                    &["1"],
                );
                let row = result.iter().find(|(kind, _)| *kind == b'D').unwrap();
                assert!(row
                    .1
                    .windows(expected_value.len())
                    .any(|value| value == expected_value.as_bytes()));
            };
        let update_savepoint_value = |client: &mut TcpStream, suffix: &str, value: &str| {
            let statement = format!("three_repeated_savepoints_update_{suffix}");
            let portal = format!("{statement}_portal");
            let result = run_extended(
                client,
                &statement,
                &portal,
                "UPDATE savepoint_unique_rows SET value = $1 WHERE id = $2",
                &[value, "1"],
            );
            assert_eq!(result.last().unwrap().1, [b'T']);
        };
        for value in ["savepoint A", "savepoint B", "savepoint C"] {
            assert_eq!(
                run_query(&mut client, "SAVEPOINT three_repeated")
                    .last()
                    .unwrap()
                    .1,
                [b'T']
            );
            update_savepoint_value(&mut client, value, value);
        }
        assert_eq!(
            run_query(&mut client, "SAVEPOINT discarded_after_C")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        update_savepoint_value(&mut client, "after_C", "after C");
        assert_eq!(
            run_query(&mut client, "ROLLBACK TO SAVEPOINT three_repeated")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        inspect_savepoint_value(&mut client, "C_rollback", "savepoint B");
        update_savepoint_value(
            &mut client,
            "after_first_C_rollback",
            "after first rollback",
        );
        assert_eq!(
            run_query(&mut client, "ROLLBACK TO SAVEPOINT three_repeated")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        inspect_savepoint_value(&mut client, "C_second_rollback", "savepoint B");
        assert_eq!(
            run_query(&mut client, "RELEASE SAVEPOINT three_repeated")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert_eq!(
            run_query(&mut client, "ROLLBACK TO SAVEPOINT three_repeated")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        inspect_savepoint_value(&mut client, "B_rollback", "savepoint A");
        assert_eq!(
            run_query(&mut client, "RELEASE SAVEPOINT three_repeated")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert_eq!(
            run_query(&mut client, "ROLLBACK TO SAVEPOINT three_repeated")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        inspect_savepoint_value(&mut client, "A_rollback", "kept");
        let discarded_descendant = run_query(&mut client, "RELEASE SAVEPOINT discarded_after_C");
        assert_eq!(discarded_descendant.last().unwrap().1, [b'E']);
        assert_eq!(run_query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);

        assert_eq!(run_query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        for value in ["failure_outer", "failure_middle", "failure_inner"] {
            assert_eq!(
                run_query(&mut client, "SAVEPOINT repeated_failure")
                    .last()
                    .unwrap()
                    .1,
                [b'T']
            );
            let update = run_query(
                &mut client,
                &format!("UPDATE savepoint_unique_rows SET value = '{value}' WHERE id = 1"),
            );
            assert_eq!(update.last().unwrap().1, [b'T']);
        }
        assert_eq!(
            run_query(&mut client, "RELEASE SAVEPOINT repeated_failure")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        for iteration in 0..2 {
            let failed_update = run_query(
                &mut client,
                "UPDATE savepoint_unique_rows SET code = 20 WHERE id = 1",
            );
            assert_eq!(failed_update.last().unwrap().1, [b'E']);
            let error = failed_update
                .iter()
                .find(|(kind, _)| *kind == b'E')
                .unwrap();
            assert!(error
                .1
                .windows(b"C23505\0".len())
                .any(|field| field == b"C23505\0"));
            assert_eq!(
                run_query(&mut client, "ROLLBACK TO SAVEPOINT repeated_failure")
                    .last()
                    .unwrap()
                    .1,
                [b'T']
            );
            let inspect = run_query(
                &mut client,
                "SELECT value FROM savepoint_unique_rows WHERE id = 1",
            );
            let row = inspect.iter().find(|(kind, _)| *kind == b'D').unwrap();
            assert!(row
                .1
                .windows(b"failure_outer".len())
                .any(|value| value == b"failure_outer"));
            if iteration == 0 {
                let syntax_error = run_query(
                    &mut client,
                    "SELEC value FROM savepoint_unique_rows WHERE id = 1",
                );
                assert_eq!(syntax_error.last().unwrap().1, [b'E']);
                let error = syntax_error.iter().find(|(kind, _)| *kind == b'E').unwrap();
                assert!(error
                    .1
                    .windows(b"C00000\0".len())
                    .any(|field| field == b"C00000\0"));
                assert_eq!(
                    run_query(&mut client, "ROLLBACK TO SAVEPOINT repeated_failure")
                        .last()
                        .unwrap()
                        .1,
                    [b'T']
                );
                let inspect_again = run_query(
                    &mut client,
                    "SELECT value FROM savepoint_unique_rows WHERE id = 1",
                );
                let row = inspect_again
                    .iter()
                    .find(|(kind, _)| *kind == b'D')
                    .unwrap();
                assert!(row
                    .1
                    .windows(b"failure_outer".len())
                    .any(|value| value == b"failure_outer"));
                let not_null_error = run_query(
                    &mut client,
                    "UPDATE savepoint_unique_rows SET value = NULL WHERE id = 1",
                );
                assert_eq!(not_null_error.last().unwrap().1, [b'E']);
                let error = not_null_error
                    .iter()
                    .find(|(kind, _)| *kind == b'E')
                    .unwrap();
                assert!(error
                    .1
                    .windows(b"C23502\0".len())
                    .any(|field| field == b"C23502\0"));
                assert_eq!(
                    run_query(&mut client, "ROLLBACK TO SAVEPOINT repeated_failure")
                        .last()
                        .unwrap()
                        .1,
                    [b'T']
                );
                let inspect_after_not_null = run_query(
                    &mut client,
                    "SELECT value FROM savepoint_unique_rows WHERE id = 1",
                );
                let row = inspect_after_not_null
                    .iter()
                    .find(|(kind, _)| *kind == b'D')
                    .unwrap();
                assert!(row
                    .1
                    .windows(b"failure_outer".len())
                    .any(|value| value == b"failure_outer"));
            }
        }
        assert_eq!(
            run_query(&mut client, "RELEASE SAVEPOINT repeated_failure")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert_eq!(
            run_query(&mut client, "ROLLBACK TO SAVEPOINT repeated_failure")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let initial_value_restored = run_query(
            &mut client,
            "SELECT value FROM savepoint_unique_rows WHERE id = 1",
        );
        let row = initial_value_restored
            .iter()
            .find(|(kind, _)| *kind == b'D')
            .unwrap();
        assert!(row.1.windows(b"kept".len()).any(|value| value == b"kept"));
        assert_eq!(run_query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);

        let check_fk_command = |messages: &[(u8, Vec<u8>)], tag: &str| {
            assert_eq!(messages.last().unwrap().1, [b'T']);
            assert!(messages
                .iter()
                .any(|(kind, body)| *kind == b'C' && cstr(body) == Some(tag)));
        };
        check_fk_command(&run_query(&mut client, "BEGIN"), "BEGIN");
        check_fk_command(
            &run_query(&mut client, "SAVEPOINT repeated_fk"),
            "SAVEPOINT",
        );
        let updated_fk_outer = run_extended(
            &mut client,
            "repeated_fk_outer_update",
            "repeated_fk_outer_update_portal",
            "UPDATE savepoint_fk_children SET value = $1 WHERE id = $2",
            &["outer fk", "1"],
        );
        check_fk_command(&updated_fk_outer, "UPDATE 1");
        check_fk_command(
            &run_query(&mut client, "SAVEPOINT repeated_fk"),
            "SAVEPOINT",
        );
        let updated_fk_inner = run_extended(
            &mut client,
            "repeated_fk_inner_update",
            "repeated_fk_inner_update_portal",
            "UPDATE savepoint_fk_children SET value = $1 WHERE id = $2",
            &["inner fk", "1"],
        );
        check_fk_command(&updated_fk_inner, "UPDATE 1");
        check_fk_command(
            &run_query(&mut client, "RELEASE SAVEPOINT repeated_fk"),
            "RELEASE",
        );
        let invalid_fk = run_query(
            &mut client,
            "INSERT INTO savepoint_fk_children VALUES (2, 999, 'invalid')",
        );
        assert_eq!(invalid_fk.last().unwrap().1, [b'E']);
        let error = invalid_fk.iter().find(|(kind, _)| *kind == b'E').unwrap();
        assert!(error
            .1
            .windows(b"C23503\0".len())
            .any(|field| field == b"C23503\0"));
        assert_eq!(
            run_query(&mut client, "ROLLBACK TO SAVEPOINT repeated_fk")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let recovered_fk_row = run_query(
            &mut client,
            "SELECT value FROM savepoint_fk_children WHERE id = 1",
        );
        let row = recovered_fk_row
            .iter()
            .find(|(kind, _)| *kind == b'D')
            .unwrap();
        assert!(row
            .1
            .windows(b"committed".len())
            .any(|value| value == b"committed"));
        let valid_fk_insert = run_query(
            &mut client,
            "INSERT INTO savepoint_fk_children VALUES (2, 1, 'recovered')",
        );
        assert_eq!(valid_fk_insert.last().unwrap().1, [b'T']);
        assert_eq!(run_query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        check_fk_command(&run_query(&mut client, "BEGIN"), "BEGIN");
        check_fk_command(
            &run_query(&mut client, "SAVEPOINT repeated_deferred_fk"),
            "SAVEPOINT",
        );
        let deferred_invalid = run_query(
            &mut client,
            "INSERT INTO savepoint_deferred_fk_children VALUES (1, 999, 'deferred')",
        );
        check_fk_command(&deferred_invalid, "INSERT 0 1");
        check_fk_command(
            &run_query(&mut client, "SAVEPOINT repeated_deferred_fk"),
            "SAVEPOINT",
        );
        let changed_deferred_row = run_query(
            &mut client,
            "UPDATE savepoint_deferred_fk_children SET value = 'inner' WHERE id = 1",
        );
        check_fk_command(&changed_deferred_row, "UPDATE 1");
        let failed_deferred_check = run_query(
            &mut client,
            "SET CONSTRAINTS savepoint_deferred_fk_children_parent_fk IMMEDIATE",
        );
        assert_eq!(failed_deferred_check.last().unwrap().1, [b'E']);
        let error = failed_deferred_check
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23503\0".len())
            .any(|field| field == b"C23503\0"));
        assert_eq!(
            run_query(&mut client, "ROLLBACK TO SAVEPOINT repeated_deferred_fk")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let restored_deferred_row = run_query(
            &mut client,
            "SELECT value FROM savepoint_deferred_fk_children WHERE id = 1",
        );
        let row = restored_deferred_row
            .iter()
            .find(|(kind, _)| *kind == b'D')
            .unwrap();
        assert!(row
            .1
            .windows(b"deferred".len())
            .any(|value| value == b"deferred"));
        let deferred_mode_restored = run_query(
            &mut client,
            "INSERT INTO savepoint_deferred_fk_children VALUES (2, 998, 'also deferred')",
        );
        check_fk_command(&deferred_mode_restored, "INSERT 0 1");
        let failed_deferred_check_again = run_query(
            &mut client,
            "SET CONSTRAINTS savepoint_deferred_fk_children_parent_fk IMMEDIATE",
        );
        assert_eq!(failed_deferred_check_again.last().unwrap().1, [b'E']);
        let error = failed_deferred_check_again
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23503\0".len())
            .any(|field| field == b"C23503\0"));
        assert_eq!(
            run_query(&mut client, "ROLLBACK TO SAVEPOINT repeated_deferred_fk")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        // The second rollback keeps the target savepoint, drops its later row,
        // and restores deferred timing again; the same key can be inserted anew.
        let deferred_mode_restored_again = run_query(
            &mut client,
            "INSERT INTO savepoint_deferred_fk_children VALUES (2, 997, 'deferred again')",
        );
        check_fk_command(&deferred_mode_restored_again, "INSERT 0 1");
        let repair_deferred_rows = run_query(
            &mut client,
            "UPDATE savepoint_deferred_fk_children SET parent_id = 1 WHERE id IN (1, 2)",
        );
        check_fk_command(&repair_deferred_rows, "UPDATE 2");
        let successful_deferred_check = run_query(
            &mut client,
            "SET CONSTRAINTS savepoint_deferred_fk_children_parent_fk IMMEDIATE",
        );
        check_fk_command(&successful_deferred_check, "SET CONSTRAINTS");
        check_fk_command(
            &run_query(&mut client, "RELEASE SAVEPOINT repeated_deferred_fk"),
            "RELEASE",
        );
        check_fk_command(
            &run_query(&mut client, "RELEASE SAVEPOINT repeated_deferred_fk"),
            "RELEASE",
        );
        assert_eq!(run_query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        check_fk_command(&run_query(&mut client, "BEGIN"), "BEGIN");
        check_fk_command(
            &run_query(&mut client, "SAVEPOINT repeated_commit_fk"),
            "SAVEPOINT",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (3, 999, 'invalid commit')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(&mut client, "SAVEPOINT repeated_commit_fk"),
            "SAVEPOINT",
        );
        let failed_deferred_commit = run_query(&mut client, "COMMIT");
        assert_eq!(failed_deferred_commit.last().unwrap().1, [b'I']);
        let error = failed_deferred_commit
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23503\0".len())
            .any(|field| field == b"C23503\0"));

        // A failed deferred COMMIT ends the transaction and publishes no row;
        // reusing id 3 in a new transaction also verifies session recovery.
        check_fk_command(&run_query(&mut client, "BEGIN"), "BEGIN");
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (3, 1, 'recovered commit')",
            ),
            "INSERT 0 1",
        );
        let recovered_commit = run_query(&mut client, "COMMIT");
        assert_eq!(recovered_commit.last().unwrap().1, [b'I']);
        assert!(recovered_commit
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));

        check_fk_command(&run_query(&mut client, "BEGIN"), "BEGIN");
        check_fk_command(
            &run_query(&mut client, "SAVEPOINT repeated_commit_unique"),
            "SAVEPOINT",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (1, 77), (2, 77)",
            ),
            "INSERT 0 2",
        );
        check_fk_command(
            &run_query(&mut client, "SAVEPOINT repeated_commit_unique"),
            "SAVEPOINT",
        );
        let failed_deferred_unique_commit = run_query(&mut client, "COMMIT");
        assert_eq!(failed_deferred_unique_commit.last().unwrap().1, [b'I']);
        let error = failed_deferred_unique_commit
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));

        // The rejected duplicate batch was not published; reuse both IDs and
        // confirm distinct keys on the same connection.
        check_fk_command(&run_query(&mut client, "BEGIN"), "BEGIN");
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (1, 77), (2, 78)",
            ),
            "INSERT 0 2",
        );
        let unique_recovery_commit = run_query(&mut client, "COMMIT");
        assert_eq!(unique_recovery_commit.last().unwrap().1, [b'I']);
        assert!(unique_recovery_commit
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));

        check_fk_command(&run_query(&mut client, "BEGIN"), "BEGIN");
        check_fk_command(
            &run_query(&mut client, "SAVEPOINT mixed_deferred_commit"),
            "SAVEPOINT",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "UPDATE savepoint_deferred_fk_children SET value = 'unpublished update' WHERE id = 1",
            ),
            "UPDATE 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "DELETE FROM savepoint_deferred_unique_rows WHERE id = 2",
            ),
            "DELETE 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (4, 999, 'mixed invalid')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (3, 77)",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(&mut client, "SAVEPOINT mixed_deferred_commit"),
            "SAVEPOINT",
        );
        let failed_mixed_deferred_commit = run_query(&mut client, "COMMIT");
        assert_eq!(failed_mixed_deferred_commit.last().unwrap().1, [b'I']);
        let error = failed_mixed_deferred_commit
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(
            error
                .1
                .windows(b"C23503\0".len())
                .any(|field| field == b"C23503\0")
                || error
                    .1
                    .windows(b"C23505\0".len())
                    .any(|field| field == b"C23505\0"),
            "{error:?}"
        );

        // Both tables recover together: reuse both failed IDs and commit valid
        // rows in one new transaction on the same connection.
        check_fk_command(&run_query(&mut client, "BEGIN"), "BEGIN");
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (4, 1, 'mixed recovered')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (3, 79)",
            ),
            "INSERT 0 1",
        );
        let mixed_recovery_commit = run_query(&mut client, "COMMIT");
        assert_eq!(mixed_recovery_commit.last().unwrap().1, [b'I']);
        assert!(mixed_recovery_commit
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));

        check_fk_command(
            &run_query(&mut client, "BEGIN ISOLATION LEVEL REPEATABLE READ"),
            "BEGIN",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (5, 999, 'chain invalid')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (4, 77)",
            ),
            "INSERT 0 1",
        );
        let failed_chained_commit = run_query(&mut client, "COMMIT AND CHAIN");
        let error = failed_chained_commit
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(
            error
                .1
                .windows(b"C23503\0".len())
                .any(|field| field == b"C23503\0")
                || error
                    .1
                    .windows(b"C23505\0".len())
                    .any(|field| field == b"C23505\0")
        );
        assert_eq!(failed_chained_commit.last().unwrap().1, [b'T']);
        let chained_isolation = run_query(&mut client, "SHOW transaction_isolation");
        assert_eq!(chained_isolation.last().unwrap().1, [b'T']);
        assert!(chained_isolation.iter().any(|(kind, body)| *kind == b'D'
            && body
                .windows(b"repeatable read".len())
                .any(|v| v == b"repeatable read")));
        assert_eq!(run_query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);

        check_fk_command(&run_query(&mut client, "BEGIN"), "BEGIN");
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (5, 1, 'chain recovered')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (4, 80)",
            ),
            "INSERT 0 1",
        );
        let chain_recovery_commit = run_query(&mut client, "COMMIT");
        assert_eq!(chain_recovery_commit.last().unwrap().1, [b'I']);
        assert!(chain_recovery_commit
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));

        check_fk_command(
            &run_query(&mut client, "BEGIN ISOLATION LEVEL SERIALIZABLE"),
            "BEGIN",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (6, 999, 'rollback chain discarded')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (5, 77)",
            ),
            "INSERT 0 1",
        );
        let rolled_back_and_chained = run_query(&mut client, "ROLLBACK WORK AND CHAIN");
        assert_eq!(rolled_back_and_chained.last().unwrap().1, [b'T']);
        assert!(rolled_back_and_chained
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));
        let rollback_chain_isolation = run_query(&mut client, "SHOW transaction_isolation");
        assert_eq!(rollback_chain_isolation.last().unwrap().1, [b'T']);
        assert!(rollback_chain_isolation
            .iter()
            .any(|(kind, body)| *kind == b'D'
                && body
                    .windows(b"serializable".len())
                    .any(|v| v == b"serializable")));

        // The successor starts with the constraints' initial deferred mode:
        // both violations can be recreated, repaired, and committed.
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (6, 999, 'rollback chain recovered')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (5, 77)",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(&mut client, "INSERT INTO savepoint_fk_parents VALUES (999)"),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "UPDATE savepoint_deferred_unique_rows SET code = 81 WHERE id = 5",
            ),
            "UPDATE 1",
        );
        let rollback_chain_recovery_commit = run_query(&mut client, "COMMIT");
        assert_eq!(rollback_chain_recovery_commit.last().unwrap().1, [b'I']);
        assert!(rollback_chain_recovery_commit
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));

        check_fk_command(
            &run_query(&mut client, "BEGIN ISOLATION LEVEL SERIALIZABLE"),
            "BEGIN",
        );
        check_fk_command(
            &run_query(&mut client, "SET CONSTRAINTS ALL IMMEDIATE"),
            "SET CONSTRAINTS",
        );
        let reset_mode_chain = run_query(&mut client, "ROLLBACK AND CHAIN");
        assert_eq!(reset_mode_chain.last().unwrap().1, [b'T']);
        assert!(reset_mode_chain
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));
        let reset_mode_isolation = run_query(&mut client, "SHOW transaction_isolation");
        assert_eq!(reset_mode_isolation.last().unwrap().1, [b'T']);
        assert!(reset_mode_isolation.iter().any(|(kind, body)| *kind == b'D'
            && body
                .windows(b"serializable".len())
                .any(|v| v == b"serializable")));

        // The successor restores each constraint's initial deferred mode
        // instead of inheriting ALL IMMEDIATE from the rolled-back transaction.
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (7, 1000, 'mode chain recovered')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (6, 77)",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_parents VALUES (1000)",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "UPDATE savepoint_deferred_unique_rows SET code = 82 WHERE id = 6",
            ),
            "UPDATE 1",
        );
        let reset_mode_recovery_commit = run_query(&mut client, "COMMIT");
        assert_eq!(reset_mode_recovery_commit.last().unwrap().1, [b'I']);
        assert!(reset_mode_recovery_commit
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));

        check_fk_command(
            &run_query(&mut client, "BEGIN ISOLATION LEVEL SERIALIZABLE"),
            "BEGIN",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "SET CONSTRAINTS savepoint_deferred_fk_children_parent_fk IMMEDIATE",
            ),
            "SET CONSTRAINTS",
        );
        // The named FK is immediate, while the unrelated UNIQUE remains deferred.
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (7, 77)",
            ),
            "INSERT 0 1",
        );
        let named_mode_chain = run_query(&mut client, "ROLLBACK AND CHAIN");
        assert_eq!(named_mode_chain.last().unwrap().1, [b'T']);
        assert!(named_mode_chain
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));
        let named_mode_isolation = run_query(&mut client, "SHOW transaction_isolation");
        assert_eq!(named_mode_isolation.last().unwrap().1, [b'T']);
        assert!(named_mode_isolation.iter().any(|(kind, body)| *kind == b'D'
            && body
                .windows(b"serializable".len())
                .any(|v| v == b"serializable")));

        // ROLLBACK AND CHAIN restores the named FK to initially deferred and
        // leaves the separate UNIQUE initially deferred as well.
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (8, 1001, 'named mode recovered')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (7, 77)",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_parents VALUES (1001)",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "UPDATE savepoint_deferred_unique_rows SET code = 83 WHERE id = 7",
            ),
            "UPDATE 1",
        );
        let named_mode_recovery_commit = run_query(&mut client, "COMMIT");
        assert_eq!(named_mode_recovery_commit.last().unwrap().1, [b'I']);
        assert!(named_mode_recovery_commit
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));

        check_fk_command(
            &run_query(&mut client, "BEGIN ISOLATION LEVEL SERIALIZABLE"),
            "BEGIN",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "SET CONSTRAINTS savepoint_fk_children_parent_fk DEFERRED",
            ),
            "SET CONSTRAINTS",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_children VALUES (3, 1002, 'deferred before chain')",
            ),
            "INSERT 0 1",
        );
        let initially_immediate_chain = run_query(&mut client, "ROLLBACK AND CHAIN");
        assert_eq!(initially_immediate_chain.last().unwrap().1, [b'T']);
        assert!(initially_immediate_chain
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));
        let initially_immediate_isolation = run_query(&mut client, "SHOW transaction_isolation");
        assert_eq!(initially_immediate_isolation.last().unwrap().1, [b'T']);
        assert!(initially_immediate_isolation
            .iter()
            .any(|(kind, body)| *kind == b'D'
                && body
                    .windows(b"serializable".len())
                    .any(|v| v == b"serializable")));

        check_fk_command(
            &run_query(&mut client, "SAVEPOINT immediate_mode"),
            "SAVEPOINT",
        );
        let immediate_fk_violation = run_query(
            &mut client,
            "INSERT INTO savepoint_fk_children VALUES (3, 1002, 'must fail after chain')",
        );
        let error = immediate_fk_violation
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23503\0".len())
            .any(|field| field == b"C23503\0"));
        assert_eq!(immediate_fk_violation.last().unwrap().1, [b'E']);
        check_fk_command(
            &run_query(&mut client, "ROLLBACK TO SAVEPOINT immediate_mode"),
            "ROLLBACK",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_children VALUES (3, 1, 'immediate restored')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (9, 1002, 'deferred mode preserved')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_parents VALUES (1002)",
            ),
            "INSERT 0 1",
        );
        let initially_immediate_recovery_commit = run_query(&mut client, "COMMIT");
        assert_eq!(
            initially_immediate_recovery_commit.last().unwrap().1,
            [b'I']
        );
        assert!(initially_immediate_recovery_commit
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));

        check_fk_command(
            &run_query(&mut client, "BEGIN ISOLATION LEVEL SERIALIZABLE"),
            "BEGIN",
        );
        check_fk_command(
            &run_query(&mut client, "SET CONSTRAINTS ALL DEFERRED"),
            "SET CONSTRAINTS",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_children VALUES (4, 1003, 'all deferred before chain')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (8, 77)",
            ),
            "INSERT 0 1",
        );
        let all_deferred_chain = run_query(&mut client, "ROLLBACK AND CHAIN");
        assert_eq!(all_deferred_chain.last().unwrap().1, [b'T']);
        assert!(all_deferred_chain
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));
        let all_deferred_isolation = run_query(&mut client, "SHOW transaction_isolation");
        assert_eq!(all_deferred_isolation.last().unwrap().1, [b'T']);
        assert!(all_deferred_isolation
            .iter()
            .any(|(kind, body)| *kind == b'D'
                && body
                    .windows(b"serializable".len())
                    .any(|v| v == b"serializable")));

        check_fk_command(&run_query(&mut client, "SAVEPOINT all_mode"), "SAVEPOINT");
        let all_reset_fk_violation = run_query(
            &mut client,
            "INSERT INTO savepoint_fk_children VALUES (4, 1003, 'all reset immediate')",
        );
        let error = all_reset_fk_violation
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23503\0".len())
            .any(|field| field == b"C23503\0"));
        assert_eq!(all_reset_fk_violation.last().unwrap().1, [b'E']);
        check_fk_command(
            &run_query(&mut client, "ROLLBACK TO SAVEPOINT all_mode"),
            "ROLLBACK",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_children VALUES (4, 1, 'all deferred reset')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (10, 1003, 'all deferred fk reset')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (9, 77)",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_parents VALUES (1003)",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "UPDATE savepoint_deferred_unique_rows SET code = 84 WHERE id = 9",
            ),
            "UPDATE 1",
        );
        let all_deferred_recovery_commit = run_query(&mut client, "COMMIT");
        assert_eq!(all_deferred_recovery_commit.last().unwrap().1, [b'I']);
        assert!(all_deferred_recovery_commit
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));

        check_fk_command(
            &run_query(&mut client, "BEGIN ISOLATION LEVEL SERIALIZABLE"),
            "BEGIN",
        );
        check_fk_command(
            &run_query(&mut client, "SET CONSTRAINTS ALL DEFERRED"),
            "SET CONSTRAINTS",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_children VALUES (5, 1004, 'failed chain immediate fk')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (11, 1004, 'failed chain deferred fk')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (10, 77)",
            ),
            "INSERT 0 1",
        );
        let failed_all_deferred_chain = run_query(&mut client, "COMMIT AND CHAIN");
        let error = failed_all_deferred_chain
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(
            error
                .1
                .windows(b"C23503\0".len())
                .any(|field| field == b"C23503\0")
                || error
                    .1
                    .windows(b"C23505\0".len())
                    .any(|field| field == b"C23505\0")
        );
        assert_eq!(failed_all_deferred_chain.last().unwrap().1, [b'T']);
        let failed_all_deferred_isolation = run_query(&mut client, "SHOW transaction_isolation");
        assert_eq!(failed_all_deferred_isolation.last().unwrap().1, [b'T']);
        assert!(failed_all_deferred_isolation
            .iter()
            .any(|(kind, body)| *kind == b'D'
                && body
                    .windows(b"serializable".len())
                    .any(|v| v == b"serializable")));

        check_fk_command(
            &run_query(&mut client, "SAVEPOINT failed_chain_mode"),
            "SAVEPOINT",
        );
        let failed_chain_immediate_fk = run_query(
            &mut client,
            "INSERT INTO savepoint_fk_children VALUES (5, 1004, 'must fail after failed chain')",
        );
        let error = failed_chain_immediate_fk
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23503\0".len())
            .any(|field| field == b"C23503\0"));
        assert_eq!(failed_chain_immediate_fk.last().unwrap().1, [b'E']);
        check_fk_command(
            &run_query(&mut client, "ROLLBACK TO SAVEPOINT failed_chain_mode"),
            "ROLLBACK",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_children VALUES (5, 1, 'failed chain immediate restored')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (11, 1004, 'failed chain deferred restored')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (10, 77)",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_parents VALUES (1004)",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "UPDATE savepoint_deferred_unique_rows SET code = 85 WHERE id = 10",
            ),
            "UPDATE 1",
        );
        let failed_all_deferred_recovery_commit = run_query(&mut client, "COMMIT");
        assert_eq!(
            failed_all_deferred_recovery_commit.last().unwrap().1,
            [b'I']
        );
        assert!(failed_all_deferred_recovery_commit
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));

        check_fk_command(
            &run_query(&mut client, "BEGIN ISOLATION LEVEL SERIALIZABLE"),
            "BEGIN",
        );
        check_fk_command(
            &run_query(&mut client, "SET CONSTRAINTS ALL IMMEDIATE"),
            "SET CONSTRAINTS",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_children VALUES (6, 1, 'successful chain committed')",
            ),
            "INSERT 0 1",
        );
        let successful_mode_chain = run_query(&mut client, "COMMIT AND CHAIN");
        assert_eq!(successful_mode_chain.last().unwrap().1, [b'T']);
        assert!(successful_mode_chain
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));
        let successful_chain_isolation = run_query(&mut client, "SHOW transaction_isolation");
        assert_eq!(successful_chain_isolation.last().unwrap().1, [b'T']);
        assert!(successful_chain_isolation
            .iter()
            .any(|(kind, body)| *kind == b'D'
                && body
                    .windows(b"serializable".len())
                    .any(|v| v == b"serializable")));

        check_fk_command(
            &run_query(&mut client, "SAVEPOINT successful_chain_mode"),
            "SAVEPOINT",
        );
        let successful_chain_immediate_fk = run_query(
            &mut client,
            "INSERT INTO savepoint_fk_children VALUES (7, 1005, 'must fail after successful chain')",
        );
        let error = successful_chain_immediate_fk
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23503\0".len())
            .any(|field| field == b"C23503\0"));
        assert_eq!(successful_chain_immediate_fk.last().unwrap().1, [b'E']);
        check_fk_command(
            &run_query(&mut client, "ROLLBACK TO SAVEPOINT successful_chain_mode"),
            "ROLLBACK",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (12, 1005, 'successful chain deferred fk')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (11, 77)",
            ),
            "INSERT 0 1",
        );
        let rolled_back_and_chained_successor = run_query(&mut client, "ROLLBACK AND CHAIN");
        assert_eq!(rolled_back_and_chained_successor.last().unwrap().1, [b'T']);
        assert!(rolled_back_and_chained_successor
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));
        let empty_rollback_chain = run_query(&mut client, "ROLLBACK AND CHAIN");
        assert_eq!(empty_rollback_chain.last().unwrap().1, [b'T']);
        assert!(empty_rollback_chain
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));
        let rollback_chain_successor_isolation =
            run_query(&mut client, "SHOW transaction_isolation");
        assert_eq!(rollback_chain_successor_isolation.last().unwrap().1, [b'T']);
        assert!(rollback_chain_successor_isolation
            .iter()
            .any(|(kind, body)| *kind == b'D'
                && body
                    .windows(b"serializable".len())
                    .any(|v| v == b"serializable")));
        check_fk_command(
            &run_query(&mut client, "SAVEPOINT rollback_chain_mode"),
            "SAVEPOINT",
        );
        let rollback_chain_immediate_fk = run_query(
            &mut client,
            "INSERT INTO savepoint_fk_children VALUES (7, 1005, 'must fail after rollback chain')",
        );
        let error = rollback_chain_immediate_fk
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23503\0".len())
            .any(|field| field == b"C23503\0"));
        assert_eq!(rollback_chain_immediate_fk.last().unwrap().1, [b'E']);
        check_fk_command(
            &run_query(&mut client, "ROLLBACK TO SAVEPOINT rollback_chain_mode"),
            "ROLLBACK",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_children VALUES (8, 1, 'rollback chain successor committed')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_fk_children VALUES (12, 1006, 'rollback chain successor deferred fk')",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_deferred_unique_rows VALUES (11, 77)",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "INSERT INTO savepoint_fk_parents VALUES (1006)",
            ),
            "INSERT 0 1",
        );
        check_fk_command(
            &run_query(
                &mut client,
                "UPDATE savepoint_deferred_unique_rows SET code = 87 WHERE id = 11",
            ),
            "UPDATE 1",
        );
        let rollback_chain_successor_commit = run_query(&mut client, "COMMIT");
        assert_eq!(rollback_chain_successor_commit.last().unwrap().1, [b'I']);
        assert!(rollback_chain_successor_commit
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));
        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();

        let table = qdb_storage::open_table(&root, "savepoint_unique_rows").unwrap();
        assert_eq!(
            table.columns[0],
            vec![Scalar::Long(1), Scalar::Long(2), Scalar::Long(3)]
        );
        assert_eq!(
            table.columns[1],
            vec![Scalar::Long(10), Scalar::Long(20), Scalar::Long(30)]
        );
        assert_eq!(
            table.columns[2],
            vec![
                Scalar::Text("kept".into()),
                Scalar::Text("second".into()),
                Scalar::Text("recovered".into()),
            ]
        );
        let children = qdb_storage::open_table(&root, "savepoint_fk_children").unwrap();
        assert_eq!(
            children.columns[0],
            vec![
                Scalar::Long(1),
                Scalar::Long(2),
                Scalar::Long(3),
                Scalar::Long(4),
                Scalar::Long(5),
                Scalar::Long(6),
                Scalar::Long(8)
            ]
        );
        assert_eq!(
            children.columns[1],
            vec![
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(1)
            ]
        );
        assert_eq!(
            children.columns[2],
            vec![
                Scalar::Text("committed".into()),
                Scalar::Text("recovered".into()),
                Scalar::Text("immediate restored".into()),
                Scalar::Text("all deferred reset".into()),
                Scalar::Text("failed chain immediate restored".into()),
                Scalar::Text("successful chain committed".into()),
                Scalar::Text("rollback chain successor committed".into())
            ]
        );
        let deferred_children =
            qdb_storage::open_table(&root, "savepoint_deferred_fk_children").unwrap();
        assert_eq!(
            deferred_children.columns[0],
            vec![
                Scalar::Long(1),
                Scalar::Long(2),
                Scalar::Long(3),
                Scalar::Long(4),
                Scalar::Long(5),
                Scalar::Long(6),
                Scalar::Long(7),
                Scalar::Long(8),
                Scalar::Long(9),
                Scalar::Long(10),
                Scalar::Long(11),
                Scalar::Long(12)
            ]
        );
        assert_eq!(
            deferred_children.columns[1],
            vec![
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(999),
                Scalar::Long(1000),
                Scalar::Long(1001),
                Scalar::Long(1002),
                Scalar::Long(1003),
                Scalar::Long(1004),
                Scalar::Long(1006)
            ]
        );
        assert_eq!(
            deferred_children.columns[2],
            vec![
                Scalar::Text("deferred".into()),
                Scalar::Text("deferred again".into()),
                Scalar::Text("recovered commit".into()),
                Scalar::Text("mixed recovered".into()),
                Scalar::Text("chain recovered".into()),
                Scalar::Text("rollback chain recovered".into()),
                Scalar::Text("mode chain recovered".into()),
                Scalar::Text("named mode recovered".into()),
                Scalar::Text("deferred mode preserved".into()),
                Scalar::Text("all deferred fk reset".into()),
                Scalar::Text("failed chain deferred restored".into()),
                Scalar::Text("rollback chain successor deferred fk".into())
            ]
        );
        let deferred_unique_rows =
            qdb_storage::open_table(&root, "savepoint_deferred_unique_rows").unwrap();
        assert_eq!(
            deferred_unique_rows.columns[0],
            vec![
                Scalar::Long(1),
                Scalar::Long(2),
                Scalar::Long(3),
                Scalar::Long(4),
                Scalar::Long(5),
                Scalar::Long(6),
                Scalar::Long(7),
                Scalar::Long(9),
                Scalar::Long(10),
                Scalar::Long(11)
            ]
        );
        assert_eq!(
            deferred_unique_rows.columns[1],
            vec![
                Scalar::Long(77),
                Scalar::Long(78),
                Scalar::Long(79),
                Scalar::Long(80),
                Scalar::Long(81),
                Scalar::Long(82),
                Scalar::Long(83),
                Scalar::Long(84),
                Scalar::Long(85),
                Scalar::Long(87)
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn extended_query_creates_native_table_and_inserts_once_with_returning() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-crud-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &server_root).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        read_until_ready(&mut client);

        let mut create = Vec::new();
        put_cstr(
            &mut create,
            "CREATE TABLE posts (id bigserial PRIMARY KEY, title text NOT NULL, body text NOT NULL DEFAULT '', created_at timestamptz NOT NULL DEFAULT now())",
        );
        send_message(&mut client, b'Q', &create).unwrap();
        let create_messages = read_until_ready(&mut client);
        assert!(create_messages
            .iter()
            .any(|(kind, body)| { *kind == b'C' && cstr(body) == Some("CREATE TABLE") }));
        assert!(!create_messages.iter().any(|(kind, _)| *kind == b'T'));

        let mut parse = Vec::new();
        put_cstr(&mut parse, "schema");
        put_cstr(&mut parse, "SELECT column_name, data_type FROM information_schema.columns WHERE table_schema = current_schema() AND table_name = $1 ORDER BY ordinal_position");
        put_i16(&mut parse, 0);
        send_message(&mut client, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "schema_portal");
        put_cstr(&mut bind, "schema");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 1);
        put_i32(&mut bind, 5);
        bind.extend_from_slice(b"posts");
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut describe = vec![b'P'];
        put_cstr(&mut describe, "schema_portal");
        send_message(&mut client, b'D', &describe).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "schema_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let schema = read_until_ready(&mut client);
        assert!(schema.iter().any(|(kind, body)| {
            if *kind != b'D' || body.len() < 2 {
                return false;
            }
            let fields = i16::from_be_bytes(body[..2].try_into().unwrap());
            if fields != 2 {
                return false;
            }
            let first_len = i32::from_be_bytes(body[2..6].try_into().unwrap());
            if first_len < 0 || body.len() < 6 + first_len as usize + 4 {
                return false;
            }
            let first_len = first_len as usize;
            let first = &body[6..6 + first_len];
            let second_len_at = 6 + first_len;
            let second_len =
                i32::from_be_bytes(body[second_len_at..second_len_at + 4].try_into().unwrap());
            if second_len < 0 || body.len() < second_len_at + 4 + second_len as usize {
                return false;
            }
            let second_len = second_len as usize;
            first == b"id" && body[second_len_at + 4..second_len_at + 4 + second_len] == *b"bigint"
        }));
        assert!(schema
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("SELECT 4")));

        let mut create_values = Vec::new();
        put_cstr(
            &mut create_values,
            "CREATE TABLE rec_values (id bigserial, amount double, note text)",
        );
        send_message(&mut client, b'Q', &create_values).unwrap();
        let created_values = read_until_ready(&mut client);
        assert!(created_values
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("CREATE TABLE")));

        let mut parse = Vec::new();
        put_cstr(&mut parse, "null_and_empty");
        put_cstr(
            &mut parse,
            "WITH ins AS (INSERT INTO rec_values (amount, note) VALUES ($1, $2) RETURNING *) SELECT to_jsonb(ins)::text FROM ins",
        );
        put_i16(&mut parse, 0);
        send_message(&mut client, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "null_and_empty_portal");
        put_cstr(&mut bind, "null_and_empty");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 2);
        put_i32(&mut bind, -1); // SQL NULL for the non-text numeric value.
        put_i32(&mut bind, 0); // Empty text remains an empty string.
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut describe = vec![b'P'];
        put_cstr(&mut describe, "null_and_empty_portal");
        send_message(&mut client, b'D', &describe).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "null_and_empty_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let null_and_empty = read_until_ready(&mut client);
        assert_eq!(null_and_empty.last().unwrap().1, [b'I']);
        let row = null_and_empty
            .iter()
            .find(|(kind, _)| *kind == b'D')
            .unwrap();
        let field_len = i32::from_be_bytes(row.1[2..6].try_into().unwrap()) as usize;
        let json = std::str::from_utf8(&row.1[6..6 + field_len]).unwrap();
        assert_eq!(json, "{\"id\":1,\"amount\":null,\"note\":\"\"}");

        let sql = "WITH ins AS (INSERT INTO \"posts\" (\"title\", \"body\") VALUES ($1, $2) RETURNING *) SELECT to_jsonb(ins)::text FROM ins";
        let mut parse = Vec::new();
        put_cstr(&mut parse, "");
        put_cstr(&mut parse, sql);
        put_i16(&mut parse, 0);
        send_message(&mut client, b'P', &parse).unwrap();

        let mut bind = Vec::new();
        put_cstr(&mut bind, "");
        put_cstr(&mut bind, "");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 2);
        for value in ["Seawater's post", "Persisted body"] {
            put_i32(&mut bind, value.len() as i32);
            bind.extend_from_slice(value.as_bytes());
        }
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut describe = vec![b'P'];
        put_cstr(&mut describe, "");
        send_message(&mut client, b'D', &describe).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let messages = read_until_ready(&mut client);
        let kinds = messages.iter().map(|(kind, _)| *kind).collect::<Vec<_>>();
        assert_eq!(kinds, vec![b'1', b'2', b'T', b'D', b'C', b'Z']);
        let row = messages.iter().find(|(kind, _)| *kind == b'D').unwrap();
        let field_len = i32::from_be_bytes(row.1[2..6].try_into().unwrap()) as usize;
        let json = std::str::from_utf8(&row.1[6..6 + field_len]).unwrap();
        assert!(json.contains("\"id\":1"), "{json}");
        assert!(json.contains("\"title\":\"Seawater's post\""), "{json}");
        assert!(json.contains("\"body\":\"Persisted body\""), "{json}");
        assert!(messages
            .iter()
            .any(|(kind, body)| { *kind == b'C' && cstr(body) == Some("INSERT 0 1") }));

        let mut begin = Vec::new();
        put_cstr(&mut begin, "BEGIN");
        send_message(&mut client, b'Q', &begin).unwrap();
        let begun = read_until_ready(&mut client);
        assert!(begun
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("BEGIN")));
        assert_eq!(begun.last().unwrap().1, [b'T']);

        let update_sql = "WITH upd AS (UPDATE posts SET title = $1 WHERE id = $2 RETURNING *) SELECT to_jsonb(upd)::text FROM upd";
        let mut parse = Vec::new();
        put_cstr(&mut parse, "upd");
        put_cstr(&mut parse, update_sql);
        put_i16(&mut parse, 0);
        send_message(&mut client, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "upd_portal");
        put_cstr(&mut bind, "upd");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 2);
        for value in ["Updated through Bind", "1"] {
            put_i32(&mut bind, value.len() as i32);
            bind.extend_from_slice(value.as_bytes());
        }
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut describe = vec![b'P'];
        put_cstr(&mut describe, "upd_portal");
        send_message(&mut client, b'D', &describe).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "upd_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let updated = read_until_ready(&mut client);
        assert_eq!(updated.last().unwrap().1, [b'T']);
        assert!(updated
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let row = updated.iter().find(|(kind, _)| *kind == b'D').unwrap();
        let field_len = i32::from_be_bytes(row.1[2..6].try_into().unwrap()) as usize;
        let json = std::str::from_utf8(&row.1[6..6 + field_len]).unwrap();
        assert!(json.contains("Updated through Bind"));

        let mut parse = Vec::new();
        put_cstr(&mut parse, "find_record");
        put_cstr(
            &mut parse,
            "SELECT to_jsonb(t)::text FROM (SELECT * FROM posts WHERE id = $1) t LIMIT 1",
        );
        put_i16(&mut parse, 0);
        send_message(&mut client, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "find_record_portal");
        put_cstr(&mut bind, "find_record");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 1);
        put_i32(&mut bind, 1);
        bind.extend_from_slice(b"1");
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut describe = vec![b'P'];
        put_cstr(&mut describe, "find_record_portal");
        send_message(&mut client, b'D', &describe).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "find_record_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let found = read_until_ready(&mut client);
        assert_eq!(found.last().unwrap().1, [b'T']);
        assert!(found
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("SELECT 1")));
        let row = found.iter().find(|(kind, _)| *kind == b'D').unwrap();
        let field_len = i32::from_be_bytes(row.1[2..6].try_into().unwrap()) as usize;
        let json = std::str::from_utf8(&row.1[6..6 + field_len]).unwrap();
        assert!(json.contains("\"id\":1"), "{json}");
        assert!(
            json.contains("\"title\":\"Updated through Bind\""),
            "{json}"
        );

        let mut parse = Vec::new();
        put_cstr(&mut parse, "find_by_title");
        put_cstr(
            &mut parse,
            "SELECT to_jsonb(t)::text FROM (SELECT * FROM posts WHERE title = $1) t LIMIT 1",
        );
        put_i16(&mut parse, 0);
        send_message(&mut client, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "find_by_title_portal");
        put_cstr(&mut bind, "find_by_title");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 1);
        let value = "Updated through Bind";
        put_i32(&mut bind, value.len() as i32);
        bind.extend_from_slice(value.as_bytes());
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut describe = vec![b'P'];
        put_cstr(&mut describe, "find_by_title_portal");
        send_message(&mut client, b'D', &describe).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "find_by_title_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let found_by_title = read_until_ready(&mut client);
        assert_eq!(found_by_title.last().unwrap().1, [b'T']);
        let row = found_by_title
            .iter()
            .find(|(kind, _)| *kind == b'D')
            .unwrap();
        let field_len = i32::from_be_bytes(row.1[2..6].try_into().unwrap()) as usize;
        let json = std::str::from_utf8(&row.1[6..6 + field_len]).unwrap();
        assert!(json.contains("\"id\":1"), "{json}");
        assert!(
            json.contains("\"title\":\"Updated through Bind\""),
            "{json}"
        );

        let mut parse = Vec::new();
        put_cstr(&mut parse, "where_title");
        put_cstr(
            &mut parse,
            "SELECT coalesce(jsonb_agg(t), '[]'::jsonb)::text FROM (SELECT * FROM posts WHERE title = $1) t",
        );
        put_i16(&mut parse, 0);
        send_message(&mut client, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "where_title_portal");
        put_cstr(&mut bind, "where_title");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 1);
        let value = "Updated through Bind";
        put_i32(&mut bind, value.len() as i32);
        bind.extend_from_slice(value.as_bytes());
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut describe = vec![b'P'];
        put_cstr(&mut describe, "where_title_portal");
        send_message(&mut client, b'D', &describe).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "where_title_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let where_title = read_until_ready(&mut client);
        assert_eq!(where_title.last().unwrap().1, [b'T']);
        let row = where_title.iter().find(|(kind, _)| *kind == b'D').unwrap();
        let field_len = i32::from_be_bytes(row.1[2..6].try_into().unwrap()) as usize;
        let json = std::str::from_utf8(&row.1[6..6 + field_len]).unwrap();
        assert!(json.starts_with("[{\"id\":1"), "{json}");

        let mut bind = Vec::new();
        put_cstr(&mut bind, "where_missing_portal");
        put_cstr(&mut bind, "where_title");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 1);
        let value = "no such title";
        put_i32(&mut bind, value.len() as i32);
        bind.extend_from_slice(value.as_bytes());
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut describe = vec![b'P'];
        put_cstr(&mut describe, "where_missing_portal");
        send_message(&mut client, b'D', &describe).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "where_missing_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let where_missing = read_until_ready(&mut client);
        assert_eq!(where_missing.last().unwrap().1, [b'T']);
        let row = where_missing
            .iter()
            .find(|(kind, _)| *kind == b'D')
            .unwrap();
        let field_len = i32::from_be_bytes(row.1[2..6].try_into().unwrap()) as usize;
        assert_eq!(&row.1[6..6 + field_len], b"[]");

        let uniqueness_sql = "SELECT 1 FROM posts WHERE title = $1 AND id <> $2 LIMIT 1";
        let mut parse = Vec::new();
        put_cstr(&mut parse, "unique_title");
        put_cstr(&mut parse, uniqueness_sql);
        put_i16(&mut parse, 0);
        send_message(&mut client, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "unique_self_portal");
        put_cstr(&mut bind, "unique_title");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 2);
        for value in ["Updated through Bind", "1"] {
            put_i32(&mut bind, value.len() as i32);
            bind.extend_from_slice(value.as_bytes());
        }
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut describe = vec![b'P'];
        put_cstr(&mut describe, "unique_self_portal");
        send_message(&mut client, b'D', &describe).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "unique_self_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let unique_self = read_until_ready(&mut client);
        assert_eq!(unique_self.last().unwrap().1, [b'T']);
        assert!(!unique_self.iter().any(|(kind, _)| *kind == b'D'));
        assert!(unique_self
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("SELECT 0")));

        let mut insert_second = Vec::new();
        put_cstr(
            &mut insert_second,
            "INSERT INTO posts (title) VALUES ('Updated through Bind')",
        );
        send_message(&mut client, b'Q', &insert_second).unwrap();
        let inserted_second = read_until_ready(&mut client);
        assert_eq!(inserted_second.last().unwrap().1, [b'T']);
        assert!(inserted_second
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 1")));

        let mut bind = Vec::new();
        put_cstr(&mut bind, "unique_duplicate_portal");
        put_cstr(&mut bind, "unique_title");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 2);
        for value in ["Updated through Bind", "1"] {
            put_i32(&mut bind, value.len() as i32);
            bind.extend_from_slice(value.as_bytes());
        }
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut describe = vec![b'P'];
        put_cstr(&mut describe, "unique_duplicate_portal");
        send_message(&mut client, b'D', &describe).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "unique_duplicate_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let duplicate = read_until_ready(&mut client);
        assert_eq!(duplicate.last().unwrap().1, [b'T']);
        assert!(duplicate
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("SELECT 1")));
        let row = duplicate.iter().find(|(kind, _)| *kind == b'D').unwrap();
        assert_eq!(i16::from_be_bytes(row.1[..2].try_into().unwrap()), 1);
        assert_eq!(i32::from_be_bytes(row.1[2..6].try_into().unwrap()), 1);
        assert_eq!(&row.1[6..7], b"1");

        let mut parse = Vec::new();
        put_cstr(&mut parse, "del");
        put_cstr(&mut parse, "DELETE FROM posts WHERE id = $1");
        put_i16(&mut parse, 0);
        send_message(&mut client, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "del_portal");
        put_cstr(&mut bind, "del");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 1);
        put_i32(&mut bind, 1);
        bind.extend_from_slice(b"2");
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "del_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let deleted = read_until_ready(&mut client);
        assert_eq!(deleted.last().unwrap().1, [b'T']);
        assert!(deleted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));
        let mut commit = Vec::new();
        put_cstr(&mut commit, "COMMIT");
        send_message(&mut client, b'Q', &commit).unwrap();
        let committed = read_until_ready(&mut client);
        assert!(committed
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));
        assert_eq!(committed.last().unwrap().1, [b'I']);

        let mut parse = Vec::new();
        put_cstr(&mut parse, "multi_insert");
        put_cstr(
            &mut parse,
            "INSERT INTO posts (title, body) VALUES ('batch one', 'first'), ('batch two', 'second')",
        );
        put_i16(&mut parse, 0);
        send_message(&mut client, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "multi_portal");
        put_cstr(&mut bind, "multi_insert");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "multi_portal");
        put_i32(&mut execute, 1);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let multi_insert = read_until_ready(&mut client);
        assert!(multi_insert
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 2")));
        assert!(!multi_insert.iter().any(|(kind, _)| *kind == b's'));
        assert_eq!(multi_insert.last().unwrap().1, [b'I']);

        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();

        let stored = qdb_storage::open_table(&root, "posts").unwrap();
        assert_eq!(stored.row_count(), 3);
        assert_eq!(
            stored.columns[0],
            vec![Scalar::Long(1), Scalar::Long(2), Scalar::Long(3)]
        );
        assert_eq!(
            stored.columns[1],
            vec![
                Scalar::Text("Updated through Bind".into()),
                Scalar::Text("batch one".into()),
                Scalar::Text("batch two".into())
            ]
        );
        assert_eq!(
            stored.columns[2],
            vec![
                Scalar::Text("Persisted body".into()),
                Scalar::Text("first".into()),
                Scalar::Text("second".into())
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn simple_query_transaction_spans_commands_and_publishes_on_commit() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-txn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &server_root).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        read_until_ready(&mut client);

        for (query, expected_tag, expected_status) in [
            ("BEGIN", "BEGIN", b'T'),
            (
                "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ WRITE",
                "SET",
                b'T',
            ),
            (
                "CREATE TABLE tx_posts (id bigserial, title text)",
                "CREATE TABLE",
                b'T',
            ),
            (
                "INSERT INTO tx_posts (title) VALUES ('inside')",
                "INSERT 0 1",
                b'T',
            ),
            (
                "CREATE TABLE tx_fk_parent (id bigint PRIMARY KEY)",
                "CREATE TABLE",
                b'T',
            ),
            (
                "CREATE TABLE tx_fk_child (id bigint PRIMARY KEY, parent_id bigint, CONSTRAINT tx_fk_child_parent_fk FOREIGN KEY (parent_id) REFERENCES tx_fk_parent(id) DEFERRABLE INITIALLY DEFERRED)",
                "CREATE TABLE",
                b'T',
            ),
            (
                "INSERT INTO tx_fk_child VALUES (1, 42)",
                "INSERT 0 1",
                b'T',
            ),
            (
                "INSERT INTO tx_fk_parent VALUES (42)",
                "INSERT 0 1",
                b'T',
            ),
            ("SET CONSTRAINTS tx_fk_child_parent_fk IMMEDIATE", "SET CONSTRAINTS", b'T'),
            ("SAVEPOINT tx_mark", "SAVEPOINT", b'T'),
            (
                "INSERT INTO tx_posts (title) VALUES ('rolled back to savepoint')",
                "INSERT 0 1",
                b'T',
            ),
            ("ROLLBACK TO SAVEPOINT tx_mark", "ROLLBACK", b'T'),
            ("RELEASE SAVEPOINT tx_mark", "RELEASE", b'T'),
        ] {
            let mut body = Vec::new();
            put_cstr(&mut body, query);
            send_message(&mut client, b'Q', &body).unwrap();
            let messages = read_until_ready(&mut client);
            assert!(messages
                .iter()
                .any(|(kind, body)| *kind == b'C' && cstr(body) == Some(expected_tag)));
            assert_eq!(messages.last().unwrap().1, [expected_status]);
        }

        let mut select = Vec::new();
        put_cstr(&mut select, "SELECT count() FROM tx_posts");
        send_message(&mut client, b'Q', &select).unwrap();
        let rows = read_until_ready(&mut client);
        assert!(rows
            .iter()
            .any(|(kind, body)| *kind == b'D' && body.ends_with(b"1")));
        assert_eq!(rows.last().unwrap().1, [b'T']);

        let mut commit = Vec::new();
        put_cstr(&mut commit, "COMMIT");
        send_message(&mut client, b'Q', &commit).unwrap();
        let committed = read_until_ready(&mut client);
        assert!(committed
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));
        assert_eq!(committed.last().unwrap().1, [b'I']);

        for (query, expected_tag, expected_status) in [
            (
                "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY",
                "BEGIN",
                b'T',
            ),
            ("COMMIT AND CHAIN", "COMMIT", b'T'),
            ("ROLLBACK WORK AND CHAIN", "ROLLBACK", b'T'),
            ("ROLLBACK", "ROLLBACK", b'I'),
        ] {
            let mut body = Vec::new();
            put_cstr(&mut body, query);
            send_message(&mut client, b'Q', &body).unwrap();
            let messages = read_until_ready(&mut client);
            assert!(messages
                .iter()
                .any(|(kind, body)| *kind == b'C' && cstr(body) == Some(expected_tag)));
            assert_eq!(messages.last().unwrap().1, [expected_status], "{query}");
        }

        for (query, expected_tag) in [
            ("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY", "BEGIN"),
            ("ROLLBACK AND CHAIN", "ROLLBACK"),
        ] {
            let mut body = Vec::new();
            put_cstr(&mut body, query);
            send_message(&mut client, b'Q', &body).unwrap();
            let messages = read_until_ready(&mut client);
            assert!(messages
                .iter()
                .any(|(kind, body)| *kind == b'C' && cstr(body) == Some(expected_tag)));
            assert_eq!(messages.last().unwrap().1, [b'T'], "{query}");
        }
        let mut read_only_insert = Vec::new();
        put_cstr(
            &mut read_only_insert,
            "INSERT INTO tx_posts (title) VALUES ('read only chain must reject')",
        );
        send_message(&mut client, b'Q', &read_only_insert).unwrap();
        let rejected_read_only_insert = read_until_ready(&mut client);
        assert_eq!(rejected_read_only_insert.last().unwrap().1, [b'E']);
        let error = rejected_read_only_insert
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C25006\0".len())
            .any(|field| field == b"C25006\0"));
        let mut rollback_read_only = Vec::new();
        put_cstr(&mut rollback_read_only, "ROLLBACK");
        send_message(&mut client, b'Q', &rollback_read_only).unwrap();
        let rolled_back_read_only = read_until_ready(&mut client);
        assert!(rolled_back_read_only
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));
        assert_eq!(rolled_back_read_only.last().unwrap().1, [b'I']);

        let mut begin_deferrable_read_only = Vec::new();
        put_cstr(
            &mut begin_deferrable_read_only,
            "BEGIN ISOLATION LEVEL SERIALIZABLE READ ONLY DEFERRABLE",
        );
        send_message(&mut client, b'Q', &begin_deferrable_read_only).unwrap();
        let began_deferrable_read_only = read_until_ready(&mut client);
        assert!(began_deferrable_read_only
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("BEGIN")));
        assert_eq!(began_deferrable_read_only.last().unwrap().1, [b'T']);

        let mut commit_deferrable_chain = Vec::new();
        put_cstr(&mut commit_deferrable_chain, "COMMIT AND CHAIN");
        send_message(&mut client, b'Q', &commit_deferrable_chain).unwrap();
        let deferrable_successor = read_until_ready(&mut client);
        assert!(deferrable_successor
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));
        assert_eq!(deferrable_successor.last().unwrap().1, [b'T']);

        for (query, expected_value) in [
            ("SHOW transaction_isolation", b"serializable".as_slice()),
            ("SHOW transaction_read_only", b"on".as_slice()),
            ("SHOW transaction_deferrable", b"on".as_slice()),
        ] {
            let mut body = Vec::new();
            put_cstr(&mut body, query);
            send_message(&mut client, b'Q', &body).unwrap();
            let messages = read_until_ready(&mut client);
            assert_eq!(messages.last().unwrap().1, [b'T'], "{query}");
            assert!(messages.iter().any(|(kind, body)| *kind == b'D'
                && body
                    .windows(expected_value.len())
                    .any(|v| v == expected_value)));
        }

        let mut deferrable_write = Vec::new();
        put_cstr(
            &mut deferrable_write,
            "INSERT INTO tx_posts (title) VALUES ('deferrable chain must reject')",
        );
        send_message(&mut client, b'Q', &deferrable_write).unwrap();
        let rejected_deferrable_write = read_until_ready(&mut client);
        assert_eq!(rejected_deferrable_write.last().unwrap().1, [b'E']);
        let error = rejected_deferrable_write
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C25006\0".len())
            .any(|field| field == b"C25006\0"));
        let mut rollback_deferrable = Vec::new();
        put_cstr(&mut rollback_deferrable, "ROLLBACK");
        send_message(&mut client, b'Q', &rollback_deferrable).unwrap();
        let rolled_back_deferrable = read_until_ready(&mut client);
        assert!(rolled_back_deferrable
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));
        assert_eq!(rolled_back_deferrable.last().unwrap().1, [b'I']);

        for (query, expected_status, expect_error) in [
            ("BEGIN", b'T', false),
            ("SELECT count() FROM tx_posts", b'T', false),
            ("SET TRANSACTION READ ONLY", b'E', true),
            ("COMMIT AND CHAIN", b'T', false),
            ("ROLLBACK", b'I', false),
        ] {
            let mut body = Vec::new();
            put_cstr(&mut body, query);
            send_message(&mut client, b'Q', &body).unwrap();
            let messages = read_until_ready(&mut client);
            assert_eq!(messages.last().unwrap().1, [expected_status], "{query}");
            assert_eq!(
                messages.iter().any(|(kind, _)| *kind == b'E'),
                expect_error,
                "{query}"
            );
            if query == "COMMIT AND CHAIN" {
                assert!(messages
                    .iter()
                    .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));
            }
        }

        for (query, expected_status) in [
            ("CREATE TABLE tx_unique (id bigint UNIQUE)", b'I'),
            ("INSERT INTO tx_unique VALUES (1)", b'I'),
            ("BEGIN", b'T'),
            (
                "ALTER TABLE tx_unique DROP CONSTRAINT tx_unique_id_key",
                b'T',
            ),
            ("ROLLBACK", b'I'),
        ] {
            let mut body = Vec::new();
            put_cstr(&mut body, query);
            send_message(&mut client, b'Q', &body).unwrap();
            let messages = read_until_ready(&mut client);
            assert_eq!(messages.last().unwrap().1, [expected_status], "{query}");
            assert!(!messages.iter().any(|(kind, _)| *kind == b'E'), "{query}");
        }
        let mut duplicate = Vec::new();
        put_cstr(&mut duplicate, "INSERT INTO tx_unique VALUES (1)");
        send_message(&mut client, b'Q', &duplicate).unwrap();
        let rolled_back_drop = read_until_ready(&mut client);
        assert!(rolled_back_drop.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(rolled_back_drop.last().unwrap().1, [b'I']);

        for (query, expected_status) in [
            ("BEGIN", b'T'),
            (
                "ALTER TABLE tx_unique DROP CONSTRAINT tx_unique_id_key",
                b'T',
            ),
            ("COMMIT", b'I'),
            ("INSERT INTO tx_unique VALUES (1), (1)", b'I'),
        ] {
            let mut body = Vec::new();
            put_cstr(&mut body, query);
            send_message(&mut client, b'Q', &body).unwrap();
            let messages = read_until_ready(&mut client);
            assert_eq!(messages.last().unwrap().1, [expected_status], "{query}");
            assert!(!messages.iter().any(|(kind, _)| *kind == b'E'), "{query}");
        }

        for (query, expected_status) in [
            (
                "CREATE TABLE cascade_parent (id bigint PRIMARY KEY)",
                b'I',
            ),
            (
                "CREATE TABLE cascade_child (id bigint PRIMARY KEY, parent_id bigint REFERENCES cascade_parent(id) ON DELETE CASCADE)",
                b'I',
            ),
            ("INSERT INTO cascade_parent VALUES (1)", b'I'),
            ("INSERT INTO cascade_child VALUES (10, 1)", b'I'),
            ("BEGIN", b'T'),
            ("DELETE FROM cascade_parent WHERE id = 1", b'T'),
            ("ROLLBACK", b'I'),
        ] {
            let mut body = Vec::new();
            put_cstr(&mut body, query);
            send_message(&mut client, b'Q', &body).unwrap();
            let messages = read_until_ready(&mut client);
            assert_eq!(messages.last().unwrap().1, [expected_status], "{query}");
            assert!(!messages.iter().any(|(kind, _)| *kind == b'E'), "{query}");
        }
        let mut select_children = Vec::new();
        put_cstr(&mut select_children, "SELECT id FROM cascade_child");
        send_message(&mut client, b'Q', &select_children).unwrap();
        let after_rollback = read_until_ready(&mut client);
        assert_eq!(
            after_rollback
                .iter()
                .filter(|(kind, _)| *kind == b'D')
                .count(),
            1
        );

        for (query, expected_status) in [
            ("BEGIN", b'T'),
            ("DELETE FROM cascade_parent WHERE id = 1", b'T'),
            ("COMMIT", b'I'),
        ] {
            let mut body = Vec::new();
            put_cstr(&mut body, query);
            send_message(&mut client, b'Q', &body).unwrap();
            let messages = read_until_ready(&mut client);
            assert_eq!(messages.last().unwrap().1, [expected_status], "{query}");
            assert!(!messages.iter().any(|(kind, _)| *kind == b'E'), "{query}");
        }
        let mut select_children = Vec::new();
        put_cstr(&mut select_children, "SELECT id FROM cascade_child");
        send_message(&mut client, b'Q', &select_children).unwrap();
        let after_commit = read_until_ready(&mut client);
        assert_eq!(
            after_commit
                .iter()
                .filter(|(kind, _)| *kind == b'D')
                .count(),
            0
        );

        for (query, expected_tag, expected_status, expect_error) in [
            (
                "SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY",
                Some("SET"),
                b'I',
                false,
            ),
            (
                "INSERT INTO tx_posts (title) VALUES ('autocommit read only')",
                None,
                b'I',
                true,
            ),
            ("BEGIN", Some("BEGIN"), b'T', false),
            (
                "INSERT INTO tx_posts (title) VALUES ('read only')",
                None,
                b'E',
                true,
            ),
            ("ROLLBACK", Some("ROLLBACK"), b'I', false),
        ] {
            let mut body = Vec::new();
            put_cstr(&mut body, query);
            send_message(&mut client, b'Q', &body).unwrap();
            let messages = read_until_ready(&mut client);
            assert_eq!(messages.last().unwrap().1, [expected_status], "{query}");
            assert_eq!(
                messages.iter().any(|(kind, _)| *kind == b'E'),
                expect_error,
                "{query}"
            );
            if let Some(tag) = expected_tag {
                assert!(messages
                    .iter()
                    .any(|(kind, body)| *kind == b'C' && cstr(body) == Some(tag)));
            }
        }
        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();

        let table = qdb_storage::open_table(&root, "tx_posts").unwrap();
        assert_eq!(table.row_count(), 1);
        assert_eq!(table.columns[1], vec![Scalar::Text("inside".into())]);
        assert_eq!(
            qdb_storage::open_table(&root, "tx_unique")
                .unwrap()
                .row_count(),
            3
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn disjoint_update_and_delete_commit_in_reverse_order_over_postgres_wire() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-disjoint-wire-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_disjoint_rows (id bigint PRIMARY KEY, value text NOT NULL)",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "INSERT INTO wire_disjoint_rows VALUES (1, 'one'), (2, 'two'), (3, 'three')",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            let (mut second, _) = listener.accept().unwrap();
            let first_root = server_root.clone();
            let first_server = thread::spawn(move || connection_loop(&mut first, &first_root));
            let second_server = thread::spawn(move || connection_loop(&mut second, &server_root));
            first_server.join().unwrap().unwrap();
            second_server.join().unwrap().unwrap();
        });

        let mut first = TcpStream::connect(address).unwrap();
        let mut second = TcpStream::connect(address).unwrap();
        for client in [&mut first, &mut second] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        let run_bound =
            |client: &mut TcpStream, statement: &str, portal: &str, sql: &str, values: &[&str]| {
                let mut parse = Vec::new();
                put_cstr(&mut parse, statement);
                put_cstr(&mut parse, sql);
                put_i16(&mut parse, 0);
                send_message(client, b'P', &parse).unwrap();
                let mut bind = Vec::new();
                put_cstr(&mut bind, portal);
                put_cstr(&mut bind, statement);
                put_i16(&mut bind, 0);
                put_i16(&mut bind, values.len() as i16);
                for value in values {
                    put_i32(&mut bind, value.len() as i32);
                    bind.extend_from_slice(value.as_bytes());
                }
                put_i16(&mut bind, 0);
                send_message(client, b'B', &bind).unwrap();
                let mut execute = Vec::new();
                put_cstr(&mut execute, portal);
                put_i32(&mut execute, 0);
                send_message(client, b'E', &execute).unwrap();
                send_message(client, b'S', &[]).unwrap();
                read_until_ready(client)
            };

        for client in [&mut first, &mut second] {
            let begun = query(client, "BEGIN");
            assert_eq!(begun.last().unwrap().1, [b'T']);
        }
        let updated = run_bound(
            &mut first,
            "update_disjoint_row",
            "update_disjoint_row_portal",
            "UPDATE wire_disjoint_rows SET value = $1 WHERE id = $2",
            &["updated", "1"],
        );
        assert_eq!(updated.last().unwrap().1, [b'T']);
        assert!(updated
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let deleted = run_bound(
            &mut second,
            "delete_disjoint_row",
            "delete_disjoint_row_portal",
            "DELETE FROM wire_disjoint_rows WHERE id = $1",
            &["2"],
        );
        assert_eq!(deleted.last().unwrap().1, [b'T']);
        assert!(deleted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));

        let second_commit = query(&mut second, "COMMIT");
        assert_eq!(second_commit.last().unwrap().1, [b'I']);
        let first_commit = query(&mut first, "COMMIT");
        assert_eq!(first_commit.last().unwrap().1, [b'I']);
        first.shutdown(std::net::Shutdown::Both).unwrap();
        second.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();

        let table = qdb_storage::open_table(&root, "wire_disjoint_rows").unwrap();
        assert_eq!(table.columns[0], vec![Scalar::Long(1), Scalar::Long(3)]);
        assert_eq!(
            table.columns[1],
            vec![Scalar::Text("updated".into()), Scalar::Text("three".into())]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_unique_insert_waits_over_wire_until_owner_commit_or_rollback() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-wire-unique-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_unique_wait (id bigint PRIMARY KEY, code bigint UNIQUE, value text NOT NULL)",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut owner, _) = listener.accept().unwrap();
            let (mut waiter, _) = listener.accept().unwrap();
            let owner_root = server_root.clone();
            let owner_server = thread::spawn(move || connection_loop(&mut owner, &owner_root));
            let waiter_server = thread::spawn(move || connection_loop(&mut waiter, &server_root));
            owner_server.join().unwrap().unwrap();
            waiter_server.join().unwrap().unwrap();
        });
        let mut owner = TcpStream::connect(address).unwrap();
        let mut waiter = TcpStream::connect(address).unwrap();
        for client in [&mut owner, &mut waiter] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };

        let owner_begin = query(&mut owner, "BEGIN");
        assert_eq!(owner_begin.last().unwrap().1, [b'T']);
        let waiter_begin = query(&mut waiter, "BEGIN");
        assert_eq!(waiter_begin.last().unwrap().1, [b'T']);
        let inserted = query(
            &mut owner,
            "INSERT INTO wire_unique_wait VALUES (1, 42, 'owner_commit')",
        );
        assert_eq!(inserted.last().unwrap().1, [b'T']);
        assert!(inserted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 1")));

        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let waiter_query = thread::spawn(move || {
            let mut parse = Vec::new();
            put_cstr(&mut parse, "wait_on_committed_key");
            put_cstr(
                &mut parse,
                "INSERT INTO wire_unique_wait (id, code, value) VALUES ($1, $2, $3)",
            );
            put_i16(&mut parse, 0);
            send_message(&mut waiter, b'P', &parse).unwrap();
            let mut bind = Vec::new();
            put_cstr(&mut bind, "wait_on_committed_key_portal");
            put_cstr(&mut bind, "wait_on_committed_key");
            put_i16(&mut bind, 0);
            put_i16(&mut bind, 3);
            for value in ["2", "42", "waiter_rejected"] {
                put_i32(&mut bind, value.len() as i32);
                bind.extend_from_slice(value.as_bytes());
            }
            put_i16(&mut bind, 0);
            send_message(&mut waiter, b'B', &bind).unwrap();
            let mut execute = Vec::new();
            put_cstr(&mut execute, "wait_on_committed_key_portal");
            put_i32(&mut execute, 0);
            send_message(&mut waiter, b'E', &execute).unwrap();
            send_message(&mut waiter, b'S', &[]).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        let committed = query(&mut owner, "COMMIT");
        assert_eq!(committed.last().unwrap().1, [b'I']);
        let (mut waiter, conflict) = waiter_query.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(conflict.last().unwrap().1, [b'E']);
        let error = conflict
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        let rollback_waiter = query(&mut waiter, "ROLLBACK");
        assert_eq!(rollback_waiter.last().unwrap().1, [b'I']);

        let owner_begin = query(&mut owner, "BEGIN");
        assert_eq!(owner_begin.last().unwrap().1, [b'T']);
        let waiter_begin = query(&mut waiter, "BEGIN");
        assert_eq!(waiter_begin.last().unwrap().1, [b'T']);
        let inserted = query(
            &mut owner,
            "INSERT INTO wire_unique_wait VALUES (3, 43, 'owner_rollback')",
        );
        assert_eq!(inserted.last().unwrap().1, [b'T']);

        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let waiter_query = thread::spawn(move || {
            let mut parse = Vec::new();
            put_cstr(&mut parse, "wait_on_rolled_back_key");
            put_cstr(
                &mut parse,
                "INSERT INTO wire_unique_wait (id, code, value) VALUES ($1, $2, $3)",
            );
            put_i16(&mut parse, 0);
            send_message(&mut waiter, b'P', &parse).unwrap();
            let mut bind = Vec::new();
            put_cstr(&mut bind, "wait_on_rolled_back_key_portal");
            put_cstr(&mut bind, "wait_on_rolled_back_key");
            put_i16(&mut bind, 0);
            put_i16(&mut bind, 3);
            for value in ["4", "43", "waiter_committed"] {
                put_i32(&mut bind, value.len() as i32);
                bind.extend_from_slice(value.as_bytes());
            }
            put_i16(&mut bind, 0);
            send_message(&mut waiter, b'B', &bind).unwrap();
            let mut execute = Vec::new();
            put_cstr(&mut execute, "wait_on_rolled_back_key_portal");
            put_i32(&mut execute, 0);
            send_message(&mut waiter, b'E', &execute).unwrap();
            send_message(&mut waiter, b'S', &[]).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        let rolled_back_owner = query(&mut owner, "ROLLBACK");
        assert_eq!(rolled_back_owner.last().unwrap().1, [b'I']);
        let (mut waiter, inserted_waiter) = waiter_query.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(inserted_waiter.last().unwrap().1, [b'T']);
        assert!(inserted_waiter
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 1")));
        let committed_waiter = query(&mut waiter, "COMMIT");
        assert_eq!(committed_waiter.last().unwrap().1, [b'I']);

        owner.shutdown(std::net::Shutdown::Both).unwrap();
        waiter.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        let table = qdb_storage::open_table(&root, "wire_unique_wait").unwrap();
        assert_eq!(table.columns[0], vec![Scalar::Long(1), Scalar::Long(4)]);
        assert_eq!(table.columns[1], vec![Scalar::Long(42), Scalar::Long(43)]);
        assert_eq!(
            table.columns[2],
            vec![
                Scalar::Text("owner_commit".into()),
                Scalar::Text("waiter_committed".into())
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_update_reevaluates_predicate_after_wire_wait() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-wire-update-reeval-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_update_reeval (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "INSERT INTO wire_update_reeval VALUES (1, 0), (2, 0)",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut owner, _) = listener.accept().unwrap();
            let (mut waiter, _) = listener.accept().unwrap();
            let owner_root = server_root.clone();
            let owner_server = thread::spawn(move || connection_loop(&mut owner, &owner_root));
            let waiter_server = thread::spawn(move || connection_loop(&mut waiter, &server_root));
            owner_server.join().unwrap().unwrap();
            waiter_server.join().unwrap().unwrap();
        });
        let mut owner = TcpStream::connect(address).unwrap();
        let mut waiter = TcpStream::connect(address).unwrap();
        for client in [&mut owner, &mut waiter] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        let spawn_waiting_update = |mut client: TcpStream, id: i64| {
            let (sent, received) = std::sync::mpsc::channel();
            let (finished, finished_receive) = std::sync::mpsc::channel();
            let worker = thread::spawn(move || {
                let mut body = Vec::new();
                put_cstr(
                    &mut body,
                    &format!(
                        "UPDATE wire_update_reeval SET value = 20 WHERE id = {id} AND value = 0"
                    ),
                );
                send_message(&mut client, b'Q', &body).unwrap();
                sent.send(()).unwrap();
                let response = read_until_ready(&mut client);
                finished.send(()).unwrap();
                (client, response)
            });
            (worker, received, finished_receive)
        };

        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let changed = query(
            &mut owner,
            "UPDATE wire_update_reeval SET value = 10 WHERE id = 1 AND value = 0",
        );
        assert_eq!(changed.last().unwrap().1, [b'T']);
        assert!(changed
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));

        let (worker, sent, finished) = spawn_waiting_update(waiter, 1);
        sent.recv().unwrap();
        assert!(matches!(
            finished.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut owner, "COMMIT").last().unwrap().1, [b'I']);
        let (mut waiter, reevaluated) = worker.join().unwrap();
        finished.recv().unwrap();
        assert_eq!(reevaluated.last().unwrap().1, [b'T']);
        assert!(reevaluated
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 0")));
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let changed = query(
            &mut owner,
            "UPDATE wire_update_reeval SET value = 10 WHERE id = 2 AND value = 0",
        );
        assert_eq!(changed.last().unwrap().1, [b'T']);
        let (worker, sent, finished) = spawn_waiting_update(waiter, 2);
        sent.recv().unwrap();
        assert!(matches!(
            finished.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut owner, "ROLLBACK").last().unwrap().1, [b'I']);
        let (mut waiter, reevaluated) = worker.join().unwrap();
        finished.recv().unwrap();
        assert_eq!(reevaluated.last().unwrap().1, [b'T']);
        assert!(reevaluated
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        owner.shutdown(std::net::Shutdown::Both).unwrap();
        waiter.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        let table = qdb_storage::open_table(&root, "wire_update_reeval").unwrap();
        assert_eq!(table.columns[0], vec![Scalar::Long(1), Scalar::Long(2)]);
        assert_eq!(table.columns[1], vec![Scalar::Long(10), Scalar::Long(20)]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_delete_reevaluates_predicate_after_wire_wait() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-wire-delete-reeval-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_delete_reeval (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "INSERT INTO wire_delete_reeval VALUES (1, 0), (2, 0)",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut owner, _) = listener.accept().unwrap();
            let (mut waiter, _) = listener.accept().unwrap();
            let owner_root = server_root.clone();
            let owner_server = thread::spawn(move || connection_loop(&mut owner, &owner_root));
            let waiter_server = thread::spawn(move || connection_loop(&mut waiter, &server_root));
            owner_server.join().unwrap().unwrap();
            waiter_server.join().unwrap().unwrap();
        });
        let mut owner = TcpStream::connect(address).unwrap();
        let mut waiter = TcpStream::connect(address).unwrap();
        for client in [&mut owner, &mut waiter] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        let spawn_waiting_delete = |mut client: TcpStream, id: i64| {
            let (sent, received) = std::sync::mpsc::channel();
            let (finished, finished_receive) = std::sync::mpsc::channel();
            let worker = thread::spawn(move || {
                let mut body = Vec::new();
                put_cstr(
                    &mut body,
                    &format!("DELETE FROM wire_delete_reeval WHERE id = {id} AND value = 0"),
                );
                send_message(&mut client, b'Q', &body).unwrap();
                sent.send(()).unwrap();
                let response = read_until_ready(&mut client);
                finished.send(()).unwrap();
                (client, response)
            });
            (worker, received, finished_receive)
        };

        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let changed = query(
            &mut owner,
            "UPDATE wire_delete_reeval SET value = 10 WHERE id = 1 AND value = 0",
        );
        assert_eq!(changed.last().unwrap().1, [b'T']);
        assert!(changed
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));

        let (worker, sent, finished) = spawn_waiting_delete(waiter, 1);
        sent.recv().unwrap();
        assert!(matches!(
            finished.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut owner, "COMMIT").last().unwrap().1, [b'I']);
        let (mut waiter, reevaluated) = worker.join().unwrap();
        finished.recv().unwrap();
        assert_eq!(reevaluated.last().unwrap().1, [b'T']);
        assert!(reevaluated
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 0")));
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let changed = query(
            &mut owner,
            "UPDATE wire_delete_reeval SET value = 10 WHERE id = 2 AND value = 0",
        );
        assert_eq!(changed.last().unwrap().1, [b'T']);
        let (worker, sent, finished) = spawn_waiting_delete(waiter, 2);
        sent.recv().unwrap();
        assert!(matches!(
            finished.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut owner, "ROLLBACK").last().unwrap().1, [b'I']);
        let (mut waiter, reevaluated) = worker.join().unwrap();
        finished.recv().unwrap();
        assert_eq!(reevaluated.last().unwrap().1, [b'T']);
        assert!(reevaluated
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        owner.shutdown(std::net::Shutdown::Both).unwrap();
        waiter.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        let table = qdb_storage::open_table(&root, "wire_delete_reeval").unwrap();
        assert_eq!(table.columns[0], vec![Scalar::Long(1)]);
        assert_eq!(table.columns[1], vec![Scalar::Long(10)]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_committed_delete_returning_wait_orders_composite_rows_across_transactions_over_wire() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-wire-delete-targets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_delete_targets (tenant_id bigint, id bigint, value bigint, PRIMARY KEY (tenant_id, id))",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "INSERT INTO wire_delete_targets VALUES (1, 1, 0), (1, 2, 0)",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut owner, _) = listener.accept().unwrap();
            let (mut waiter, _) = listener.accept().unwrap();
            let owner_root = server_root.clone();
            let owner_server = thread::spawn(move || connection_loop(&mut owner, &owner_root));
            let waiter_server = thread::spawn(move || connection_loop(&mut waiter, &server_root));
            owner_server.join().unwrap().unwrap();
            waiter_server.join().unwrap().unwrap();
        });
        let mut owner = TcpStream::connect(address).unwrap();
        let mut waiter = TcpStream::connect(address).unwrap();
        for client in [&mut owner, &mut waiter] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        let text_fields = |body: &[u8]| {
            let column_count = u16::from_be_bytes(body[..2].try_into().unwrap()) as usize;
            let mut offset = 2;
            (0..column_count)
                .map(|_| {
                    let length = i32::from_be_bytes(body[offset..offset + 4].try_into().unwrap());
                    assert!(length >= 0, "unexpected NULL in RETURNING row");
                    offset += 4;
                    let end = offset + length as usize;
                    let field = String::from_utf8(body[offset..end].to_vec()).unwrap();
                    offset = end;
                    field
                })
                .collect::<Vec<_>>()
        };

        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        let update = query(
            &mut owner,
            "UPDATE wire_delete_targets SET value = 10 WHERE tenant_id = 1 AND id = 1 AND value = 0",
        );
        assert!(update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let insert = query(
            &mut owner,
            "INSERT INTO wire_delete_targets VALUES (1, 3, 0)",
        );
        assert!(insert
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 1")));

        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "DELETE FROM wire_delete_targets WHERE value = 0 RETURNING tenant_id, id, value",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut owner, "COMMIT").last().unwrap().1, [b'I']);
        let (mut waiter, deleted) = worker.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(deleted.last().unwrap().1, [b'T']);
        assert!(deleted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));
        let returned_rows = deleted
            .iter()
            .filter(|(kind, _)| *kind == b'D')
            .map(|(_, body)| body)
            .collect::<Vec<_>>();
        assert_eq!(returned_rows.len(), 1);
        assert_eq!(text_fields(returned_rows[0]), vec!["1", "2", "0"]);
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let update = query(
            &mut owner,
            "UPDATE wire_delete_targets SET value = 10 WHERE tenant_id = 1 AND id = 3 AND value = 0",
        );
        assert!(update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "DELETE FROM wire_delete_targets WHERE tenant_id = 1 AND id = 3 AND value = 0 RETURNING tenant_id, id, value",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut owner, "ROLLBACK").last().unwrap().1, [b'I']);
        let (mut waiter, rolled_back_delete) = worker.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(rolled_back_delete.last().unwrap().1, [b'T']);
        assert!(rolled_back_delete
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));
        let returned = rolled_back_delete
            .iter()
            .find(|(kind, _)| *kind == b'D')
            .expect("DELETE RETURNING should return the row after owner rollback");
        assert_eq!(text_fields(&returned.1), vec!["1", "3", "0"]);
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        let seed = query(
            &mut owner,
            "INSERT INTO wire_delete_targets VALUES (1, 4, 0), (1, 5, 0)",
        );
        assert!(seed
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 2")));
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        let update = query(
            &mut owner,
            "UPDATE wire_delete_targets SET value = 10 WHERE tenant_id = 1 AND id IN (4, 5) AND value = 0",
        );
        assert!(update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 2")));
        let insert = query(
            &mut owner,
            "INSERT INTO wire_delete_targets VALUES (1, 6, 0)",
        );
        assert!(insert
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 1")));
        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "DELETE FROM wire_delete_targets WHERE value = 0 RETURNING tenant_id, id, value",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut owner, "COMMIT").last().unwrap().1, [b'I']);
        let (mut waiter, empty_delete) = worker.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(empty_delete.last().unwrap().1, [b'T']);
        assert!(empty_delete
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 0")));
        assert!(!empty_delete.iter().any(|(kind, _)| *kind == b'D'));
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        let seed = query(
            &mut owner,
            "INSERT INTO wire_delete_targets VALUES (1, 7, 0), (1, 8, 0), (1, 9, 0)",
        );
        assert!(seed
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 3")));
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        let update = query(
            &mut owner,
            "UPDATE wire_delete_targets SET value = 10 WHERE tenant_id = 1 AND id = 7 AND value = 0",
        );
        assert!(update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "DELETE FROM wire_delete_targets WHERE tenant_id = 1 AND id IN (7, 8, 9) AND value = 0 RETURNING tenant_id, id, value",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut owner, "COMMIT").last().unwrap().1, [b'I']);
        let (mut waiter, multiple_delete) = worker.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(multiple_delete.last().unwrap().1, [b'T']);
        assert!(multiple_delete
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 2")));
        let returned_rows = multiple_delete
            .iter()
            .filter(|(kind, _)| *kind == b'D')
            .map(|(_, body)| text_fields(body))
            .collect::<Vec<_>>();
        assert_eq!(
            returned_rows,
            vec![vec!["1", "8", "0"], vec!["1", "9", "0"]]
        );
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        owner.shutdown(std::net::Shutdown::Both).unwrap();
        waiter.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        let table = qdb_storage::open_table(&root, "wire_delete_targets").unwrap();
        assert_eq!(
            table.columns[0],
            vec![
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(1)
            ]
        );
        assert_eq!(
            table.columns[1],
            vec![
                Scalar::Long(1),
                Scalar::Long(4),
                Scalar::Long(5),
                Scalar::Long(6),
                Scalar::Long(7)
            ]
        );
        assert_eq!(
            table.columns[2],
            vec![
                Scalar::Long(10),
                Scalar::Long(10),
                Scalar::Long(10),
                Scalar::Long(0),
                Scalar::Long(10)
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-chain-snapshot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_chain_snapshot (id bigint PRIMARY KEY)",
        )
        .unwrap();
        crate::crud::execute(&root, "INSERT INTO wire_chain_snapshot VALUES (1)").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut reader, _) = listener.accept().unwrap();
            let (mut writer, _) = listener.accept().unwrap();
            let reader_root = server_root.clone();
            let writer_root = server_root.clone();
            let reader_server = thread::spawn(move || connection_loop(&mut reader, &reader_root));
            let writer_server = thread::spawn(move || connection_loop(&mut writer, &writer_root));
            reader_server.join().unwrap().unwrap();
            let (mut reopened, _) = listener.accept().unwrap();
            let reopened_server =
                thread::spawn(move || connection_loop(&mut reopened, &server_root));
            reopened_server.join().unwrap().unwrap();
            writer_server.join().unwrap().unwrap();
        });
        let mut reader = TcpStream::connect(address).unwrap();
        let mut writer = TcpStream::connect(address).unwrap();
        for client in [&mut reader, &mut writer] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        let selected_ids = |messages: &[(u8, Vec<u8>)]| {
            messages
                .iter()
                .filter(|(kind, _)| *kind == b'D')
                .map(|(_, body)| body[6..].to_vec())
                .collect::<Vec<_>>()
        };
        let selected_scalar = |messages: &[(u8, Vec<u8>)]| {
            messages
                .iter()
                .filter(|(kind, _)| *kind == b'D')
                .map(|(_, body)| body[6..].to_vec())
                .next()
                .expect("scalar query should return one DataRow")
        };

        assert_eq!(
            query(
                &mut reader,
                "BEGIN ISOLATION LEVEL SERIALIZABLE READ ONLY DEFERRABLE"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let initial_snapshot = query(
            &mut reader,
            "SELECT id FROM wire_chain_snapshot ORDER BY id",
        );
        assert_eq!(initial_snapshot.last().unwrap().1, [b'T']);
        assert_eq!(selected_ids(&initial_snapshot), [b"1".to_vec()]);
        let initial_timestamp = query(&mut reader, "SELECT current_timestamp");
        assert_eq!(initial_timestamp.last().unwrap().1, [b'T']);
        let initial_timestamp_value = selected_scalar(&initial_timestamp);
        std::thread::sleep(std::time::Duration::from_millis(10));
        let stable_initial_now = query(&mut reader, "SELECT now()");
        assert_eq!(stable_initial_now.last().unwrap().1, [b'T']);
        assert_eq!(
            selected_scalar(&stable_initial_now),
            initial_timestamp_value
        );
        let initial_timestamp_from_table = query(
            &mut reader,
            "SELECT current_timestamp FROM wire_chain_snapshot LIMIT 1",
        );
        assert_eq!(initial_timestamp_from_table.last().unwrap().1, [b'T']);
        assert_eq!(
            selected_scalar(&initial_timestamp_from_table),
            initial_timestamp_value
        );

        let inserted = query(&mut writer, "INSERT INTO wire_chain_snapshot VALUES (2)");
        assert_eq!(inserted.last().unwrap().1, [b'I']);
        assert!(inserted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 1")));

        let chained = query(&mut reader, "COMMIT AND CHAIN");
        assert_eq!(chained.last().unwrap().1, [b'T']);
        assert!(chained
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));
        let successor_timestamp = query(&mut reader, "SELECT current_timestamp");
        assert_eq!(successor_timestamp.last().unwrap().1, [b'T']);
        let successor_timestamp_value = selected_scalar(&successor_timestamp);
        assert_ne!(successor_timestamp_value, initial_timestamp_value);
        let later_insert = query(&mut writer, "INSERT INTO wire_chain_snapshot VALUES (3)");
        assert_eq!(later_insert.last().unwrap().1, [b'I']);
        std::thread::sleep(std::time::Duration::from_millis(10));
        let stable_successor_now = query(&mut reader, "SELECT now()");
        assert_eq!(stable_successor_now.last().unwrap().1, [b'T']);
        assert_eq!(
            selected_scalar(&stable_successor_now),
            successor_timestamp_value
        );
        let successor_timestamp_from_table = query(
            &mut reader,
            "SELECT current_timestamp FROM wire_chain_snapshot LIMIT 1",
        );
        assert_eq!(successor_timestamp_from_table.last().unwrap().1, [b'T']);
        assert_eq!(
            selected_scalar(&successor_timestamp_from_table),
            successor_timestamp_value
        );

        let successor_snapshot = query(
            &mut reader,
            "SELECT id FROM wire_chain_snapshot ORDER BY id",
        );
        assert_eq!(successor_snapshot.last().unwrap().1, [b'T']);
        assert_eq!(
            selected_ids(&successor_snapshot),
            [b"1".to_vec(), b"2".to_vec()]
        );

        for (setting, expected) in [
            ("transaction_isolation", b"serializable".as_slice()),
            ("transaction_read_only", b"on".as_slice()),
            ("transaction_deferrable", b"on".as_slice()),
        ] {
            let shown = query(&mut reader, &format!("SHOW {setting}"));
            assert_eq!(shown.last().unwrap().1, [b'T'], "SHOW {setting}");
            assert!(shown.iter().any(|(kind, body)| *kind == b'D'
                && body.windows(expected.len()).any(|value| value == expected)));
        }

        let stable_successor_snapshot = query(
            &mut reader,
            "SELECT id FROM wire_chain_snapshot ORDER BY id",
        );
        assert_eq!(stable_successor_snapshot.last().unwrap().1, [b'T']);
        assert_eq!(
            selected_ids(&stable_successor_snapshot),
            [b"1".to_vec(), b"2".to_vec()]
        );

        assert_eq!(query(&mut writer, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut writer, "INSERT INTO wire_chain_snapshot VALUES (4)")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let (chain_started, chain_started_receive) = std::sync::mpsc::channel();
        let (chain_finished, chain_finished_receive) = std::sync::mpsc::channel();
        let chained_query = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(&mut body, "COMMIT AND CHAIN");
            send_message(&mut reader, b'Q', &body).unwrap();
            chain_started.send(()).unwrap();
            let response = read_until_ready(&mut reader);
            chain_finished.send(()).unwrap();
            (reader, response)
        });
        chain_started_receive.recv().unwrap();
        assert!(matches!(
            chain_finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut writer, "COMMIT").last().unwrap().1, [b'I']);
        let (mut reader, waited_chain) = chained_query.join().unwrap();
        chain_finished_receive.recv().unwrap();
        assert_eq!(waited_chain.last().unwrap().1, [b'T']);
        assert!(waited_chain
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));
        let waited_snapshot = query(
            &mut reader,
            "SELECT id FROM wire_chain_snapshot ORDER BY id",
        );
        assert_eq!(waited_snapshot.last().unwrap().1, [b'T']);
        assert_eq!(
            selected_ids(&waited_snapshot),
            [b"1".to_vec(), b"2".to_vec(), b"3".to_vec(), b"4".to_vec()]
        );

        assert_eq!(query(&mut writer, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut writer, "INSERT INTO wire_chain_snapshot VALUES (5)")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let (rollback_chain_started, rollback_chain_started_receive) = std::sync::mpsc::channel();
        let (rollback_chain_finished, rollback_chain_finished_receive) = std::sync::mpsc::channel();
        let rollback_chained_query = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(&mut body, "COMMIT AND CHAIN");
            send_message(&mut reader, b'Q', &body).unwrap();
            rollback_chain_started.send(()).unwrap();
            let response = read_until_ready(&mut reader);
            rollback_chain_finished.send(()).unwrap();
            (reader, response)
        });
        rollback_chain_started_receive.recv().unwrap();
        assert!(matches!(
            rollback_chain_finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut writer, "ROLLBACK").last().unwrap().1, [b'I']);
        let (mut reader, rolled_back_wait_chain) = rollback_chained_query.join().unwrap();
        rollback_chain_finished_receive.recv().unwrap();
        assert_eq!(rolled_back_wait_chain.last().unwrap().1, [b'T']);
        assert!(rolled_back_wait_chain
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));
        let after_writer_rollback = query(
            &mut reader,
            "SELECT id FROM wire_chain_snapshot ORDER BY id",
        );
        assert_eq!(after_writer_rollback.last().unwrap().1, [b'T']);
        assert_eq!(
            selected_ids(&after_writer_rollback),
            [b"1".to_vec(), b"2".to_vec(), b"3".to_vec(), b"4".to_vec()]
        );
        let before_rollback_chain = query(&mut reader, "SELECT current_timestamp");
        let before_rollback_chain_value = selected_scalar(&before_rollback_chain);
        std::thread::sleep(std::time::Duration::from_millis(10));
        let rollback_chain = query(&mut reader, "ROLLBACK AND CHAIN");
        assert_eq!(rollback_chain.last().unwrap().1, [b'T']);
        assert!(rollback_chain
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));
        let rollback_successor_timestamp = query(&mut reader, "SELECT current_timestamp");
        assert_eq!(rollback_successor_timestamp.last().unwrap().1, [b'T']);
        let rollback_successor_timestamp_value = selected_scalar(&rollback_successor_timestamp);
        assert_ne!(
            rollback_successor_timestamp_value,
            before_rollback_chain_value
        );
        let rollback_successor_later_insert =
            query(&mut writer, "INSERT INTO wire_chain_snapshot VALUES (6)");
        assert_eq!(rollback_successor_later_insert.last().unwrap().1, [b'I']);
        let rollback_successor_later_update = query(
            &mut writer,
            "UPDATE wire_chain_snapshot SET id = 10 WHERE id = 1",
        );
        assert_eq!(rollback_successor_later_update.last().unwrap().1, [b'I']);
        assert!(rollback_successor_later_update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        std::thread::sleep(std::time::Duration::from_millis(10));
        let stable_rollback_successor_now = query(&mut reader, "SELECT now()");
        assert_eq!(stable_rollback_successor_now.last().unwrap().1, [b'T']);
        assert_eq!(
            selected_scalar(&stable_rollback_successor_now),
            rollback_successor_timestamp_value
        );
        let rollback_successor_timestamp_from_table = query(
            &mut reader,
            "SELECT current_timestamp FROM wire_chain_snapshot LIMIT 1",
        );
        assert_eq!(
            rollback_successor_timestamp_from_table.last().unwrap().1,
            [b'T']
        );
        assert_eq!(
            selected_scalar(&rollback_successor_timestamp_from_table),
            rollback_successor_timestamp_value
        );
        let rollback_successor_snapshot = query(
            &mut reader,
            "SELECT id FROM wire_chain_snapshot ORDER BY id",
        );
        assert_eq!(rollback_successor_snapshot.last().unwrap().1, [b'T']);
        assert_eq!(
            selected_ids(&rollback_successor_snapshot),
            [b"1".to_vec(), b"2".to_vec(), b"3".to_vec(), b"4".to_vec()]
        );
        let rollback_successor_old_key = query(
            &mut reader,
            "SELECT id FROM wire_chain_snapshot WHERE id = 1",
        );
        assert_eq!(rollback_successor_old_key.last().unwrap().1, [b'T']);
        assert_eq!(selected_ids(&rollback_successor_old_key), [b"1".to_vec()]);
        let first_commit_chain = query(&mut reader, "COMMIT AND CHAIN");
        assert_eq!(first_commit_chain.last().unwrap().1, [b'T']);
        assert!(first_commit_chain
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));
        let first_commit_chain_timestamp = query(&mut reader, "SELECT current_timestamp");
        let first_commit_chain_timestamp_value = selected_scalar(&first_commit_chain_timestamp);
        assert_ne!(
            first_commit_chain_timestamp_value,
            rollback_successor_timestamp_value
        );
        let commit_successor_later_update = query(
            &mut writer,
            "UPDATE wire_chain_snapshot SET id = 20 WHERE id = 2",
        );
        assert_eq!(commit_successor_later_update.last().unwrap().1, [b'I']);
        assert!(commit_successor_later_update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let commit_successor_old_key = query(
            &mut reader,
            "SELECT id FROM wire_chain_snapshot WHERE id = 2",
        );
        assert_eq!(commit_successor_old_key.last().unwrap().1, [b'T']);
        assert_eq!(selected_ids(&commit_successor_old_key), [b"2".to_vec()]);
        std::thread::sleep(std::time::Duration::from_millis(10));
        let second_commit_chain = query(&mut reader, "COMMIT AND CHAIN");
        assert_eq!(second_commit_chain.last().unwrap().1, [b'T']);
        assert!(second_commit_chain
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("COMMIT")));
        let second_commit_chain_timestamp = query(&mut reader, "SELECT current_timestamp");
        assert_eq!(second_commit_chain_timestamp.last().unwrap().1, [b'T']);
        let committed_new_key = query(
            &mut reader,
            "SELECT id FROM wire_chain_snapshot WHERE id = 20",
        );
        assert_eq!(committed_new_key.last().unwrap().1, [b'T']);
        assert_eq!(selected_ids(&committed_new_key), [b"20".to_vec()]);
        let committed_old_key = query(
            &mut reader,
            "SELECT id FROM wire_chain_snapshot WHERE id = 2",
        );
        assert_eq!(committed_old_key.last().unwrap().1, [b'T']);
        assert!(selected_ids(&committed_old_key).is_empty());
        let second_commit_chain_timestamp_value = selected_scalar(&second_commit_chain_timestamp);
        assert_ne!(
            second_commit_chain_timestamp_value,
            first_commit_chain_timestamp_value
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
        let stable_second_commit_chain_now = query(&mut reader, "SELECT now()");
        assert_eq!(stable_second_commit_chain_now.last().unwrap().1, [b'T']);
        assert_eq!(
            selected_scalar(&stable_second_commit_chain_now),
            second_commit_chain_timestamp_value
        );
        assert_eq!(query(&mut reader, "COMMIT").last().unwrap().1, [b'I']);
        assert_eq!(query(&mut reader, "BEGIN").last().unwrap().1, [b'T']);
        let normal_begin_new_key = query(
            &mut reader,
            "SELECT id FROM wire_chain_snapshot WHERE id = 20",
        );
        assert_eq!(normal_begin_new_key.last().unwrap().1, [b'T']);
        assert_eq!(selected_ids(&normal_begin_new_key), [b"20".to_vec()]);
        let normal_begin_old_key = query(
            &mut reader,
            "SELECT id FROM wire_chain_snapshot WHERE id = 2",
        );
        assert_eq!(normal_begin_old_key.last().unwrap().1, [b'T']);
        assert!(selected_ids(&normal_begin_old_key).is_empty());
        assert_eq!(query(&mut reader, "ROLLBACK").last().unwrap().1, [b'I']);

        reader.shutdown(std::net::Shutdown::Both).unwrap();
        drop(reader);
        let mut reopened = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        reopened.write_all(&packet).unwrap();
        read_until_ready(&mut reopened);
        let reopened_new_key = query(
            &mut reopened,
            "SELECT id FROM wire_chain_snapshot WHERE id = 20",
        );
        assert_eq!(reopened_new_key.last().unwrap().1, [b'I']);
        assert_eq!(selected_ids(&reopened_new_key), [b"20".to_vec()]);
        let reopened_old_key = query(
            &mut reopened,
            "SELECT id FROM wire_chain_snapshot WHERE id = 2",
        );
        assert_eq!(reopened_old_key.last().unwrap().1, [b'I']);
        assert!(selected_ids(&reopened_old_key).is_empty());

        reopened.shutdown(std::net::Shutdown::Both).unwrap();
        writer.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repeatable_read_multirow_update_returning_wait_is_atomic_over_wire() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!(
                "qdb-pg-wire-repeatable-update-{}",
                std::process::id()
            ));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_repeatable_update (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "INSERT INTO wire_repeatable_update VALUES (1, 0), (2, 0)",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut owner, _) = listener.accept().unwrap();
            let (mut waiter, _) = listener.accept().unwrap();
            let owner_root = server_root.clone();
            let owner_server = thread::spawn(move || connection_loop(&mut owner, &owner_root));
            let waiter_server = thread::spawn(move || connection_loop(&mut waiter, &server_root));
            owner_server.join().unwrap().unwrap();
            waiter_server.join().unwrap().unwrap();
        });
        let mut owner = TcpStream::connect(address).unwrap();
        let mut waiter = TcpStream::connect(address).unwrap();
        for client in [&mut owner, &mut waiter] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        let text_fields = |body: &[u8]| {
            let column_count = u16::from_be_bytes(body[..2].try_into().unwrap()) as usize;
            let mut offset = 2;
            (0..column_count)
                .map(|_| {
                    let length = i32::from_be_bytes(body[offset..offset + 4].try_into().unwrap());
                    assert!(length >= 0, "unexpected NULL in RETURNING row");
                    offset += 4;
                    let end = offset + length as usize;
                    let field = String::from_utf8(body[offset..end].to_vec()).unwrap();
                    offset = end;
                    field
                })
                .collect::<Vec<_>>()
        };

        let begun = query(&mut waiter, "BEGIN ISOLATION LEVEL REPEATABLE READ");
        assert_eq!(begun.last().unwrap().1, [b'T']);
        let snapshot = query(&mut waiter, "SELECT count(*) FROM wire_repeatable_update");
        let row = snapshot
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("snapshot query should return a DataRow");
        assert_eq!(&row[6..], b"2");

        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        let owner_update = query(
            &mut owner,
            "UPDATE wire_repeatable_update SET value = 10 WHERE id = 1",
        );
        assert_eq!(owner_update.last().unwrap().1, [b'T']);
        assert!(owner_update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let waiter_update = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "UPDATE wire_repeatable_update SET value = 20 WHERE id IN (1, 2) RETURNING id, value",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut owner, "COMMIT").last().unwrap().1, [b'I']);
        let (mut waiter, conflict) = waiter_update.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(conflict.last().unwrap().1, [b'E']);
        assert!(conflict.iter().all(|(kind, _)| *kind != b'D'));
        let error = conflict
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C40001\0".len())
            .any(|field| field == b"C40001\0"));
        let aborted = query(&mut waiter, "SELECT count(*) FROM wire_repeatable_update");
        assert_eq!(aborted.last().unwrap().1, [b'E']);
        let error = aborted
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C25P02\0".len())
            .any(|field| field == b"C25P02\0"));
        assert_eq!(query(&mut waiter, "ROLLBACK").last().unwrap().1, [b'I']);

        let owner_value = query(
            &mut waiter,
            "SELECT value FROM wire_repeatable_update WHERE id = 1",
        );
        let row = owner_value
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("committed owner value should be visible after rollback");
        assert_eq!(&row[6..], b"10");
        let untouched_value = query(
            &mut waiter,
            "SELECT value FROM wire_repeatable_update WHERE id = 2",
        );
        let row = untouched_value
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("the other update target should remain unchanged after abort");
        assert_eq!(&row[6..], b"0");
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let retry = query(
            &mut waiter,
            "UPDATE wire_repeatable_update SET value = 20 WHERE id = 2 RETURNING id, value",
        );
        assert_eq!(retry.last().unwrap().1, [b'T']);
        assert!(retry
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let returned = retry
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("the retry should return its updated row");
        assert_eq!(&returned[6..7], b"2");
        assert_eq!(&returned[11..13], b"20");
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        let reset = query(&mut owner, "UPDATE wire_repeatable_update SET value = 0");
        assert!(reset
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 2")));
        assert_eq!(
            query(&mut waiter, "BEGIN ISOLATION LEVEL REPEATABLE READ")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let snapshot = query(&mut waiter, "SELECT count(*) FROM wire_repeatable_update");
        let row = snapshot
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("rollback scenario snapshot should return a DataRow");
        assert_eq!(&row[6..], b"2");
        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        let owner_update = query(
            &mut owner,
            "UPDATE wire_repeatable_update SET value = 10 WHERE id = 1",
        );
        assert!(owner_update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));

        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let waiter_update = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "UPDATE wire_repeatable_update SET value = 20 WHERE id IN (1, 2) RETURNING id, value",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut owner, "ROLLBACK").last().unwrap().1, [b'I']);
        let (mut waiter, rolled_back) = waiter_update.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(rolled_back.last().unwrap().1, [b'T']);
        assert!(rolled_back
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 2")));
        let returned_rows = rolled_back
            .iter()
            .filter(|(kind, _)| *kind == b'D')
            .map(|(_, body)| text_fields(body))
            .collect::<Vec<_>>();
        assert_eq!(
            returned_rows,
            vec![
                vec!["1".to_owned(), "20".to_owned()],
                vec!["2".to_owned(), "20".to_owned()]
            ]
        );
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        owner.shutdown(std::net::Shutdown::Both).unwrap();
        waiter.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        let table = qdb_storage::open_table(&root, "wire_repeatable_update").unwrap();
        assert_eq!(table.columns[0], vec![Scalar::Long(1), Scalar::Long(2)]);
        assert_eq!(table.columns[1], vec![Scalar::Long(20), Scalar::Long(20)]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repeatable_read_multirow_delete_returning_wait_is_atomic_over_wire() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!(
                "qdb-pg-wire-repeatable-delete-{}",
                std::process::id()
            ));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_repeatable_delete (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "INSERT INTO wire_repeatable_delete VALUES (1, 0), (2, 0)",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut owner, _) = listener.accept().unwrap();
            let (mut waiter, _) = listener.accept().unwrap();
            let owner_root = server_root.clone();
            let owner_server = thread::spawn(move || connection_loop(&mut owner, &owner_root));
            let waiter_server = thread::spawn(move || connection_loop(&mut waiter, &server_root));
            owner_server.join().unwrap().unwrap();
            waiter_server.join().unwrap().unwrap();
        });
        let mut owner = TcpStream::connect(address).unwrap();
        let mut waiter = TcpStream::connect(address).unwrap();
        for client in [&mut owner, &mut waiter] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };

        let text_fields = |body: &[u8]| {
            let column_count = u16::from_be_bytes(body[..2].try_into().unwrap()) as usize;
            let mut offset = 2;
            (0..column_count)
                .map(|_| {
                    let length = i32::from_be_bytes(body[offset..offset + 4].try_into().unwrap());
                    assert!(length >= 0, "unexpected NULL in RETURNING row");
                    offset += 4;
                    let end = offset + length as usize;
                    let field = String::from_utf8(body[offset..end].to_vec()).unwrap();
                    offset = end;
                    field
                })
                .collect::<Vec<_>>()
        };

        let begun = query(&mut waiter, "BEGIN ISOLATION LEVEL REPEATABLE READ");
        assert_eq!(begun.last().unwrap().1, [b'T']);
        let snapshot = query(&mut waiter, "SELECT count(*) FROM wire_repeatable_delete");
        let row = snapshot
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("snapshot query should return a DataRow");
        assert_eq!(&row[6..], b"2");

        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        let owner_update = query(
            &mut owner,
            "DELETE FROM wire_repeatable_delete WHERE id = 1",
        );
        assert_eq!(owner_update.last().unwrap().1, [b'T']);
        assert!(owner_update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));

        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let waiter_update = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "DELETE FROM wire_repeatable_delete WHERE id IN (1, 2) RETURNING id, value",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut owner, "COMMIT").last().unwrap().1, [b'I']);
        let (mut waiter, conflict) = waiter_update.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(conflict.last().unwrap().1, [b'E']);
        assert!(conflict.iter().all(|(kind, _)| *kind != b'D'));
        let error = conflict
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C40001\0".len())
            .any(|field| field == b"C40001\0"));
        let aborted = query(&mut waiter, "SELECT count(*) FROM wire_repeatable_delete");
        assert_eq!(aborted.last().unwrap().1, [b'E']);
        let error = aborted
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C25P02\0".len())
            .any(|field| field == b"C25P02\0"));
        assert_eq!(query(&mut waiter, "ROLLBACK").last().unwrap().1, [b'I']);

        let visible = query(&mut waiter, "SELECT count(*) FROM wire_repeatable_delete");
        let row = visible
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("committed owner value should be visible after rollback");
        assert_eq!(&row[6..], b"1");
        let remaining = query(&mut waiter, "SELECT id FROM wire_repeatable_delete");
        let row = remaining
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("the non-conflicting target should survive the failed statement");
        assert_eq!(&row[6..], b"2");
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let retry = query(
            &mut waiter,
            "DELETE FROM wire_repeatable_delete WHERE id = 2 RETURNING id, value",
        );
        assert_eq!(retry.last().unwrap().1, [b'T']);
        assert!(retry
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));
        let returned = retry
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("the retry should return its deleted row");
        assert_eq!(&returned[6..7], b"2");
        assert_eq!(&returned[11..12], b"0");
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        let owner_insert = query(
            &mut owner,
            "INSERT INTO wire_repeatable_delete VALUES (1, 0), (2, 0)",
        );
        assert!(owner_insert
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 2")));
        assert_eq!(
            query(&mut waiter, "BEGIN ISOLATION LEVEL REPEATABLE READ")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let snapshot = query(&mut waiter, "SELECT count(*) FROM wire_repeatable_delete");
        let row = snapshot
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("rollback scenario snapshot should return a DataRow");
        assert_eq!(&row[6..], b"2");
        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        let owner_delete = query(
            &mut owner,
            "DELETE FROM wire_repeatable_delete WHERE id = 1",
        );
        assert!(owner_delete
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));

        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let waiter_delete = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "DELETE FROM wire_repeatable_delete WHERE id IN (1, 2) RETURNING id, value",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut owner, "ROLLBACK").last().unwrap().1, [b'I']);
        let (mut waiter, rolled_back) = waiter_delete.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(rolled_back.last().unwrap().1, [b'T']);
        assert!(rolled_back
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 2")));
        let returned_rows = rolled_back
            .iter()
            .filter(|(kind, _)| *kind == b'D')
            .map(|(_, body)| text_fields(body))
            .collect::<Vec<_>>();
        assert_eq!(
            returned_rows,
            vec![
                vec!["1".to_owned(), "0".to_owned()],
                vec!["2".to_owned(), "0".to_owned()]
            ]
        );
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        owner.shutdown(std::net::Shutdown::Both).unwrap();
        waiter.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        let table = qdb_storage::open_table(&root, "wire_repeatable_delete").unwrap();
        assert_eq!(table.columns[0], Vec::<Scalar>::new());
        assert_eq!(table.columns[1], Vec::<Scalar>::new());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn repeatable_read_delete_wait_fails_if_target_changed_over_wire() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!(
                "qdb-pg-wire-repeatable-delete-changed-{}",
                std::process::id()
            ));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_repeatable_delete_changed (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "INSERT INTO wire_repeatable_delete_changed VALUES (1, 0)",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut owner, _) = listener.accept().unwrap();
            let (mut waiter, _) = listener.accept().unwrap();
            let owner_root = server_root.clone();
            let owner_server = thread::spawn(move || connection_loop(&mut owner, &owner_root));
            let waiter_server = thread::spawn(move || connection_loop(&mut waiter, &server_root));
            owner_server.join().unwrap().unwrap();
            waiter_server.join().unwrap().unwrap();
        });
        let mut owner = TcpStream::connect(address).unwrap();
        let mut waiter = TcpStream::connect(address).unwrap();
        for client in [&mut owner, &mut waiter] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };

        let begun = query(&mut waiter, "BEGIN ISOLATION LEVEL REPEATABLE READ");
        assert_eq!(begun.last().unwrap().1, [b'T']);
        let snapshot = query(
            &mut waiter,
            "SELECT value FROM wire_repeatable_delete_changed WHERE id = 1",
        );
        let row = snapshot
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("snapshot query should return a DataRow");
        assert_eq!(&row[6..], b"0");

        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        let owner_update = query(
            &mut owner,
            "UPDATE wire_repeatable_delete_changed SET value = 10 WHERE id = 1 AND value = 0",
        );
        assert_eq!(owner_update.last().unwrap().1, [b'T']);
        assert!(owner_update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));

        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let waiter_update = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "DELETE FROM wire_repeatable_delete_changed WHERE id = 1 AND value >= 0",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        assert_eq!(query(&mut owner, "COMMIT").last().unwrap().1, [b'I']);
        let (mut waiter, conflict) = waiter_update.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(conflict.last().unwrap().1, [b'E']);
        let error = conflict
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C40001\0".len())
            .any(|field| field == b"C40001\0"));
        let aborted = query(
            &mut waiter,
            "SELECT count(*) FROM wire_repeatable_delete_changed",
        );
        assert_eq!(aborted.last().unwrap().1, [b'E']);
        let error = aborted
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C25P02\0".len())
            .any(|field| field == b"C25P02\0"));
        assert_eq!(query(&mut waiter, "ROLLBACK").last().unwrap().1, [b'I']);

        let visible = query(
            &mut waiter,
            "SELECT value FROM wire_repeatable_delete_changed WHERE id = 1",
        );
        let row = visible
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("committed owner value should be visible after rollback");
        assert_eq!(&row[6..], b"10");
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let retry = query(
            &mut waiter,
            "DELETE FROM wire_repeatable_delete_changed WHERE id = 1 AND value >= 0",
        );
        assert_eq!(retry.last().unwrap().1, [b'T']);
        assert!(retry
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        owner.shutdown(std::net::Shutdown::Both).unwrap();
        waiter.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        let table = qdb_storage::open_table(&root, "wire_repeatable_delete_changed").unwrap();
        assert_eq!(table.columns[0], Vec::<Scalar>::new());
        assert_eq!(table.columns[1], Vec::<Scalar>::new());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unique_update_conflicts_with_concurrent_insert_over_postgres_wire() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-wire-update-insert-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_update_insert (id bigint PRIMARY KEY, code bigint UNIQUE, value text NOT NULL)",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "INSERT INTO wire_update_insert VALUES (1, 41, 'first'), (3, 43, 'third')",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_update_insert_composite (id bigint PRIMARY KEY, tenant_id bigint NOT NULL, code bigint NOT NULL, value text NOT NULL, UNIQUE (tenant_id, code))",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "INSERT INTO wire_update_insert_composite VALUES (1, 5, 4, 'first'), (2, 6, 5, 'second'), (3, 5, 7, 'owner')",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_deferred_unique_update (id bigint PRIMARY KEY, code bigint, value text NOT NULL, CONSTRAINT wire_deferred_unique_update_code_key UNIQUE (code) DEFERRABLE INITIALLY DEFERRED)",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "INSERT INTO wire_deferred_unique_update VALUES (1, 1, 'first'), (2, 2, 'second')",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut owner, _) = listener.accept().unwrap();
            let (mut waiter, _) = listener.accept().unwrap();
            let owner_root = server_root.clone();
            let owner_server = thread::spawn(move || connection_loop(&mut owner, &owner_root));
            let waiter_server = thread::spawn(move || connection_loop(&mut waiter, &server_root));
            owner_server.join().unwrap().unwrap();
            waiter_server.join().unwrap().unwrap();
        });
        let mut owner = TcpStream::connect(address).unwrap();
        let mut waiter = TcpStream::connect(address).unwrap();
        for client in [&mut owner, &mut waiter] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        let text_fields = |body: &[u8]| {
            let column_count = u16::from_be_bytes(body[..2].try_into().unwrap()) as usize;
            let mut offset = 2;
            (0..column_count)
                .map(|_| {
                    let length = i32::from_be_bytes(body[offset..offset + 4].try_into().unwrap());
                    assert!(length >= 0, "unexpected NULL in RETURNING row");
                    offset += 4;
                    let end = offset + length as usize;
                    let field = String::from_utf8(body[offset..end].to_vec()).unwrap();
                    offset = end;
                    field
                })
                .collect::<Vec<_>>()
        };
        let begin = query(&mut owner, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);
        let begin = query(&mut waiter, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);

        let update = query(
            &mut owner,
            "UPDATE wire_update_insert SET code = 42 WHERE id = 1",
        );
        assert_eq!(update.last().unwrap().1, [b'T']);
        assert!(update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));

        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let waiter_query = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "INSERT INTO wire_update_insert VALUES (2, 42, 'waiting_insert')",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        let committed = query(&mut owner, "COMMIT");
        assert_eq!(committed.last().unwrap().1, [b'I']);
        let (mut waiter, conflict) = waiter_query.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(conflict.last().unwrap().1, [b'E']);
        let error = conflict
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        let rollback = query(&mut waiter, "ROLLBACK");
        assert_eq!(rollback.last().unwrap().1, [b'I']);

        let begin = query(&mut owner, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);
        let begin = query(&mut waiter, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);
        let update = query(
            &mut owner,
            "UPDATE wire_update_insert SET code = 44 WHERE id = 3",
        );
        assert_eq!(update.last().unwrap().1, [b'T']);

        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let waiter_query = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "INSERT INTO wire_update_insert VALUES (4, 44, 'after_rollback')",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        let rolled_back = query(&mut owner, "ROLLBACK");
        assert_eq!(rolled_back.last().unwrap().1, [b'I']);
        let (mut waiter, inserted) = waiter_query.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(inserted.last().unwrap().1, [b'T']);
        assert!(inserted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 1")));
        let committed = query(&mut waiter, "COMMIT");
        assert_eq!(committed.last().unwrap().1, [b'I']);

        let more_rows = query(
            &mut owner,
            "INSERT INTO wire_update_insert VALUES (5, 4, 'fifth'), (6, 5, 'sixth'), (7, 7, 'seventh')",
        );
        assert!(more_rows
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 3")));
        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let owner_update = query(
            &mut owner,
            "UPDATE wire_update_insert SET code = 45 WHERE id = 7",
        );
        assert!(owner_update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        assert_eq!(
            query(&mut waiter, "SAVEPOINT unique_attempt")
                .last()
                .unwrap()
                .1,
            [b'T']
        );

        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let waiter_update = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "UPDATE wire_update_insert SET code = 45 WHERE id IN (5, 6) RETURNING id, code",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(response.clone()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        match finished_receive.recv_timeout(std::time::Duration::from_millis(100)) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Ok(response) => panic!("UPDATE finished before the owner committed: {response:?}"),
            Err(error) => panic!("waiter response channel failed: {error}"),
        }
        assert_eq!(query(&mut owner, "COMMIT").last().unwrap().1, [b'I']);
        let (mut waiter, conflict) = waiter_update.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(conflict.last().unwrap().1, [b'E']);
        assert!(conflict.iter().all(|(kind, _)| *kind != b'D'));
        let error = conflict
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(
            query(&mut waiter, "ROLLBACK TO SAVEPOINT unique_attempt")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        for (id, expected_code) in [(5, "4"), (6, "5")] {
            let visible = query(
                &mut waiter,
                &format!("SELECT code FROM wire_update_insert WHERE id = {id}"),
            );
            let row = visible
                .iter()
                .find_map(|(kind, body)| (*kind == b'D').then_some(body))
                .expect("failed update should leave every target row visible");
            assert_eq!(&row[6..], expected_code.as_bytes());
        }
        let retry = query(
            &mut waiter,
            "UPDATE wire_update_insert SET value = 'retried' WHERE id IN (5, 6) RETURNING id, code",
        );
        assert!(retry
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 2")));
        let returned_rows = retry
            .iter()
            .filter(|(kind, _)| *kind == b'D')
            .map(|(_, body)| {
                let id = String::from_utf8_lossy(&body[6..7]).into_owned();
                let code_len = i32::from_be_bytes(body[7..11].try_into().unwrap()) as usize;
                let code = String::from_utf8_lossy(&body[11..11 + code_len]).into_owned();
                (id, code)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            returned_rows,
            vec![("5".into(), "4".into()), ("6".into(), "5".into())]
        );
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let owner_composite_update = query(
            &mut owner,
            "UPDATE wire_update_insert_composite SET code = 45 WHERE id = 3",
        );
        assert!(owner_composite_update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        assert_eq!(
            query(&mut waiter, "SAVEPOINT composite_unique_attempt")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let composite_conflict_update = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "UPDATE wire_update_insert_composite SET code = 45 WHERE id IN (1, 2) RETURNING id, tenant_id, code",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(response.clone()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        match finished_receive.recv_timeout(std::time::Duration::from_millis(100)) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Ok(response) => panic!("composite UPDATE finished before owner COMMIT: {response:?}"),
            Err(error) => panic!("composite waiter response channel failed: {error}"),
        }
        assert_eq!(query(&mut owner, "COMMIT").last().unwrap().1, [b'I']);
        let (mut waiter, composite_conflict) = composite_conflict_update.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(composite_conflict.last().unwrap().1, [b'E']);
        assert!(composite_conflict.iter().all(|(kind, _)| *kind != b'D'));
        let error = composite_conflict
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(
            query(
                &mut waiter,
                "ROLLBACK TO SAVEPOINT composite_unique_attempt"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let composite_retry = query(
            &mut waiter,
            "UPDATE wire_update_insert_composite SET value = 'retry' WHERE id IN (1, 2) RETURNING id, tenant_id, code",
        );
        let rows = composite_retry
            .iter()
            .filter(|(kind, _)| *kind == b'D')
            .map(|(_, body)| text_fields(body))
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            vec![
                vec!["1".to_owned(), "5".to_owned(), "4".to_owned()],
                vec!["2".to_owned(), "6".to_owned(), "5".to_owned()]
            ]
        );
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let owner_composite_update = query(
            &mut owner,
            "UPDATE wire_update_insert_composite SET code = 46 WHERE id = 3",
        );
        assert!(owner_composite_update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let composite_rollback_update = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "UPDATE wire_update_insert_composite SET code = 46 WHERE id IN (1, 2) RETURNING id, tenant_id, code",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(response.clone()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        match finished_receive.recv_timeout(std::time::Duration::from_millis(100)) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Ok(response) => panic!("composite UPDATE finished before owner ROLLBACK: {response:?}"),
            Err(error) => panic!("composite waiter response channel failed: {error}"),
        }
        assert_eq!(query(&mut owner, "ROLLBACK").last().unwrap().1, [b'I']);
        let (mut waiter, composite_rolled_back) = composite_rollback_update.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(composite_rolled_back.last().unwrap().1, [b'T']);
        assert!(composite_rolled_back
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 2")));
        let rows = composite_rolled_back
            .iter()
            .filter(|(kind, _)| *kind == b'D')
            .map(|(_, body)| text_fields(body))
            .collect::<Vec<_>>();
        assert_eq!(
            rows,
            vec![
                vec!["1".to_owned(), "5".to_owned(), "46".to_owned()],
                vec!["2".to_owned(), "6".to_owned(), "46".to_owned()]
            ]
        );
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let deferred_update = query(
            &mut waiter,
            "UPDATE wire_deferred_unique_update SET code = 9 WHERE id IN (1, 2) RETURNING id, code",
        );
        assert!(deferred_update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 2")));
        let returned_rows = deferred_update
            .iter()
            .filter(|(kind, _)| *kind == b'D')
            .map(|(_, body)| text_fields(body))
            .collect::<Vec<_>>();
        assert_eq!(
            returned_rows,
            vec![
                vec!["1".to_owned(), "9".to_owned()],
                vec!["2".to_owned(), "9".to_owned()]
            ]
        );
        let deferred_commit = query(&mut waiter, "COMMIT");
        assert_eq!(deferred_commit.last().unwrap().1, [b'I']);
        let error = deferred_commit
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .expect("COMMIT should reject the deferred duplicate unique values");
        assert!(error
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        for (id, expected_code) in [(1, "1"), (2, "2")] {
            let visible = query(
                &mut waiter,
                &format!("SELECT code FROM wire_deferred_unique_update WHERE id = {id}"),
            );
            let row = visible
                .iter()
                .find_map(|(kind, body)| (*kind == b'D').then_some(body))
                .expect("failed COMMIT should preserve the original native row");
            assert_eq!(&row[6..], expected_code.as_bytes());
        }

        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let temporary_duplicate = query(
            &mut waiter,
            "UPDATE wire_deferred_unique_update SET code = 9 WHERE id IN (1, 2) RETURNING id, code",
        );
        assert!(temporary_duplicate
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 2")));
        let temporary_rows = temporary_duplicate
            .iter()
            .filter(|(kind, _)| *kind == b'D')
            .map(|(_, body)| text_fields(body))
            .collect::<Vec<_>>();
        assert_eq!(
            temporary_rows,
            vec![
                vec!["1".to_owned(), "9".to_owned()],
                vec!["2".to_owned(), "9".to_owned()]
            ]
        );
        let repair = query(
            &mut waiter,
            "UPDATE wire_deferred_unique_update SET code = 10 WHERE id = 2 RETURNING id, code",
        );
        assert!(repair
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let repaired = repair
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("repair UPDATE should return the corrected row");
        assert_eq!(text_fields(repaired), vec!["2".to_owned(), "10".to_owned()]);
        let repaired_commit = query(&mut waiter, "COMMIT");
        assert_eq!(repaired_commit.last().unwrap().1, [b'I']);
        assert!(!repaired_commit.iter().any(|(kind, _)| *kind == b'E'));
        for (id, expected_code) in [(1, "9"), (2, "10")] {
            let visible = query(
                &mut waiter,
                &format!("SELECT code FROM wire_deferred_unique_update WHERE id = {id}"),
            );
            let row = visible
                .iter()
                .find_map(|(kind, body)| (*kind == b'D').then_some(body))
                .expect("repaired deferred constraint should commit both rows");
            assert_eq!(&row[6..], expected_code.as_bytes());
        }

        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let first_swap = query(
            &mut waiter,
            "UPDATE wire_deferred_unique_update SET code = 10 WHERE id = 1 RETURNING id, code",
        );
        assert!(first_swap
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let first_swap_row = first_swap
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("first key swap update should return its row");
        assert_eq!(
            text_fields(first_swap_row),
            vec!["1".to_owned(), "10".to_owned()]
        );
        let second_swap = query(
            &mut waiter,
            "UPDATE wire_deferred_unique_update SET code = 9 WHERE id = 2 RETURNING id, code",
        );
        assert!(second_swap
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));
        let second_swap_row = second_swap
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("second key swap update should return its row");
        assert_eq!(
            text_fields(second_swap_row),
            vec!["2".to_owned(), "9".to_owned()]
        );
        let swap_commit = query(&mut waiter, "COMMIT");
        assert_eq!(swap_commit.last().unwrap().1, [b'I']);
        assert!(!swap_commit.iter().any(|(kind, _)| *kind == b'E'));
        for (id, expected_code) in [(1, "10"), (2, "9")] {
            let visible = query(
                &mut waiter,
                &format!("SELECT code FROM wire_deferred_unique_update WHERE id = {id}"),
            );
            let row = visible
                .iter()
                .find_map(|(kind, body)| (*kind == b'D').then_some(body))
                .expect("deferred unique key swap should be visible after COMMIT");
            assert_eq!(&row[6..], expected_code.as_bytes());
        }

        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut waiter, "SAVEPOINT before_immediate_check")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let deferred_duplicate = query(
            &mut waiter,
            "UPDATE wire_deferred_unique_update SET code = 11 WHERE id IN (1, 2) RETURNING id, code",
        );
        assert!(deferred_duplicate
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 2")));
        let immediate_check = query(
            &mut waiter,
            "SET CONSTRAINTS wire_deferred_unique_update_code_key IMMEDIATE",
        );
        assert_eq!(immediate_check.last().unwrap().1, [b'E']);
        let error = immediate_check
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(
            query(&mut waiter, "ROLLBACK TO SAVEPOINT before_immediate_check")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        for (id, expected_code) in [(1, "10"), (2, "9")] {
            let visible = query(
                &mut waiter,
                &format!("SELECT code FROM wire_deferred_unique_update WHERE id = {id}"),
            );
            let row = visible
                .iter()
                .find_map(|(kind, body)| (*kind == b'D').then_some(body))
                .expect("savepoint rollback should restore the unique key swap");
            assert_eq!(&row[6..], expected_code.as_bytes());
        }
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        let valid_immediate = query(
            &mut waiter,
            "SET CONSTRAINTS wire_deferred_unique_update_code_key IMMEDIATE",
        );
        assert_eq!(valid_immediate.last().unwrap().1, [b'T']);
        assert!(!valid_immediate.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(
            query(&mut waiter, "SAVEPOINT after_immediate_mode")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        for _ in 0..2 {
            let immediate_duplicate = query(
                &mut waiter,
                "UPDATE wire_deferred_unique_update SET code = 10 WHERE id = 2 RETURNING id, code",
            );
            assert_eq!(immediate_duplicate.last().unwrap().1, [b'E']);
            assert!(immediate_duplicate.iter().all(|(kind, _)| *kind != b'D'));
            let error = immediate_duplicate
                .iter()
                .find(|(kind, _)| *kind == b'E')
                .map(|(_, body)| body)
                .unwrap();
            assert!(error
                .windows(b"C23505\0".len())
                .any(|field| field == b"C23505\0"));
            assert_eq!(
                query(&mut waiter, "ROLLBACK TO SAVEPOINT after_immediate_mode")
                    .last()
                    .unwrap()
                    .1,
                [b'T']
            );
        }
        for (id, expected_code) in [(1, "10"), (2, "9")] {
            let visible = query(
                &mut waiter,
                &format!("SELECT code FROM wire_deferred_unique_update WHERE id = {id}"),
            );
            let row = visible
                .iter()
                .find_map(|(kind, body)| (*kind == b'D').then_some(body))
                .expect("failed immediate updates should leave swapped keys intact");
            assert_eq!(&row[6..], expected_code.as_bytes());
        }
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        owner.shutdown(std::net::Shutdown::Both).unwrap();
        waiter.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        let table = qdb_storage::open_table(&root, "wire_update_insert").unwrap();
        assert_eq!(
            table.columns[0],
            vec![
                Scalar::Long(1),
                Scalar::Long(3),
                Scalar::Long(4),
                Scalar::Long(5),
                Scalar::Long(6),
                Scalar::Long(7)
            ]
        );
        assert_eq!(
            table.columns[1],
            vec![
                Scalar::Long(42),
                Scalar::Long(43),
                Scalar::Long(44),
                Scalar::Long(4),
                Scalar::Long(5),
                Scalar::Long(45)
            ]
        );
        assert_eq!(
            table.columns[2],
            vec![
                Scalar::Text("first".into()),
                Scalar::Text("third".into()),
                Scalar::Text("after_rollback".into()),
                Scalar::Text("retried".into()),
                Scalar::Text("retried".into()),
                Scalar::Text("seventh".into())
            ]
        );
        let composite_table =
            qdb_storage::open_table(&root, "wire_update_insert_composite").unwrap();
        assert_eq!(
            composite_table.columns[0],
            vec![Scalar::Long(1), Scalar::Long(2), Scalar::Long(3)]
        );
        assert_eq!(
            composite_table.columns[1],
            vec![Scalar::Long(5), Scalar::Long(6), Scalar::Long(5)]
        );
        assert_eq!(
            composite_table.columns[2],
            vec![Scalar::Long(46), Scalar::Long(46), Scalar::Long(45)]
        );
        assert_eq!(
            composite_table.columns[3],
            vec![
                Scalar::Text("retry".into()),
                Scalar::Text("retry".into()),
                Scalar::Text("owner".into())
            ]
        );
        let deferred_table = qdb_storage::open_table(&root, "wire_deferred_unique_update").unwrap();
        assert_eq!(
            deferred_table.columns[0],
            vec![Scalar::Long(1), Scalar::Long(2)]
        );
        assert_eq!(
            deferred_table.columns[1],
            vec![Scalar::Long(10), Scalar::Long(9)]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unique_delete_coordinates_with_concurrent_key_reuse_over_postgres_wire() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-wire-delete-reuse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_delete_reuse (id bigint PRIMARY KEY, code bigint UNIQUE, value text NOT NULL)",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "INSERT INTO wire_delete_reuse VALUES (1, 41, 'first'), (3, 43, 'third')",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut owner, _) = listener.accept().unwrap();
            let (mut waiter, _) = listener.accept().unwrap();
            let owner_root = server_root.clone();
            let owner_server = thread::spawn(move || connection_loop(&mut owner, &owner_root));
            let waiter_server = thread::spawn(move || connection_loop(&mut waiter, &server_root));
            owner_server.join().unwrap().unwrap();
            waiter_server.join().unwrap().unwrap();
        });
        let mut owner = TcpStream::connect(address).unwrap();
        let mut waiter = TcpStream::connect(address).unwrap();
        for client in [&mut owner, &mut waiter] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        let begin = query(&mut owner, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);
        let begin = query(&mut waiter, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);

        let deleted = query(&mut owner, "DELETE FROM wire_delete_reuse WHERE id = 1");
        assert_eq!(deleted.last().unwrap().1, [b'T']);
        assert!(deleted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("DELETE 1")));

        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let waiter_query = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "INSERT INTO wire_delete_reuse VALUES (2, 41, 'reused_after_commit')",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        let committed = query(&mut owner, "COMMIT");
        assert_eq!(committed.last().unwrap().1, [b'I']);
        let (mut waiter, inserted) = waiter_query.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(inserted.last().unwrap().1, [b'T']);
        assert!(inserted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 1")));
        let committed = query(&mut waiter, "COMMIT");
        assert_eq!(committed.last().unwrap().1, [b'I']);
        let begin = query(&mut owner, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);
        let begin = query(&mut waiter, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);
        let deleted = query(&mut owner, "DELETE FROM wire_delete_reuse WHERE id = 3");
        assert_eq!(deleted.last().unwrap().1, [b'T']);

        let (sent, received) = std::sync::mpsc::channel();
        let (finished, finished_receive) = std::sync::mpsc::channel();
        let waiter_query = thread::spawn(move || {
            let mut body = Vec::new();
            put_cstr(
                &mut body,
                "INSERT INTO wire_delete_reuse VALUES (4, 43, 'rejected_after_rollback')",
            );
            send_message(&mut waiter, b'Q', &body).unwrap();
            sent.send(()).unwrap();
            let response = read_until_ready(&mut waiter);
            finished.send(()).unwrap();
            (waiter, response)
        });
        received.recv().unwrap();
        assert!(matches!(
            finished_receive.recv_timeout(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        let rolled_back = query(&mut owner, "ROLLBACK");
        assert_eq!(rolled_back.last().unwrap().1, [b'I']);
        let (mut waiter, conflict) = waiter_query.join().unwrap();
        finished_receive.recv().unwrap();
        assert_eq!(conflict.last().unwrap().1, [b'E']);
        let error = conflict
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        let rollback = query(&mut waiter, "ROLLBACK");
        assert_eq!(rollback.last().unwrap().1, [b'I']);

        owner.shutdown(std::net::Shutdown::Both).unwrap();
        waiter.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        let table = qdb_storage::open_table(&root, "wire_delete_reuse").unwrap();
        let mut rows = (0..table.row_count())
            .map(|row| {
                (
                    table.columns[0][row].clone(),
                    table.columns[1][row].clone(),
                    table.columns[2][row].clone(),
                )
            })
            .collect::<Vec<_>>();
        rows.sort_by_key(|row| match row.0 {
            Scalar::Long(id) => id,
            _ => panic!("expected LONG primary key"),
        });
        assert_eq!(
            rows,
            vec![
                (
                    Scalar::Long(2),
                    Scalar::Long(41),
                    Scalar::Text("reused_after_commit".into())
                ),
                (
                    Scalar::Long(3),
                    Scalar::Long(43),
                    Scalar::Text("third".into())
                )
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unique_key_lock_timeout_aborts_wire_transaction_until_rollback() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-wire-lock-timeout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_lock_timeout (id bigint PRIMARY KEY, code bigint UNIQUE)",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut owner, _) = listener.accept().unwrap();
            let (mut waiter, _) = listener.accept().unwrap();
            let owner_root = server_root.clone();
            let owner_server = thread::spawn(move || connection_loop(&mut owner, &owner_root));
            let waiter_server = thread::spawn(move || connection_loop(&mut waiter, &server_root));
            owner_server.join().unwrap().unwrap();
            waiter_server.join().unwrap().unwrap();
        });
        let mut owner = TcpStream::connect(address).unwrap();
        let mut waiter = TcpStream::connect(address).unwrap();
        for client in [&mut owner, &mut waiter] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };

        let begin = query(&mut owner, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);
        let inserted = query(&mut owner, "INSERT INTO wire_lock_timeout VALUES (1, 42)");
        assert_eq!(inserted.last().unwrap().1, [b'T']);
        assert!(inserted
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("INSERT 0 1")));

        let setting = query(&mut waiter, "SET lock_timeout = '20ms'");
        assert_eq!(setting.last().unwrap().1, [b'I']);
        let timeout_setting = query(&mut waiter, "SHOW lock_timeout");
        assert!(timeout_setting
            .iter()
            .any(|(kind, body)| *kind == b'D' && body.windows(4).any(|value| value == b"20ms")));
        let begin = query(&mut waiter, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);

        let timed_out = query(&mut waiter, "INSERT INTO wire_lock_timeout VALUES (2, 42)");
        assert_eq!(timed_out.last().unwrap().1, [b'E']);
        let error = timed_out
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C55P03\0".len())
            .any(|field| field == b"C55P03\0"));

        let aborted = query(&mut waiter, "INSERT INTO wire_lock_timeout VALUES (3, 43)");
        assert_eq!(aborted.last().unwrap().1, [b'E']);
        let error = aborted
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C25P02\0".len())
            .any(|field| field == b"C25P02\0"));
        let rollback = query(&mut waiter, "ROLLBACK");
        assert_eq!(rollback.last().unwrap().1, [b'I']);
        let rollback = query(&mut owner, "ROLLBACK");
        assert_eq!(rollback.last().unwrap().1, [b'I']);

        let begin = query(&mut waiter, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);
        let inserted = query(&mut waiter, "INSERT INTO wire_lock_timeout VALUES (2, 42)");
        assert_eq!(inserted.last().unwrap().1, [b'T']);
        let committed = query(&mut waiter, "COMMIT");
        assert_eq!(committed.last().unwrap().1, [b'I']);

        owner.shutdown(std::net::Shutdown::Both).unwrap();
        waiter.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        let table = qdb_storage::open_table(&root, "wire_lock_timeout").unwrap();
        assert_eq!(table.columns[0], vec![Scalar::Long(2)]);
        assert_eq!(table.columns[1], vec![Scalar::Long(42)]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn row_update_lock_timeout_is_atomic_and_recovers_over_postgres_wire() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-wire-row-timeout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_row_timeout (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        crate::crud::execute(&root, "INSERT INTO wire_row_timeout VALUES (1, 0), (2, 0)").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut owner, _) = listener.accept().unwrap();
            let (mut waiter, _) = listener.accept().unwrap();
            let owner_root = server_root.clone();
            let owner_server = thread::spawn(move || connection_loop(&mut owner, &owner_root));
            let waiter_server = thread::spawn(move || connection_loop(&mut waiter, &server_root));
            owner_server.join().unwrap().unwrap();
            waiter_server.join().unwrap().unwrap();
        });
        let mut owner = TcpStream::connect(address).unwrap();
        let mut waiter = TcpStream::connect(address).unwrap();
        for client in [&mut owner, &mut waiter] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };

        let begin = query(&mut owner, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);
        let update = query(
            &mut owner,
            "UPDATE wire_row_timeout SET value = 20 WHERE id = 2",
        );
        assert_eq!(update.last().unwrap().1, [b'T']);
        assert!(update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 1")));

        let timeout_setting = query(&mut waiter, "SET lock_timeout = '20ms'");
        assert_eq!(timeout_setting.last().unwrap().1, [b'I']);
        let begin = query(&mut waiter, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);
        let savepoint = query(&mut waiter, "SAVEPOINT before_timed_update");
        assert_eq!(savepoint.last().unwrap().1, [b'T']);

        let timed_out = query(
            &mut waiter,
            "UPDATE wire_row_timeout SET value = 99 WHERE id IN (1, 2)",
        );
        assert_eq!(timed_out.last().unwrap().1, [b'E']);
        let error = timed_out
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C55P03\0".len())
            .any(|field| field == b"C55P03\0"));
        let aborted = query(&mut waiter, "SELECT count(*) FROM wire_row_timeout");
        assert_eq!(aborted.last().unwrap().1, [b'E']);
        let error = aborted
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C25P02\0".len())
            .any(|field| field == b"C25P02\0"));

        let rollback_to = query(&mut waiter, "ROLLBACK TO SAVEPOINT before_timed_update");
        assert_eq!(rollback_to.last().unwrap().1, [b'T']);
        let unchanged = query(
            &mut waiter,
            "SELECT count(*) FROM wire_row_timeout WHERE value = 99",
        );
        let row = unchanged
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("count query should return one DataRow");
        assert_eq!(&row[6..], b"0");
        let rollback_waiter = query(&mut waiter, "ROLLBACK");
        assert_eq!(rollback_waiter.last().unwrap().1, [b'I']);
        let rollback_owner = query(&mut owner, "ROLLBACK");
        assert_eq!(rollback_owner.last().unwrap().1, [b'I']);

        let begin = query(&mut waiter, "BEGIN");
        assert_eq!(begin.last().unwrap().1, [b'T']);
        let update = query(
            &mut waiter,
            "UPDATE wire_row_timeout SET value = 99 WHERE id IN (1, 2)",
        );
        assert_eq!(update.last().unwrap().1, [b'T']);
        assert!(update
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 2")));
        let committed = query(&mut waiter, "COMMIT");
        assert_eq!(committed.last().unwrap().1, [b'I']);

        owner.shutdown(std::net::Shutdown::Both).unwrap();
        waiter.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        let table = qdb_storage::open_table(&root, "wire_row_timeout").unwrap();
        assert_eq!(table.columns[0], vec![Scalar::Long(1), Scalar::Long(2)]);
        assert_eq!(table.columns[1], vec![Scalar::Long(99), Scalar::Long(99)]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn extended_query_row_lock_timeout_aborts_until_sync_and_rollback() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!(
                "qdb-pg-wire-extended-row-timeout-{}",
                std::process::id()
            ));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_extended_timeout (id bigint PRIMARY KEY, value bigint)",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "INSERT INTO wire_extended_timeout VALUES (1, 0), (2, 0)",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut owner, _) = listener.accept().unwrap();
            let (mut waiter, _) = listener.accept().unwrap();
            let owner_root = server_root.clone();
            let owner_server = thread::spawn(move || connection_loop(&mut owner, &owner_root));
            let waiter_server = thread::spawn(move || connection_loop(&mut waiter, &server_root));
            owner_server.join().unwrap().unwrap();
            waiter_server.join().unwrap().unwrap();
        });
        let mut owner = TcpStream::connect(address).unwrap();
        let mut waiter = TcpStream::connect(address).unwrap();
        for client in [&mut owner, &mut waiter] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        let current_setting = |client: &mut TcpStream| {
            let messages = query(client, "SELECT current_setting('lock_timeout')");
            let row = messages
                .iter()
                .find_map(|(kind, body)| (*kind == b'D').then_some(body))
                .expect("current_setting should return a DataRow");
            String::from_utf8(row[6..].to_vec()).unwrap()
        };
        let bind_update = |client: &mut TcpStream, portal: &str| {
            let mut bind = Vec::new();
            put_cstr(&mut bind, portal);
            put_cstr(&mut bind, "timed_update");
            put_i16(&mut bind, 0);
            put_i16(&mut bind, 2);
            for value in ["99", "1"] {
                put_i32(&mut bind, value.len() as i32);
                bind.extend_from_slice(value.as_bytes());
            }
            put_i16(&mut bind, 0);
            send_message(client, b'B', &bind).unwrap();
            let mut execute = Vec::new();
            put_cstr(&mut execute, portal);
            put_i32(&mut execute, 0);
            send_message(client, b'E', &execute).unwrap();
            send_message(client, b'S', &[]).unwrap();
            read_until_ready(client)
        };

        assert_eq!(query(&mut owner, "BEGIN").last().unwrap().1, [b'T']);
        let owner_update = query(
            &mut owner,
            "UPDATE wire_extended_timeout SET value = 20 WHERE id = 2",
        );
        assert_eq!(owner_update.last().unwrap().1, [b'T']);

        assert_eq!(
            query(&mut waiter, "SET lock_timeout = '2s'")
                .last()
                .unwrap()
                .1,
            [b'I']
        );
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut waiter, "SAVEPOINT before_wait")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert_eq!(
            query(&mut waiter, "SET LOCAL lock_timeout = '20ms'")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert_eq!(
            query(&mut waiter, "SAVEPOINT fast_timeout")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert_eq!(
            query(&mut waiter, "SET LOCAL lock_timeout = '5s'")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert_eq!(
            query(&mut waiter, "ROLLBACK TO SAVEPOINT fast_timeout")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert_eq!(current_setting(&mut waiter), "20ms");

        let mut parse = Vec::new();
        put_cstr(&mut parse, "timed_update");
        put_cstr(
            &mut parse,
            "UPDATE wire_extended_timeout SET value = $1 WHERE id >= $2",
        );
        put_i16(&mut parse, 0);
        send_message(&mut waiter, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "timed_portal");
        put_cstr(&mut bind, "timed_update");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 2);
        for value in ["99", "1"] {
            put_i32(&mut bind, value.len() as i32);
            bind.extend_from_slice(value.as_bytes());
        }
        put_i16(&mut bind, 0);
        send_message(&mut waiter, b'B', &bind).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "timed_portal");
        put_i32(&mut execute, 0);
        send_message(&mut waiter, b'E', &execute).unwrap();

        // A second prepared update in the same pipeline must be discarded up to Sync.
        let mut skipped_parse = Vec::new();
        put_cstr(&mut skipped_parse, "must_be_skipped");
        put_cstr(
            &mut skipped_parse,
            "UPDATE wire_extended_timeout SET value = 777 WHERE id = 1",
        );
        put_i16(&mut skipped_parse, 0);
        send_message(&mut waiter, b'P', &skipped_parse).unwrap();
        let mut skipped_bind = Vec::new();
        put_cstr(&mut skipped_bind, "skipped_portal");
        put_cstr(&mut skipped_bind, "must_be_skipped");
        put_i16(&mut skipped_bind, 0);
        put_i16(&mut skipped_bind, 0);
        put_i16(&mut skipped_bind, 0);
        send_message(&mut waiter, b'B', &skipped_bind).unwrap();
        let mut skipped_execute = Vec::new();
        put_cstr(&mut skipped_execute, "skipped_portal");
        put_i32(&mut skipped_execute, 0);
        send_message(&mut waiter, b'E', &skipped_execute).unwrap();
        send_message(&mut waiter, b'S', &[]).unwrap();
        let timed = read_until_ready(&mut waiter);
        let timed_kinds = timed.iter().map(|(kind, _)| *kind).collect::<Vec<_>>();
        assert_eq!(timed_kinds, vec![b'1', b'2', b'E', b'Z']);
        assert_eq!(timed.last().unwrap().1, [b'E']);
        let error = timed
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C55P03\0".len())
            .any(|field| field == b"C55P03\0"));
        assert_eq!(error.last(), Some(&b'\0'));

        let aborted = query(&mut waiter, "SELECT count(*) FROM wire_extended_timeout");
        assert_eq!(aborted.last().unwrap().1, [b'E']);
        let error = aborted
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .unwrap();
        assert!(error
            .windows(b"C25P02\0".len())
            .any(|field| field == b"C25P02\0"));
        assert_eq!(
            query(&mut waiter, "ROLLBACK TO SAVEPOINT fast_timeout")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert_eq!(current_setting(&mut waiter), "20ms");
        let not_applied = query(
            &mut waiter,
            "SELECT count(*) FROM wire_extended_timeout WHERE value IN (99, 777)",
        );
        let row = not_applied
            .iter()
            .find_map(|(kind, body)| (*kind == b'D').then_some(body))
            .expect("count query should return a DataRow");
        assert_eq!(&row[6..], b"0");

        assert_eq!(
            query(&mut waiter, "ROLLBACK TO SAVEPOINT before_wait")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert_eq!(current_setting(&mut waiter), "2000ms");
        assert_eq!(query(&mut waiter, "ROLLBACK").last().unwrap().1, [b'I']);
        assert_eq!(query(&mut owner, "ROLLBACK").last().unwrap().1, [b'I']);
        assert_eq!(query(&mut waiter, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(current_setting(&mut waiter), "2000ms");
        let retried = bind_update(&mut waiter, "retry_portal");
        assert_eq!(retried.last().unwrap().1, [b'T']);
        assert!(retried
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("UPDATE 2")));
        assert_eq!(query(&mut waiter, "COMMIT").last().unwrap().1, [b'I']);

        owner.shutdown(std::net::Shutdown::Both).unwrap();
        waiter.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        let table = qdb_storage::open_table(&root, "wire_extended_timeout").unwrap();
        assert_eq!(table.columns[0], vec![Scalar::Long(1), Scalar::Long(2)]);
        assert_eq!(table.columns[1], vec![Scalar::Long(99), Scalar::Long(99)]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn serializable_cycle_reports_sqlstate_40001_over_postgres_wire() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-ssi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_ssi_left (id bigint, active boolean)",
        )
        .unwrap();
        crate::crud::execute(
            &root,
            "CREATE TABLE wire_ssi_right (id bigint, active boolean)",
        )
        .unwrap();
        crate::crud::execute(&root, "INSERT INTO wire_ssi_left VALUES (1, true)").unwrap();
        crate::crud::execute(&root, "INSERT INTO wire_ssi_right VALUES (1, true)").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            let (mut second, _) = listener.accept().unwrap();
            let first_root = server_root.clone();
            let first_server = thread::spawn(move || connection_loop(&mut first, &first_root));
            let second_server = thread::spawn(move || connection_loop(&mut second, &server_root));
            first_server.join().unwrap().unwrap();
            second_server.join().unwrap().unwrap();
        });

        let mut first = TcpStream::connect(address).unwrap();
        let mut second = TcpStream::connect(address).unwrap();
        for client in [&mut first, &mut second] {
            let mut startup = Vec::new();
            put_i32(&mut startup, PROTOCOL_V3);
            startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
            let mut packet = Vec::new();
            put_i32(&mut packet, startup.len() as i32 + 4);
            packet.extend_from_slice(&startup);
            client.write_all(&packet).unwrap();
            read_until_ready(client);
        }
        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        for client in [&mut first, &mut second] {
            query(client, "BEGIN ISOLATION LEVEL SERIALIZABLE");
        }
        query(&mut first, "SELECT count(*) FROM wire_ssi_left");
        query(&mut first, "SELECT count(*) FROM wire_ssi_right");
        query(&mut second, "SELECT count(*) FROM wire_ssi_left");
        query(&mut second, "SELECT count(*) FROM wire_ssi_right");
        query(
            &mut first,
            "UPDATE wire_ssi_left SET active = false WHERE id = 1",
        );
        query(
            &mut second,
            "UPDATE wire_ssi_right SET active = false WHERE id = 1",
        );
        query(&mut first, "COMMIT");
        let failed_commit = query(&mut second, "COMMIT");
        let error = failed_commit
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .map(|(_, body)| body)
            .expect("serializable cycle must return ErrorResponse");
        assert!(error
            .windows(b"C40001\0".len())
            .any(|field| field == b"C40001\0"));
        assert_eq!(failed_commit.last().unwrap().0, b'Z');

        drop(first);
        drop(second);
        server.join().unwrap();
        assert_eq!(
            crate::crud::execute(&root, "SELECT active FROM wire_ssi_left")
                .unwrap()
                .rows,
            vec![vec![Scalar::Boolean(false)]]
        );
        assert_eq!(
            crate::crud::execute(&root, "SELECT active FROM wire_ssi_right")
                .unwrap()
                .rows,
            vec![vec![Scalar::Boolean(true)]]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn extended_query_binds_and_executes_a_typed_parameter() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/h1");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &fixture).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        loop {
            let mut kind = [0];
            client.read_exact(&mut kind).unwrap();
            let length = read_i32(&mut client).unwrap() as usize;
            let mut body = vec![0; length - 4];
            client.read_exact(&mut body).unwrap();
            if kind[0] == b'Z' {
                break;
            }
        }

        let mut parse = Vec::new();
        put_cstr(&mut parse, "stmt");
        put_cstr(
            &mut parse,
            "SELECT id FROM sensors WHERE id >= $1 ORDER BY id LIMIT 3",
        );
        put_i16(&mut parse, 1);
        put_i32(&mut parse, 23);
        send_message(&mut client, b'P', &parse).unwrap();

        let mut bind = Vec::new();
        put_cstr(&mut bind, "portal");
        put_cstr(&mut bind, "stmt");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 1);
        put_i32(&mut bind, 2);
        bind.extend_from_slice(b"-1");
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();

        let mut describe = vec![b'P'];
        put_cstr(&mut describe, "portal");
        send_message(&mut client, b'D', &describe).unwrap();
        for _ in 0..3 {
            let mut execute = Vec::new();
            put_cstr(&mut execute, "portal");
            put_i32(&mut execute, 1);
            send_message(&mut client, b'E', &execute).unwrap();
        }

        let mut binary_bind = Vec::new();
        put_cstr(&mut binary_bind, "binary");
        put_cstr(&mut binary_bind, "stmt");
        put_i16(&mut binary_bind, 1);
        put_i16(&mut binary_bind, 1);
        put_i16(&mut binary_bind, 1);
        put_i32(&mut binary_bind, 4);
        binary_bind.extend_from_slice(&(-1_i32).to_be_bytes());
        put_i16(&mut binary_bind, 1);
        put_i16(&mut binary_bind, 1);
        send_message(&mut client, b'B', &binary_bind).unwrap();
        let mut binary_describe = vec![b'P'];
        put_cstr(&mut binary_describe, "binary");
        send_message(&mut client, b'D', &binary_describe).unwrap();
        let mut binary_execute = Vec::new();
        put_cstr(&mut binary_execute, "binary");
        put_i32(&mut binary_execute, 0);
        send_message(&mut client, b'E', &binary_execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();

        let mut messages = Vec::new();
        loop {
            let mut kind = [0];
            client.read_exact(&mut kind).unwrap();
            let length = read_i32(&mut client).unwrap() as usize;
            let mut body = vec![0; length - 4];
            client.read_exact(&mut body).unwrap();
            messages.push((kind[0], body));
            if kind[0] == b'Z' {
                break;
            }
        }
        let kinds = messages.iter().map(|(kind, _)| *kind).collect::<Vec<_>>();
        assert_eq!(
            kinds,
            vec![
                b'1', b'2', b'T', b'D', b's', b'D', b's', b'D', b'C', b'2', b'T', b'D', b'D', b'D',
                b'C', b'Z'
            ]
        );
        assert!(messages.iter().all(|(kind, _)| *kind != b'E'));
        let binary_description_index = messages
            .iter()
            .rposition(|(kind, _)| *kind == b'T')
            .unwrap();
        assert_eq!(messages[binary_description_index].1.last(), Some(&1));
        let binary_rows = messages
            .iter()
            .skip(binary_description_index + 1)
            .take_while(|(kind, _)| *kind != b'C')
            .filter(|(kind, _)| *kind == b'D')
            .map(|(_, body)| {
                assert_eq!(i32::from_be_bytes(body[2..6].try_into().unwrap()), 8);
                i64::from_be_bytes(body[6..14].try_into().unwrap())
            })
            .collect::<Vec<_>>();
        assert_eq!(binary_rows, vec![-1, 1, 2]);
        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn extended_query_error_recovers_at_sync() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/h1");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &fixture).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        loop {
            let mut kind = [0];
            client.read_exact(&mut kind).unwrap();
            let length = read_i32(&mut client).unwrap() as usize;
            let mut body = vec![0; length - 4];
            client.read_exact(&mut body).unwrap();
            if kind[0] == b'Z' {
                break;
            }
        }

        let mut parse = Vec::new();
        put_cstr(&mut parse, "bad");
        put_cstr(&mut parse, "SELECT missing_column FROM sensors");
        put_i16(&mut parse, 0);
        send_message(&mut client, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "bad_portal");
        put_cstr(&mut bind, "bad");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "bad_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();

        let mut error_kinds = Vec::new();
        let mut error_response = None;
        loop {
            let mut kind = [0];
            client.read_exact(&mut kind).unwrap();
            let length = read_i32(&mut client).unwrap() as usize;
            let mut body = vec![0; length - 4];
            client.read_exact(&mut body).unwrap();
            error_kinds.push(kind[0]);
            if kind[0] == b'E' {
                error_response = Some(body);
            }
            if kind[0] == b'Z' {
                break;
            }
        }
        assert_eq!(error_kinds, vec![b'1', b'2', b'E', b'Z']);
        assert!(error_response
            .unwrap()
            .windows(b"C00000\0".len())
            .any(|field| field == b"C00000\0"));

        let mut query = Vec::new();
        put_cstr(&mut query, "SELECT id FROM sensors ORDER BY id LIMIT 1");
        send_message(&mut client, b'Q', &query).unwrap();
        let mut recovered_kinds = Vec::new();
        loop {
            let mut kind = [0];
            client.read_exact(&mut kind).unwrap();
            let length = read_i32(&mut client).unwrap() as usize;
            let mut body = vec![0; length - 4];
            client.read_exact(&mut body).unwrap();
            recovered_kinds.push(kind[0]);
            if kind[0] == b'Z' {
                break;
            }
        }
        assert_eq!(recovered_kinds, vec![b'T', b'D', b'C', b'Z']);
        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn invalid_bind_aborts_open_transaction_until_rollback() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-bind-abort-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(&root, "CREATE TABLE items (id bigint)").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &server_root).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        read_until_ready(&mut client);

        let mut begin = Vec::new();
        put_cstr(&mut begin, "BEGIN");
        send_message(&mut client, b'Q', &begin).unwrap();
        let begun = read_until_ready(&mut client);
        assert_eq!(begun.last().unwrap().1, [b'T'], "{begun:?}");

        let mut parse = Vec::new();
        put_cstr(&mut parse, "bad_bind");
        put_cstr(&mut parse, "SELECT id FROM items WHERE id > $1");
        put_i16(&mut parse, 1);
        put_i32(&mut parse, 23);
        send_message(&mut client, b'P', &parse).unwrap();
        let mut bind = Vec::new();
        put_cstr(&mut bind, "bad_bind_portal");
        put_cstr(&mut bind, "bad_bind");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 1);
        put_i32(&mut bind, 4);
        bind.extend_from_slice(b"oops");
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let errored = read_until_ready(&mut client);
        assert_eq!(errored.last().unwrap().1, [b'E']);
        assert!(errored.iter().any(|(kind, _)| *kind == b'E'));

        let mut blocked = Vec::new();
        put_cstr(&mut blocked, "SELECT id FROM sensors LIMIT 1");
        send_message(&mut client, b'Q', &blocked).unwrap();
        let blocked = read_until_ready(&mut client);
        assert_eq!(blocked.last().unwrap().1, [b'E']);
        assert!(blocked.iter().any(|(kind, _)| *kind == b'E'));
        let blocked_error = blocked.iter().find(|(kind, _)| *kind == b'E').unwrap();
        assert!(blocked_error
            .1
            .windows(b"C25P02\0".len())
            .any(|field| field == b"C25P02\0"));

        let mut rollback = Vec::new();
        put_cstr(&mut rollback, "ROLLBACK");
        send_message(&mut client, b'Q', &rollback).unwrap();
        let rolled_back = read_until_ready(&mut client);
        assert_eq!(rolled_back.last().unwrap().1, [b'I']);
        assert!(rolled_back
            .iter()
            .any(|(kind, body)| *kind == b'C' && cstr(body) == Some("ROLLBACK")));

        let mut close_missing = vec![b'S'];
        put_cstr(&mut close_missing, "unknown_statement");
        send_message(&mut client, b'C', &close_missing).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let closed = read_until_ready(&mut client);
        assert_eq!(
            closed.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
            vec![b'3', b'Z']
        );
        assert_eq!(closed.last().unwrap().1, [b'I']);

        let mut begin = Vec::new();
        put_cstr(&mut begin, "BEGIN");
        send_message(&mut client, b'Q', &begin).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'T']);
        let mut close_missing_portal = vec![b'P'];
        put_cstr(&mut close_missing_portal, "missing_portal");
        send_message(&mut client, b'C', &close_missing_portal).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let closed_in_transaction = read_until_ready(&mut client);
        assert_eq!(
            closed_in_transaction
                .iter()
                .map(|(kind, _)| *kind)
                .collect::<Vec<_>>(),
            vec![b'3', b'Z']
        );
        assert_eq!(closed_in_transaction.last().unwrap().1, [b'T']);
        send_message(&mut client, b'P', b"malformed-parse").unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let parse_error = read_until_ready(&mut client);
        assert!(parse_error.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(parse_error.last().unwrap().1, [b'E']);
        let mut rollback = Vec::new();
        put_cstr(&mut rollback, "ROLLBACK");
        send_message(&mut client, b'Q', &rollback).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'I']);

        let mut begin = Vec::new();
        put_cstr(&mut begin, "BEGIN");
        send_message(&mut client, b'Q', &begin).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'T']);
        let mut named_parse = Vec::new();
        put_cstr(&mut named_parse, "duplicate_name");
        put_cstr(&mut named_parse, "SELECT id FROM items");
        put_i16(&mut named_parse, 0);
        send_message(&mut client, b'P', &named_parse).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'T']);
        send_message(&mut client, b'P', &named_parse).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let duplicate_error = read_until_ready(&mut client);
        assert!(duplicate_error.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(duplicate_error.last().unwrap().1, [b'E']);
        let mut rollback = Vec::new();
        put_cstr(&mut rollback, "ROLLBACK");
        send_message(&mut client, b'Q', &rollback).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'I']);

        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn extended_query_foreign_key_failure_aborts_and_valid_insert_commits() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-fk-txn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::crud::execute(&root, "CREATE TABLE parents (id bigint PRIMARY KEY)").unwrap();
        crate::crud::execute(
            &root,
            "CREATE TABLE children (id bigint PRIMARY KEY, parent_id bigint REFERENCES parents(id))",
        )
        .unwrap();
        crate::crud::execute(&root, "INSERT INTO parents (id) VALUES (1)").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &server_root).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        read_until_ready(&mut client);

        let mut begin = Vec::new();
        put_cstr(&mut begin, "BEGIN");
        send_message(&mut client, b'Q', &begin).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'T']);

        let mut parse = Vec::new();
        put_cstr(&mut parse, "fk_insert");
        put_cstr(
            &mut parse,
            "INSERT INTO children (id, parent_id) VALUES ($1, $2) RETURNING id",
        );
        put_i16(&mut parse, 2);
        put_i32(&mut parse, 20);
        put_i32(&mut parse, 20);
        send_message(&mut client, b'P', &parse).unwrap();

        let mut bind = Vec::new();
        put_cstr(&mut bind, "bad_fk_portal");
        put_cstr(&mut bind, "fk_insert");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 2);
        for value in ["10", "99"] {
            put_i32(&mut bind, value.len() as i32);
            bind.extend_from_slice(value.as_bytes());
        }
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut describe = vec![b'P'];
        put_cstr(&mut describe, "bad_fk_portal");
        send_message(&mut client, b'D', &describe).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "bad_fk_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let rejected = read_until_ready(&mut client);
        assert!(rejected.iter().any(|(kind, _)| *kind == b'E'));
        let error = rejected.iter().find(|(kind, _)| *kind == b'E').unwrap();
        assert!(
            error
                .1
                .windows(b"C23503\0".len())
                .any(|field| field == b"C23503\0")
                || error
                    .1
                    .windows(b"C23505\0".len())
                    .any(|field| field == b"C23505\0")
        );
        assert_eq!(rejected.last().unwrap().1, [b'E']);

        let mut rollback = Vec::new();
        put_cstr(&mut rollback, "ROLLBACK");
        send_message(&mut client, b'Q', &rollback).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'I']);

        let mut begin = Vec::new();
        put_cstr(&mut begin, "BEGIN");
        send_message(&mut client, b'Q', &begin).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'T']);
        let mut bind = Vec::new();
        put_cstr(&mut bind, "good_fk_portal");
        put_cstr(&mut bind, "fk_insert");
        put_i16(&mut bind, 0);
        put_i16(&mut bind, 2);
        for value in ["11", "1"] {
            put_i32(&mut bind, value.len() as i32);
            bind.extend_from_slice(value.as_bytes());
        }
        put_i16(&mut bind, 0);
        send_message(&mut client, b'B', &bind).unwrap();
        let mut describe = vec![b'P'];
        put_cstr(&mut describe, "good_fk_portal");
        send_message(&mut client, b'D', &describe).unwrap();
        let mut execute = Vec::new();
        put_cstr(&mut execute, "good_fk_portal");
        put_i32(&mut execute, 0);
        send_message(&mut client, b'E', &execute).unwrap();
        send_message(&mut client, b'S', &[]).unwrap();
        let inserted = read_until_ready(&mut client);
        assert!(!inserted.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(inserted.last().unwrap().1, [b'T']);

        let mut commit = Vec::new();
        put_cstr(&mut commit, "COMMIT");
        send_message(&mut client, b'Q', &commit).unwrap();
        assert_eq!(read_until_ready(&mut client).last().unwrap().1, [b'I']);
        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();

        let children = qdb_storage::open_table(&root, "children").unwrap();
        assert_eq!(children.row_count(), 1);
        assert_eq!(children.columns[0], vec![Scalar::Long(11)]);
        assert_eq!(children.columns[1], vec![Scalar::Long(1)]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn simple_query_composite_match_full_commits_and_rolls_back_over_wire() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("qdb-pg-match-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_root = root.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            connection_loop(&mut stream, &server_root).unwrap();
        });
        let mut client = TcpStream::connect(address).unwrap();
        let mut startup = Vec::new();
        put_i32(&mut startup, PROTOCOL_V3);
        startup.extend_from_slice(b"user\0qdb\0database\0qdb\0\0");
        let mut packet = Vec::new();
        put_i32(&mut packet, startup.len() as i32 + 4);
        packet.extend_from_slice(&startup);
        client.write_all(&packet).unwrap();
        read_until_ready(&mut client);

        let query = |client: &mut TcpStream, sql: &str| {
            let mut body = Vec::new();
            put_cstr(&mut body, sql);
            send_message(client, b'Q', &body).unwrap();
            read_until_ready(client)
        };
        for sql in [
            "CREATE TABLE wire_match_full_parents (a bigint, b bigint, PRIMARY KEY (a, b))",
            "INSERT INTO wire_match_full_parents VALUES (1, 10)",
            "CREATE TABLE wire_match_full_children (id bigint PRIMARY KEY, x bigint, y bigint, CONSTRAINT wire_match_full_fk FOREIGN KEY (x, y) REFERENCES wire_match_full_parents(a, b) MATCH FULL DEFERRABLE INITIALLY DEFERRED)",
            "CREATE TABLE wire_all_constraints_parents (id bigint PRIMARY KEY)",
            "INSERT INTO wire_all_constraints_parents VALUES (1)",
            "CREATE TABLE wire_all_constraints_children (id bigint PRIMARY KEY, parent_id bigint, CONSTRAINT wire_all_constraints_fk FOREIGN KEY (parent_id) REFERENCES wire_all_constraints_parents(id) DEFERRABLE INITIALLY DEFERRED)",
            "CREATE TABLE wire_all_constraints_unique (id bigint PRIMARY KEY, code bigint, CONSTRAINT wire_all_constraints_unique_code_key UNIQUE (code) DEFERRABLE INITIALLY DEFERRED)",
            "INSERT INTO wire_all_constraints_unique VALUES (1, 100)",
            "CREATE TABLE wire_initially_immediate_unique (id bigint PRIMARY KEY, code bigint, CONSTRAINT wire_initially_immediate_unique_code_key UNIQUE (code) DEFERRABLE INITIALLY IMMEDIATE)",
            "INSERT INTO wire_initially_immediate_unique VALUES (1, 100)",
            "CREATE TABLE wire_not_deferrable_constraint (id bigint, CONSTRAINT wire_not_deferrable_constraint_pk PRIMARY KEY (id))",
            "INSERT INTO wire_not_deferrable_constraint VALUES (1)",
        ] {
            let messages = query(&mut client, sql);
            assert!(!messages.iter().any(|(kind, _)| *kind == b'E'), "{sql}");
            assert_eq!(messages.last().unwrap().1, [b'I']);
        }

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let unknown_constraint = query(
            &mut client,
            "SET CONSTRAINTS wire_missing_constraint DEFERRED",
        );
        let error = unknown_constraint
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C42704\0".len())
            .any(|field| field == b"C42704\0"));
        assert!(error
            .1
            .windows(b"constraint \"wire_missing_constraint\" does not exist".len())
            .any(|field| field == b"constraint \"wire_missing_constraint\" does not exist"));
        assert_eq!(unknown_constraint.last().unwrap().1, [b'E']);
        let aborted_unknown_constraint = query(&mut client, "SELECT 1");
        let error = aborted_unknown_constraint
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C25P02\0".len())
            .any(|field| field == b"C25P02\0"));
        assert_eq!(aborted_unknown_constraint.last().unwrap().1, [b'E']);
        assert_eq!(query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let non_deferrable_constraint = query(
            &mut client,
            "SET CONSTRAINTS wire_not_deferrable_constraint_pk DEFERRED",
        );
        let error = non_deferrable_constraint
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C42809\0".len())
            .any(|field| field == b"C42809\0"));
        assert!(error
            .1
            .windows(b"constraint \"wire_not_deferrable_constraint_pk\" is not deferrable".len())
            .any(|field| field
                == b"constraint \"wire_not_deferrable_constraint_pk\" is not deferrable"));
        assert_eq!(non_deferrable_constraint.last().unwrap().1, [b'E']);
        let aborted_non_deferrable = query(&mut client, "SELECT 1");
        let error = aborted_non_deferrable
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C25P02\0".len())
            .any(|field| field == b"C25P02\0"));
        assert_eq!(aborted_non_deferrable.last().unwrap().1, [b'E']);
        assert_eq!(query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);
        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let non_deferrable_immediate = query(
            &mut client,
            "SET CONSTRAINTS wire_not_deferrable_constraint_pk IMMEDIATE",
        );
        assert!(!non_deferrable_immediate
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(non_deferrable_immediate.last().unwrap().1, [b'T']);
        let recovered_constraint_insert = query(
            &mut client,
            "INSERT INTO wire_not_deferrable_constraint VALUES (2)",
        );
        assert!(!recovered_constraint_insert
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(recovered_constraint_insert.last().unwrap().1, [b'T']);
        assert_eq!(query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        let initially_immediate_error = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (2, 100)",
        );
        let error = initially_immediate_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(initially_immediate_error.last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let defer_initially_immediate = query(&mut client, "SET CONSTRAINTS ALL DEFERRED");
        assert!(!defer_initially_immediate
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(defer_initially_immediate.last().unwrap().1, [b'T']);
        let deferred_unique_duplicates = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (2, 200), (3, 200)",
        );
        assert!(!deferred_unique_duplicates
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(deferred_unique_duplicates.last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT before_initially_immediate_check")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let deferred_unique_error = query(&mut client, "SET CONSTRAINTS ALL IMMEDIATE");
        let error = deferred_unique_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(deferred_unique_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(
                &mut client,
                "ROLLBACK TO SAVEPOINT before_initially_immediate_check"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let remove_deferred_duplicate = query(
            &mut client,
            "DELETE FROM wire_initially_immediate_unique WHERE id = 3",
        );
        assert!(!remove_deferred_duplicate
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(remove_deferred_duplicate.last().unwrap().1, [b'T']);
        assert_eq!(query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT before_deferred_mode")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert!(!query(&mut client, "SET CONSTRAINTS ALL DEFERRED")
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        let rolled_back_mode_duplicates = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (8, 800), (9, 800)",
        );
        assert!(!rolled_back_mode_duplicates
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(rolled_back_mode_duplicates.last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "ROLLBACK TO SAVEPOINT before_deferred_mode")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let restored_immediate_error = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (10, 100)",
        );
        let error = restored_immediate_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(restored_immediate_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(&mut client, "ROLLBACK TO SAVEPOINT before_deferred_mode")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let after_restored_mode_recovery = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (11, 900)",
        );
        assert!(!after_restored_mode_recovery
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(after_restored_mode_recovery.last().unwrap().1, [b'T']);
        assert_eq!(query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let after_commit_immediate_error = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (4, 200)",
        );
        let error = after_commit_immediate_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(after_commit_immediate_error.last().unwrap().1, [b'E']);
        assert_eq!(query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let defer_before_rollback = query(&mut client, "SET CONSTRAINTS ALL DEFERRED");
        assert!(!defer_before_rollback.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(defer_before_rollback.last().unwrap().1, [b'T']);
        let rollback_unique_duplicates = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (5, 300), (6, 300)",
        );
        assert!(!rollback_unique_duplicates
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(rollback_unique_duplicates.last().unwrap().1, [b'T']);
        assert_eq!(query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let after_rollback_immediate_error = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (7, 100)",
        );
        let error = after_rollback_immediate_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(after_rollback_immediate_error.last().unwrap().1, [b'E']);
        assert_eq!(query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT before_mixed_constraint_resolution")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let mixed_constraint_resolution = query(
            &mut client,
            "SET CONSTRAINTS wire_initially_immediate_unique_code_key, wire_missing_constraint DEFERRED",
        );
        let error = mixed_constraint_resolution
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C42704\0".len())
            .any(|field| field == b"C42704\0"));
        assert_eq!(mixed_constraint_resolution.last().unwrap().1, [b'E']);
        assert_eq!(
            query(
                &mut client,
                "ROLLBACK TO SAVEPOINT before_mixed_constraint_resolution"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let mode_restored_immediate_error = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (13, 100)",
        );
        let error = mode_restored_immediate_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(mode_restored_immediate_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(
                &mut client,
                "ROLLBACK TO SAVEPOINT before_mixed_constraint_resolution"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let recovered_constraint_insert = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (12, 1200)",
        );
        assert!(!recovered_constraint_insert
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(recovered_constraint_insert.last().unwrap().1, [b'T']);
        assert_eq!(query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT before_non_deferrable_resolution")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let non_deferrable_resolution = query(
            &mut client,
            "SET CONSTRAINTS wire_initially_immediate_unique_code_key, wire_not_deferrable_constraint_pk DEFERRED",
        );
        let error = non_deferrable_resolution
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C42809\0".len())
            .any(|field| field == b"C42809\0"));
        assert!(error
            .1
            .windows(b"constraint \"wire_not_deferrable_constraint_pk\" is not deferrable".len())
            .any(|field| field
                == b"constraint \"wire_not_deferrable_constraint_pk\" is not deferrable"));
        assert_eq!(non_deferrable_resolution.last().unwrap().1, [b'E']);
        assert_eq!(
            query(
                &mut client,
                "ROLLBACK TO SAVEPOINT before_non_deferrable_resolution"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let non_deferrable_mode_restored_error = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (15, 100)",
        );
        let error = non_deferrable_mode_restored_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(non_deferrable_mode_restored_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(
                &mut client,
                "ROLLBACK TO SAVEPOINT before_non_deferrable_resolution"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let recovered_non_deferrable_constraint = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (14, 1400)",
        );
        assert!(!recovered_non_deferrable_constraint
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(
            recovered_non_deferrable_constraint.last().unwrap().1,
            [b'T']
        );
        assert_eq!(query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT before_non_deferrable_first")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let reversed_non_deferrable_resolution = query(
            &mut client,
            "SET CONSTRAINTS wire_not_deferrable_constraint_pk, wire_initially_immediate_unique_code_key DEFERRED",
        );
        let error = reversed_non_deferrable_resolution
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C42809\0".len())
            .any(|field| field == b"C42809\0"));
        assert_eq!(reversed_non_deferrable_resolution.last().unwrap().1, [b'E']);
        assert_eq!(
            query(
                &mut client,
                "ROLLBACK TO SAVEPOINT before_non_deferrable_first"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let reversed_order_mode_restored_error = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (17, 100)",
        );
        let error = reversed_order_mode_restored_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(reversed_order_mode_restored_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(
                &mut client,
                "ROLLBACK TO SAVEPOINT before_non_deferrable_first"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let recovered_reversed_order = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (16, 1600)",
        );
        assert!(!recovered_reversed_order
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(recovered_reversed_order.last().unwrap().1, [b'T']);
        assert_eq!(query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT before_outer_defer")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert!(!query(
            &mut client,
            "SET CONSTRAINTS wire_initially_immediate_unique_code_key DEFERRED"
        )
        .iter()
        .any(|(kind, _)| *kind == b'E'));
        assert_eq!(
            query(&mut client, "SAVEPOINT before_inner_constraint_error")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let nested_non_deferrable_resolution = query(
            &mut client,
            "SET CONSTRAINTS wire_not_deferrable_constraint_pk, wire_initially_immediate_unique_code_key DEFERRED",
        );
        let error = nested_non_deferrable_resolution
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C42809\0".len())
            .any(|field| field == b"C42809\0"));
        assert_eq!(nested_non_deferrable_resolution.last().unwrap().1, [b'E']);
        assert_eq!(
            query(
                &mut client,
                "ROLLBACK TO SAVEPOINT before_inner_constraint_error"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let nested_deferred_duplicates = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (18, 1800), (19, 1800)",
        );
        assert!(!nested_deferred_duplicates
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(nested_deferred_duplicates.last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT before_named_immediate_check")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let nested_immediate_check = query(
            &mut client,
            "SET CONSTRAINTS wire_initially_immediate_unique_code_key IMMEDIATE",
        );
        let error = nested_immediate_check
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(nested_immediate_check.last().unwrap().1, [b'E']);
        assert_eq!(
            query(
                &mut client,
                "ROLLBACK TO SAVEPOINT before_named_immediate_check"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let deferred_after_nested_immediate_error = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (22, 1800)",
        );
        assert!(!deferred_after_nested_immediate_error
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(
            deferred_after_nested_immediate_error.last().unwrap().1,
            [b'T']
        );
        let remove_nested_duplicates = query(
            &mut client,
            "DELETE FROM wire_initially_immediate_unique WHERE id IN (19, 22)",
        );
        assert!(!remove_nested_duplicates
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(remove_nested_duplicates.last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT before_named_successful_immediate")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let successful_named_immediate = query(
            &mut client,
            "SET CONSTRAINTS wire_initially_immediate_unique_code_key IMMEDIATE",
        );
        assert!(!successful_named_immediate
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(successful_named_immediate.last().unwrap().1, [b'T']);
        assert_eq!(
            query(
                &mut client,
                "RELEASE SAVEPOINT before_named_successful_immediate"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let released_savepoint_immediate_error = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (23, 1800)",
        );
        let error = released_savepoint_immediate_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(released_savepoint_immediate_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(&mut client, "ROLLBACK TO SAVEPOINT before_outer_defer")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let deferred_after_outer_rollback = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (24, 2400), (25, 2400)",
        );
        let error = deferred_after_outer_rollback
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(deferred_after_outer_rollback.last().unwrap().1, [b'E']);
        assert_eq!(
            query(&mut client, "ROLLBACK TO SAVEPOINT before_outer_defer")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let outer_mode_restored_error = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (21, 100)",
        );
        let error = outer_mode_restored_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(outer_mode_restored_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(&mut client, "ROLLBACK TO SAVEPOINT before_outer_defer")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let nested_recovery_insert = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (20, 2000)",
        );
        assert!(!nested_recovery_insert.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(nested_recovery_insert.last().unwrap().1, [b'T']);
        assert_eq!(query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let defer_before_outer_savepoint = query(
            &mut client,
            "SET CONSTRAINTS wire_initially_immediate_unique_code_key DEFERRED",
        );
        assert!(!defer_before_outer_savepoint
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(defer_before_outer_savepoint.last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT before_outer_defer_release")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        assert_eq!(
            query(&mut client, "SAVEPOINT before_inner_immediate_release")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let immediate_before_release = query(
            &mut client,
            "SET CONSTRAINTS wire_initially_immediate_unique_code_key IMMEDIATE",
        );
        assert!(!immediate_before_release
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(immediate_before_release.last().unwrap().1, [b'T']);
        assert_eq!(
            query(
                &mut client,
                "RELEASE SAVEPOINT before_inner_immediate_release"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let immediate_after_release_error = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (26, 2000)",
        );
        let error = immediate_after_release_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(immediate_after_release_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(
                &mut client,
                "ROLLBACK TO SAVEPOINT before_outer_defer_release"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let deferred_after_outer_release_rollback = query(
            &mut client,
            "INSERT INTO wire_initially_immediate_unique VALUES (27, 2700), (28, 2700)",
        );
        assert!(!deferred_after_outer_release_rollback
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(
            deferred_after_outer_release_rollback.last().unwrap().1,
            [b'T']
        );
        assert_eq!(query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let inserted_partial = query(
            &mut client,
            "INSERT INTO wire_match_full_children VALUES (1, NULL, 10)",
        );
        assert!(!inserted_partial.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(inserted_partial.last().unwrap().1, [b'T']);
        let failed_commit = query(&mut client, "COMMIT");
        let commit_error = failed_commit
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(commit_error
            .1
            .windows(b"C23503\0".len())
            .any(|field| field == b"C23503\0"));
        assert_eq!(failed_commit.last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let inserted_partial = query(
            &mut client,
            "INSERT INTO wire_match_full_children VALUES (2, NULL, 10)",
        );
        assert!(!inserted_partial.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(inserted_partial.last().unwrap().1, [b'T']);
        let immediate_error = query(&mut client, "SET CONSTRAINTS wire_match_full_fk IMMEDIATE");
        let error = immediate_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23503\0".len())
            .any(|field| field == b"C23503\0"));
        assert_eq!(immediate_error.last().unwrap().1, [b'E']);
        assert_eq!(query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let inserted_partial = query(
            &mut client,
            "INSERT INTO wire_match_full_children VALUES (5, NULL, 10)",
        );
        assert!(!inserted_partial.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(inserted_partial.last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT before_immediate_check")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let immediate_error = query(&mut client, "SET CONSTRAINTS wire_match_full_fk IMMEDIATE");
        let error = immediate_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23503\0".len())
            .any(|field| field == b"C23503\0"));
        assert_eq!(immediate_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(&mut client, "ROLLBACK TO SAVEPOINT before_immediate_check")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let deferred_insert = query(
            &mut client,
            "INSERT INTO wire_match_full_children VALUES (6, NULL, 10)",
        );
        assert!(!deferred_insert.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(deferred_insert.last().unwrap().1, [b'T']);
        for id in [5, 6] {
            let repair = query(
                &mut client,
                &format!("UPDATE wire_match_full_children SET x = 1, y = 10 WHERE id = {id}"),
            );
            assert!(!repair.iter().any(|(kind, _)| *kind == b'E'));
            assert_eq!(repair.last().unwrap().1, [b'T']);
        }
        assert_eq!(query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let valid_rows = query(
            &mut client,
            "INSERT INTO wire_match_full_children VALUES (3, 1, 10), (4, NULL, NULL)",
        );
        assert!(!valid_rows.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(valid_rows.last().unwrap().1, [b'T']);
        assert_eq!(query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        for sql in [
            "INSERT INTO wire_match_full_children VALUES (7, NULL, 10)",
            "INSERT INTO wire_all_constraints_children VALUES (7, 99)",
        ] {
            let inserted = query(&mut client, sql);
            assert!(!inserted.iter().any(|(kind, _)| *kind == b'E'), "{sql}");
            assert_eq!(inserted.last().unwrap().1, [b'T']);
        }
        let deferred_duplicates = query(
            &mut client,
            "INSERT INTO wire_all_constraints_unique VALUES (2, 200), (3, 200)",
        );
        assert!(!deferred_duplicates.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(deferred_duplicates.last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT before_all_immediate")
                .last()
                .unwrap()
                .1,
            [b'T']
        );

        let all_immediate_error = query(&mut client, "SET CONSTRAINTS ALL IMMEDIATE");
        let error = all_immediate_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(
            error
                .1
                .windows(b"C23503\0".len())
                .any(|field| field == b"C23503\0")
                || error
                    .1
                    .windows(b"C23505\0".len())
                    .any(|field| field == b"C23505\0")
        );
        assert_eq!(all_immediate_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(&mut client, "ROLLBACK TO SAVEPOINT before_all_immediate")
                .last()
                .unwrap()
                .1,
            [b'T']
        );

        let repair_match_full = query(
            &mut client,
            "UPDATE wire_match_full_children SET x = 1, y = 10 WHERE id = 7",
        );
        assert!(!repair_match_full.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(repair_match_full.last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT after_match_full_repair")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let other_fk_error = query(&mut client, "SET CONSTRAINTS ALL IMMEDIATE");
        let error = other_fk_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(
            error
                .1
                .windows(b"C23503\0".len())
                .any(|field| field == b"C23503\0")
                || error
                    .1
                    .windows(b"C23505\0".len())
                    .any(|field| field == b"C23505\0")
        );
        assert_eq!(other_fk_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(&mut client, "ROLLBACK TO SAVEPOINT after_match_full_repair")
                .last()
                .unwrap()
                .1,
            [b'T']
        );

        let repair_other_fk = query(
            &mut client,
            "UPDATE wire_all_constraints_children SET parent_id = 1 WHERE id = 7",
        );
        assert!(!repair_other_fk.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(repair_other_fk.last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT after_fk_repairs")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let match_full_error = query(&mut client, "SET CONSTRAINTS ALL IMMEDIATE");
        let error = match_full_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(match_full_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(&mut client, "ROLLBACK TO SAVEPOINT after_fk_repairs")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let remove_duplicate = query(
            &mut client,
            "DELETE FROM wire_all_constraints_unique WHERE id = 3",
        );
        assert!(!remove_duplicate.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(remove_duplicate.last().unwrap().1, [b'T']);
        let all_immediate = query(&mut client, "SET CONSTRAINTS ALL IMMEDIATE");
        assert!(!all_immediate.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(all_immediate.last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "SAVEPOINT after_all_immediate")
                .last()
                .unwrap()
                .1,
            [b'T']
        );

        for sql in [
            "INSERT INTO wire_match_full_children VALUES (8, NULL, 10)",
            "INSERT INTO wire_all_constraints_children VALUES (8, 99)",
        ] {
            let immediate_error = query(&mut client, sql);
            let error = immediate_error
                .iter()
                .find(|(kind, _)| *kind == b'E')
                .unwrap();
            assert!(
                error
                    .1
                    .windows(b"C23503\0".len())
                    .any(|field| field == b"C23503\0"),
                "{sql}"
            );
            assert_eq!(immediate_error.last().unwrap().1, [b'E']);
            assert_eq!(
                query(&mut client, "ROLLBACK TO SAVEPOINT after_all_immediate")
                    .last()
                    .unwrap()
                    .1,
                [b'T']
            );
        }
        let immediate_unique_error = query(
            &mut client,
            "INSERT INTO wire_all_constraints_unique VALUES (4, 300), (5, 300)",
        );
        let error = immediate_unique_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(immediate_unique_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(&mut client, "ROLLBACK TO SAVEPOINT after_all_immediate")
                .last()
                .unwrap()
                .1,
            [b'T']
        );

        let all_deferred = query(&mut client, "SET CONSTRAINTS ALL DEFERRED");
        assert!(!all_deferred.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(all_deferred.last().unwrap().1, [b'T']);
        for sql in [
            "INSERT INTO wire_match_full_children VALUES (9, NULL, 10)",
            "INSERT INTO wire_all_constraints_children VALUES (9, 99)",
        ] {
            let deferred_insert = query(&mut client, sql);
            assert!(
                !deferred_insert.iter().any(|(kind, _)| *kind == b'E'),
                "{sql}"
            );
            assert_eq!(deferred_insert.last().unwrap().1, [b'T']);
        }
        let deferred_unique_duplicates = query(
            &mut client,
            "INSERT INTO wire_all_constraints_unique VALUES (4, 300), (5, 300)",
        );
        assert!(!deferred_unique_duplicates
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(deferred_unique_duplicates.last().unwrap().1, [b'T']);
        assert_eq!(
            query(&mut client, "ROLLBACK TO SAVEPOINT after_all_immediate")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        for sql in [
            "INSERT INTO wire_match_full_children VALUES (10, NULL, 10)",
            "INSERT INTO wire_all_constraints_children VALUES (10, 99)",
        ] {
            let immediate_error = query(&mut client, sql);
            let error = immediate_error
                .iter()
                .find(|(kind, _)| *kind == b'E')
                .unwrap();
            assert!(
                error
                    .1
                    .windows(b"C23503\0".len())
                    .any(|field| field == b"C23503\0"),
                "{sql}"
            );
            assert_eq!(immediate_error.last().unwrap().1, [b'E']);
            assert_eq!(
                query(&mut client, "ROLLBACK TO SAVEPOINT after_all_immediate")
                    .last()
                    .unwrap()
                    .1,
                [b'T']
            );
        }
        let immediate_unique_error = query(
            &mut client,
            "INSERT INTO wire_all_constraints_unique VALUES (6, 350), (7, 350)",
        );
        let error = immediate_unique_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(immediate_unique_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(&mut client, "ROLLBACK TO SAVEPOINT after_all_immediate")
                .last()
                .unwrap()
                .1,
            [b'T']
        );

        let all_deferred = query(&mut client, "SET CONSTRAINTS ALL DEFERRED");
        assert!(!all_deferred.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(all_deferred.last().unwrap().1, [b'T']);
        for sql in [
            "INSERT INTO wire_match_full_children VALUES (11, NULL, 10)",
            "INSERT INTO wire_all_constraints_children VALUES (11, 99)",
        ] {
            let deferred_insert = query(&mut client, sql);
            assert!(
                !deferred_insert.iter().any(|(kind, _)| *kind == b'E'),
                "{sql}"
            );
            assert_eq!(deferred_insert.last().unwrap().1, [b'T']);
        }
        let deferred_unique_duplicates = query(
            &mut client,
            "INSERT INTO wire_all_constraints_unique VALUES (8, 400), (9, 400)",
        );
        assert!(!deferred_unique_duplicates
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(deferred_unique_duplicates.last().unwrap().1, [b'T']);
        for sql in [
            "UPDATE wire_match_full_children SET x = 1, y = 10 WHERE id = 11",
            "UPDATE wire_all_constraints_children SET parent_id = 1 WHERE id = 11",
        ] {
            let repair = query(&mut client, sql);
            assert!(!repair.iter().any(|(kind, _)| *kind == b'E'), "{sql}");
            assert_eq!(repair.last().unwrap().1, [b'T']);
        }
        let repair_unique = query(
            &mut client,
            "DELETE FROM wire_all_constraints_unique WHERE id = 9",
        );
        assert!(!repair_unique.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(repair_unique.last().unwrap().1, [b'T']);
        let final_immediate = query(&mut client, "SET CONSTRAINTS ALL IMMEDIATE");
        assert!(!final_immediate.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(final_immediate.last().unwrap().1, [b'T']);
        assert_eq!(query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        for sql in [
            "INSERT INTO wire_match_full_children VALUES (12, NULL, 10)",
            "INSERT INTO wire_all_constraints_children VALUES (12, 99)",
        ] {
            let initially_deferred_insert = query(&mut client, sql);
            assert!(
                !initially_deferred_insert
                    .iter()
                    .any(|(kind, _)| *kind == b'E'),
                "{sql}"
            );
            assert_eq!(initially_deferred_insert.last().unwrap().1, [b'T']);
        }
        let initially_deferred_unique_duplicates = query(
            &mut client,
            "INSERT INTO wire_all_constraints_unique VALUES (10, 500), (11, 500)",
        );
        assert!(!initially_deferred_unique_duplicates
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(
            initially_deferred_unique_duplicates.last().unwrap().1,
            [b'T']
        );
        assert_eq!(
            query(&mut client, "SAVEPOINT new_transaction_initial_mode")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let new_transaction_immediate_error = query(&mut client, "SET CONSTRAINTS ALL IMMEDIATE");
        let error = new_transaction_immediate_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(
            error
                .1
                .windows(b"C23503\0".len())
                .any(|field| field == b"C23503\0")
                || error
                    .1
                    .windows(b"C23505\0".len())
                    .any(|field| field == b"C23505\0")
        );
        assert_eq!(new_transaction_immediate_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(
                &mut client,
                "ROLLBACK TO SAVEPOINT new_transaction_initial_mode"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        for sql in [
            "UPDATE wire_match_full_children SET x = 1, y = 10 WHERE id = 12",
            "UPDATE wire_all_constraints_children SET parent_id = 1 WHERE id = 12",
        ] {
            let repair = query(&mut client, sql);
            assert!(!repair.iter().any(|(kind, _)| *kind == b'E'), "{sql}");
            assert_eq!(repair.last().unwrap().1, [b'T']);
        }
        assert_eq!(
            query(&mut client, "SAVEPOINT after_new_transaction_fk_repairs")
                .last()
                .unwrap()
                .1,
            [b'T']
        );
        let new_transaction_unique_error = query(&mut client, "SET CONSTRAINTS ALL IMMEDIATE");
        let error = new_transaction_unique_error
            .iter()
            .find(|(kind, _)| *kind == b'E')
            .unwrap();
        assert!(error
            .1
            .windows(b"C23505\0".len())
            .any(|field| field == b"C23505\0"));
        assert_eq!(new_transaction_unique_error.last().unwrap().1, [b'E']);
        assert_eq!(
            query(
                &mut client,
                "ROLLBACK TO SAVEPOINT after_new_transaction_fk_repairs"
            )
            .last()
            .unwrap()
            .1,
            [b'T']
        );
        let repair_unique = query(
            &mut client,
            "DELETE FROM wire_all_constraints_unique WHERE id = 11",
        );
        assert!(!repair_unique.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(repair_unique.last().unwrap().1, [b'T']);
        let all_immediate = query(&mut client, "SET CONSTRAINTS ALL IMMEDIATE");
        assert!(!all_immediate.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(all_immediate.last().unwrap().1, [b'T']);
        assert_eq!(query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        let all_immediate = query(&mut client, "SET CONSTRAINTS ALL IMMEDIATE");
        assert!(!all_immediate.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(all_immediate.last().unwrap().1, [b'T']);
        assert_eq!(query(&mut client, "ROLLBACK").last().unwrap().1, [b'I']);

        assert_eq!(query(&mut client, "BEGIN").last().unwrap().1, [b'T']);
        for sql in [
            "INSERT INTO wire_match_full_children VALUES (13, NULL, 10)",
            "INSERT INTO wire_all_constraints_children VALUES (13, 99)",
        ] {
            let initially_deferred_insert = query(&mut client, sql);
            assert!(
                !initially_deferred_insert
                    .iter()
                    .any(|(kind, _)| *kind == b'E'),
                "{sql}"
            );
            assert_eq!(initially_deferred_insert.last().unwrap().1, [b'T']);
        }
        let initially_deferred_unique_duplicates = query(
            &mut client,
            "INSERT INTO wire_all_constraints_unique VALUES (12, 600), (13, 600)",
        );
        assert!(!initially_deferred_unique_duplicates
            .iter()
            .any(|(kind, _)| *kind == b'E'));
        assert_eq!(
            initially_deferred_unique_duplicates.last().unwrap().1,
            [b'T']
        );
        for sql in [
            "UPDATE wire_match_full_children SET x = 1, y = 10 WHERE id = 13",
            "UPDATE wire_all_constraints_children SET parent_id = 1 WHERE id = 13",
        ] {
            let repair = query(&mut client, sql);
            assert!(!repair.iter().any(|(kind, _)| *kind == b'E'), "{sql}");
            assert_eq!(repair.last().unwrap().1, [b'T']);
        }
        let repair_unique = query(
            &mut client,
            "DELETE FROM wire_all_constraints_unique WHERE id = 13",
        );
        assert!(!repair_unique.iter().any(|(kind, _)| *kind == b'E'));
        assert_eq!(repair_unique.last().unwrap().1, [b'T']);
        assert_eq!(query(&mut client, "COMMIT").last().unwrap().1, [b'I']);

        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
        let children = qdb_storage::open_table(&root, "wire_match_full_children").unwrap();
        assert_eq!(children.row_count(), 8);
        let as_optional_long = |value: &Scalar| match value {
            Scalar::Long(value) => Some(*value),
            Scalar::Null => None,
            other => panic!("expected LONG or NULL, got {other:?}"),
        };
        let mut persisted_match_full_rows: Vec<_> = (0..children.row_count())
            .map(|row| {
                (
                    as_optional_long(&children.columns[0][row]).unwrap(),
                    as_optional_long(&children.columns[1][row]),
                    as_optional_long(&children.columns[2][row]),
                )
            })
            .collect();
        persisted_match_full_rows.sort_unstable_by_key(|row| row.0);
        assert_eq!(
            persisted_match_full_rows,
            vec![
                (3, Some(1), Some(10)),
                (4, None, None),
                (5, Some(1), Some(10)),
                (6, Some(1), Some(10)),
                (7, Some(1), Some(10)),
                (11, Some(1), Some(10)),
                (12, Some(1), Some(10)),
                (13, Some(1), Some(10)),
            ]
        );
        let other_children =
            qdb_storage::open_table(&root, "wire_all_constraints_children").unwrap();
        assert_eq!(other_children.row_count(), 4);
        assert_eq!(
            other_children.columns[0],
            vec![
                Scalar::Long(7),
                Scalar::Long(11),
                Scalar::Long(12),
                Scalar::Long(13)
            ]
        );
        assert_eq!(
            other_children.columns[1],
            vec![
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(1),
                Scalar::Long(1)
            ]
        );
        let unique_rows = qdb_storage::open_table(&root, "wire_all_constraints_unique").unwrap();
        assert_eq!(unique_rows.row_count(), 5);
        assert_eq!(
            unique_rows.columns[0],
            vec![
                Scalar::Long(1),
                Scalar::Long(2),
                Scalar::Long(8),
                Scalar::Long(10),
                Scalar::Long(12)
            ]
        );
        assert_eq!(
            unique_rows.columns[1],
            vec![
                Scalar::Long(100),
                Scalar::Long(200),
                Scalar::Long(400),
                Scalar::Long(500),
                Scalar::Long(600)
            ]
        );
        let initially_immediate_rows =
            qdb_storage::open_table(&root, "wire_initially_immediate_unique").unwrap();
        assert_eq!(initially_immediate_rows.row_count(), 7);
        assert_eq!(
            initially_immediate_rows.columns[0],
            vec![
                Scalar::Long(1),
                Scalar::Long(2),
                Scalar::Long(11),
                Scalar::Long(12),
                Scalar::Long(14),
                Scalar::Long(16),
                Scalar::Long(20)
            ]
        );
        assert_eq!(
            initially_immediate_rows.columns[1],
            vec![
                Scalar::Long(100),
                Scalar::Long(200),
                Scalar::Long(900),
                Scalar::Long(1200),
                Scalar::Long(1400),
                Scalar::Long(1600),
                Scalar::Long(2000)
            ]
        );
        let non_deferrable_rows =
            qdb_storage::open_table(&root, "wire_not_deferrable_constraint").unwrap();
        assert_eq!(
            non_deferrable_rows.columns[0],
            vec![Scalar::Long(1), Scalar::Long(2)]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
