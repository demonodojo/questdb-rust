//! A deliberately narrow Influx Line Protocol TCP receiver.
//!
//! It appends rows only to existing fixed-width tables through the storage writer.
//! Tags can only reference existing SYMBOL map entries. Schema creation, new tag values,
//! quoted field values, auth, WAL, and retries are not implemented.
//! A malformed line closes its connection.

use qdb_storage::{append_fixed_row, open_table, ColumnMeta, DatabaseLock, Table};
use qdb_types::{Error, Scalar};
use std::io::Read;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::thread;

const MAX_LINE_BYTES: usize = 16 * 1024;

pub fn bind(address: &str) -> Result<TcpListener, Error> {
    TcpListener::bind(address)
        .map_err(|error| Error::new(format!("could not bind ILP listener `{address}`: {error}")))
}

pub fn serve(listener: TcpListener, data_dir: &Path) {
    match listener.local_addr() {
        Ok(address) => println!("line tcp listening on {address}"),
        Err(error) => eprintln!("could not inspect ILP listener: {error}"),
    }
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let root = data_dir.to_path_buf();
                thread::spawn(move || handle_connection(stream, &root));
            }
            Err(error) => eprintln!("ILP accept failed: {error}"),
        }
    }
}

fn handle_connection(mut stream: TcpStream, data_dir: &Path) {
    let mut input = [0_u8; 4096];
    let mut line = Vec::with_capacity(1024);
    loop {
        let count = match stream.read(&mut input) {
            Ok(0) => return,
            Ok(count) => count,
            Err(error) => {
                eprintln!("ILP read failed: {error}");
                return;
            }
        };
        for byte in &input[..count] {
            if *byte == b'\n' {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if !line.is_empty() {
                    let result = std::str::from_utf8(&line)
                        .map_err(|_| Error::new("ILP line is not valid UTF-8"))
                        .and_then(|line| append_line(data_dir, line));
                    if let Err(error) = result {
                        eprintln!("ILP line rejected: {}", error.message);
                        return;
                    }
                }
                line.clear();
            } else {
                if line.len() == MAX_LINE_BYTES {
                    eprintln!("ILP line rejected: line exceeds {MAX_LINE_BYTES} bytes");
                    return;
                }
                line.push(*byte);
            }
        }
    }
}

fn append_line(data_dir: &Path, line: &str) -> Result<(), Error> {
    let _database_lock = DatabaseLock::exclusive(data_dir)?;
    crate::crud::recover_server_state(data_dir)?;
    let separator = find_unescaped(line, ' ')
        .ok_or_else(|| Error::new("ILP line requires a measurement, fields, and timestamp"))?;
    let measurement_and_tags = &line[..separator];
    let mut measurement_parts = split_unescaped(measurement_and_tags, ',');
    let measurement = unescape(measurement_parts.first().copied().unwrap_or_default())?;
    measurement_parts.remove(0);
    if measurement.is_empty() || measurement.contains('\t') {
        return Err(Error::new("ILP measurement is empty or contains a tab"));
    }
    let tags = parse_pairs(measurement_parts.into_iter(), "tag")?;
    let remainder = &line[separator + 1..];
    let timestamp_separator = rfind_unescaped(remainder, ' ')
        .ok_or_else(|| Error::new("ILP line requires an explicit nanosecond timestamp"))?;
    let field_set = &remainder[..timestamp_separator];
    let timestamp_text = &remainder[timestamp_separator + 1..];
    let timestamp_nanos = timestamp_text
        .parse::<i64>()
        .map_err(|_| Error::new("ILP timestamp must be a signed nanosecond integer"))?;
    let timestamp_micros = timestamp_nanos / 1_000;
    let table = open_table(data_dir, &measurement)?;
    let timestamp_index = usize::try_from(table.meta.timestamp_index)
        .map_err(|_| Error::new("ILP requires a designated timestamp column"))?;
    let fields = parse_fields(field_set)?;
    let values = row_values(&table, timestamp_index, timestamp_micros, tags, fields)?;
    if table.meta.wal_enabled {
        qdb_storage::append_wal_rows(data_dir, &measurement, &[values])
    } else {
        append_fixed_row(data_dir, &measurement, &values)
    }
}

