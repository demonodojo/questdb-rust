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
        assert!(error
            .1
            .windows(b"C23503\0".len())
            .any(|field| field == b"C23503\0"));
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
}
