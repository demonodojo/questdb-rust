use qdb_sql::{execute, QueryResult};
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
                send_message(stream, b'Z', b"I")?;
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
                    match execute(data_dir, query) {
                        Ok(result) => send_result(stream, query, &result)?,
                        Err(error) => send_error(stream, &error)?,
                    }
                }
                send_message(stream, b'Z', b"I")?;
            }
            b'P' => match parse_message(&body) {
                Ok((name, statement)) => {
                    statements.insert(name, statement);
                    send_message(stream, b'1', &[])?;
                }
                Err(error) => {
                    send_error(stream, &error)?;
                    ignore_until_sync = true;
                }
            },
            b'B' => match bind_message(&body, &statements) {
                Ok((name, portal)) => {
                    portals.insert(name, portal);
                    send_message(stream, b'2', &[])?;
                }
                Err(error) => {
                    send_error(stream, &error)?;
                    ignore_until_sync = true;
                }
            },
            b'D' => match describe_message(stream, data_dir, &body, &statements, &portals) {
                Ok(()) => {}
                Err(error) => {
                    send_error(stream, &error)?;
                    ignore_until_sync = true;
                }
            },
            b'E' => match execute_portal(stream, data_dir, &body, &mut portals) {
                Ok(()) => {}
                Err(error) => {
                    send_error(stream, &error)?;
                    ignore_until_sync = true;
                }
            },
            b'C' => match close_message(&body, &mut statements, &mut portals) {
                Ok(()) => send_message(stream, b'3', &[])?,
                Err(error) => {
                    send_error(stream, &error)?;
                    ignore_until_sync = true;
                }
            },
            b'S' => send_message(stream, b'Z', b"I")?,
            b'H' => stream.flush()?,
            b'X' => return Ok(()),
            _ => {
                send_error(
                    stream,
                    &Error::new("only PostgreSQL simple-query messages are supported"),
                )?;
                send_message(stream, b'Z', b"I")?;
            }
        }
    }
}

fn send_result(stream: &mut TcpStream, query: &str, result: &QueryResult) -> std::io::Result<()> {
    send_row_description(stream, result, &[])?;
    send_rows_and_complete(stream, query, result, &[])
}

fn send_rows_and_complete(
    stream: &mut TcpStream,
    query: &str,
    result: &QueryResult,
    formats: &[i16],
) -> std::io::Result<()> {
    for row in &result.rows {
        send_data_row(stream, row, &result.column_types, formats)?;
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
    let command = if query
        .trim_start()
        .to_ascii_uppercase()
        .starts_with("SELECT")
    {
        format!("SELECT {row_count}")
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
        put_i16(&mut description, -1);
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
) -> Result<(), Error> {
    eprintln!("DEBUG describe {:?}", body);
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
    match execute_bound(data_dir, &query, &parameters, &parameter_types) {
        Ok(result) => {
            eprintln!("DEBUG describe result {} {:?}", result.columns.len(), result_formats);
            send_row_description(stream, &result, &result_formats)
                .map_err(|error| Error::new(format!("cannot write PostgreSQL response: {error}")))
        }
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
        portal.result = Some(execute(data_dir, &sql)?);
        portal.executed_query = Some(sql);
    }
    let result = portal.result.as_ref().unwrap();
    let total_rows = result.rows.len();
    let start = portal.next_row;
    let end = if max_rows == 0 {
        total_rows
    } else {
        start.saturating_add(max_rows as usize).min(total_rows)
    };
    for row in &result.rows[start..end] {
        send_data_row(stream, row, &result.column_types, &portal.result_formats)
            .map_err(|error| Error::new(format!("cannot write PostgreSQL response: {error}")))?;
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
            if statements.remove(&name).is_none() {
                return Err(Error::new("prepared statement does not exist"));
            }
        }
        b'P' => {
            if portals.remove(&name).is_none() {
                return Err(Error::new("portal does not exist"));
            }
        }
        _ => return Err(Error::new("invalid PostgreSQL Close target")),
    }
    Ok(())
}

fn execute_bound(
    data_dir: &Path,
    query: &str,
    parameters: &[Option<String>],
    _parameter_types: &[i32],
) -> Result<QueryResult, Error> {
    let params = parameters
        .iter()
        .map(|parameter| parameter.as_deref())
        .collect::<Vec<_>>();
    execute(data_dir, &substitute_parameters(query, &params)?)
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
    put_cstr(&mut body, "42601");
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
        assert_eq!(pg_oid(qdb_types::TAG_DATE), 1082);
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
        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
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
            vec![b'1', b'2', b'T', b'D', b's', b'D', b's', b'D', b'C', b'Z']
        );
        assert!(messages.iter().all(|(kind, _)| *kind != b'E'));
        client.shutdown(std::net::Shutdown::Both).unwrap();
        server.join().unwrap();
    }
}