fn parse_fields(field_set: &str) -> Result<Vec<(String, String)>, Error> {
    if field_set.is_empty() {
        return Err(Error::new("ILP line requires at least one field"));
    }
    parse_pairs(split_unescaped_quoted(field_set, ',').into_iter(), "field")
}

fn parse_pairs<'a>(
    pairs: impl Iterator<Item = &'a str>,
    kind: &str,
) -> Result<Vec<(String, String)>, Error> {
    pairs
        .map(|field| {
            let separator = find_unescaped(field, '=')
                .ok_or_else(|| Error::new(format!("ILP {kind} must use name=value syntax")))?;
            let name = unescape(&field[..separator])?;
            let value = if kind == "tag" {
                unescape(&field[separator + 1..])?
            } else {
                field[separator + 1..].to_string()
            };
            if name.is_empty() || value.is_empty() || name.contains('\t') || value.contains('\t') {
                return Err(Error::new(format!("ILP {kind} is empty or contains a tab")));
            }
            Ok((name, value))
        })
        .collect()
}

fn row_values(
    table: &Table,
    timestamp_index: usize,
    timestamp_micros: i64,
    tags: Vec<(String, String)>,
    fields: Vec<(String, String)>,
) -> Result<Vec<Scalar>, Error> {
    let mut values = vec![None; table.meta.columns.len()];
    values[timestamp_index] = Some(Scalar::Timestamp(timestamp_micros));
    let mut seen = vec![false; table.meta.columns.len()];
    for (name, text) in tags {
        let index = table
            .column_index(&name)
            .ok_or_else(|| Error::new(format!("unknown ILP tag `{name}`")))?;
        if index == timestamp_index
            || table.meta.columns[index].tag != qdb_types::TAG_SYMBOL
            || std::mem::replace(&mut seen[index], true)
        {
            return Err(Error::new(format!(
                "ILP tag `{name}` must target a distinct SYMBOL column"
            )));
        }
        values[index] = Some(Scalar::Text(text));
    }
    for (name, text) in fields {
        let index = table
            .column_index(&name)
            .ok_or_else(|| Error::new(format!("unknown ILP field `{name}`")))?;
        if index == timestamp_index || std::mem::replace(&mut seen[index], true) {
            return Err(Error::new(format!(
                "duplicate or timestamp ILP field `{name}`"
            )));
        }
        values[index] = Some(parse_value(&table.meta.columns[index], &text)?);
    }
    table
        .meta
        .columns
        .iter()
        .enumerate()
        .map(|(index, column)| match values[index].take() {
            Some(value) => Ok(value),
            None => null_value(column),
        })
        .collect()
}

fn null_value(column: &ColumnMeta) -> Result<Scalar, Error> {
    match column.tag {
        qdb_types::TAG_INT
        | qdb_types::TAG_LONG
        | qdb_types::TAG_DATE
        | qdb_types::TAG_TIMESTAMP
        | qdb_types::TAG_SYMBOL
        | qdb_types::TAG_STRING
        | qdb_types::TAG_VARCHAR
        | qdb_types::TAG_FLOAT
        | qdb_types::TAG_DOUBLE => Ok(Scalar::Null),
        _ => Err(Error::new(format!(
            "ILP row defaults are unsupported for {} column `{}`",
            qdb_types::type_name(column.tag),
            column.name
        ))),
    }
}

fn parse_value(column: &ColumnMeta, text: &str) -> Result<Scalar, Error> {
    use qdb_types::*;
    let invalid = || {
        Error::new(format!(
            "invalid ILP value for {} column `{}`",
            type_name(column.tag),
            column.name
        ))
    };
    match column.tag {
        TAG_BOOLEAN => match text {
            "t" | "T" | "true" | "True" | "TRUE" => Ok(Scalar::Boolean(true)),
            "f" | "F" | "false" | "False" | "FALSE" => Ok(Scalar::Boolean(false)),
            _ => Err(invalid()),
        },
        TAG_BYTE if text.ends_with('i') => text[..text.len() - 1]
            .parse::<i8>()
            .map(Scalar::Byte)
            .map_err(|_| invalid()),
        TAG_SHORT if text.ends_with('i') => text[..text.len() - 1]
            .parse::<i16>()
            .map(Scalar::Short)
            .map_err(|_| invalid()),
        TAG_INT if text.ends_with('i') => text[..text.len() - 1]
            .parse::<i32>()
            .map(Scalar::Int)
            .map_err(|_| invalid()),
        TAG_LONG if text.ends_with('i') => text[..text.len() - 1]
            .parse::<i64>()
            .map(Scalar::Long)
            .map_err(|_| invalid()),
        TAG_FLOAT => text
            .parse::<f32>()
            .map(Scalar::Float)
            .map_err(|_| invalid()),
        TAG_DOUBLE => text
            .parse::<f64>()
            .map(Scalar::Double)
            .map_err(|_| invalid()),
        TAG_STRING | TAG_VARCHAR => decode_quoted_string(text).map(Scalar::Text),
        _ => Err(invalid()),
    }
}

fn find_unescaped(input: &str, delimiter: char) -> Option<usize> {
    let mut escaped = false;
    for (index, character) in input.char_indices() {
        if escaped {
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == delimiter {
            return Some(index);
        }
    }
    None
}

fn rfind_unescaped(input: &str, delimiter: char) -> Option<usize> {
    let mut separators = Vec::new();
    let mut escaped = false;
    for (index, character) in input.char_indices() {
        if escaped {
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == delimiter {
            separators.push(index);
        }
    }
    separators.pop()
}

fn split_unescaped(input: &str, delimiter: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    while let Some(relative) = find_unescaped(&input[start..], delimiter) {
        let separator = start + relative;
        parts.push(&input[start..separator]);
        start = separator + delimiter.len_utf8();
    }
    parts.push(&input[start..]);
    parts
}

fn split_unescaped_quoted(input: &str, delimiter: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut escaped = false;
    let mut quoted = false;
    for (index, character) in input.char_indices() {
        if escaped {
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if character == '"' {
            quoted = !quoted;
        } else if character == delimiter && !quoted {
            parts.push(&input[start..index]);
            start = index + delimiter.len_utf8();
        }
    }
    parts.push(&input[start..]);
    parts
}

fn decode_quoted_string(input: &str) -> Result<String, Error> {
    let Some(inner) = input
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
    else {
        return Err(Error::new("ILP STRING fields must be double-quoted"));
    };
    let mut output = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(character) = chars.next() {
        match character {
            '\\' => output.push(
                chars
                    .next()
                    .ok_or_else(|| Error::new("ILP STRING field ends with an incomplete escape"))?,
            ),
            '"' => return Err(Error::new("ILP STRING field contains an unescaped quote")),
            character => output.push(character),
        }
    }
    Ok(output)
}

fn unescape(input: &str) -> Result<String, Error> {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars();
    while let Some(character) = chars.next() {
        if character == '\\' {
            output.push(
                chars
                    .next()
                    .ok_or_else(|| Error::new("ILP line ends with an incomplete escape"))?,
            );
        } else {
            output.push(character);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_escaped_tag_delimiters_like_line_protocol() {
        let pairs = parse_pairs(
            split_unescaped(r"site=west\ bay\,east\=zone", ',').into_iter(),
            "tag",
        )
        .unwrap();
        assert_eq!(pairs, vec![("site".into(), "west bay,east=zone".into())]);
    }

    #[test]
    fn rejects_an_incomplete_escape() {
        let error =
            parse_pairs(split_unescaped("site=west\\", ',').into_iter(), "tag").unwrap_err();
        assert!(error.message.contains("incomplete escape"));
    }

    #[test]
    fn parses_quoted_string_fields_with_delimiters_and_escapes() {
        let fields = parse_fields("text=\"hello, \\\"world\\\"\"").unwrap();
        assert_eq!(
            fields,
            vec![(
                String::from("text"),
                String::from("\"hello, \\\"world\\\"\"")
            )]
        );
        assert_eq!(
            decode_quoted_string(&fields[0].1).unwrap(),
            "hello, \"world\""
        );
    }
}
