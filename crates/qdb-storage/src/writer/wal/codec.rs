//! All lengths and integers are little endian. Each file ends in an FNV-1a
//! checksum for accidental damage. Events hold native data/aux column pairs.
use super::*;
use qdb_types::{TAG_STRING, TAG_VARCHAR};

pub(super) fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325u64, |acc, &b| {
        (acc ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

pub(super) fn seal(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.extend_from_slice(&checksum(&bytes).to_le_bytes());
    bytes
}

pub(super) fn verified(bytes: &[u8]) -> Result<&[u8], Error> {
    let (data, hash) = bytes.split_at(bytes.len().saturating_sub(8));
    if checksum(data).to_le_bytes() != hash {
        return Err(Error::new("WAL checksum mismatch"));
    }
    Ok(data)
}

pub(super) fn head(generation: u64, seq: i64) -> Vec<u8> {
    let mut bytes = b"QRHEAD01".to_vec();
    bytes.extend_from_slice(&generation.to_le_bytes());
    bytes.extend_from_slice(&seq.to_le_bytes());
    seal(bytes)
}

pub(super) fn read_head(bytes: &[u8], generation: u64) -> Result<i64, Error> {
    let data = verified(bytes)?;
    if data.len() != 24 || &data[..8] != b"QRHEAD01" || data[8..16] != generation.to_le_bytes() {
        return Err(Error::new("WAL head version or table generation mismatch"));
    }
    i64_at(data, 16, "WAL head sequence")
}

pub(super) fn column<'a>(
    meta: &ColumnMeta,
    values: impl Iterator<Item = &'a Scalar>,
) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let mut data = Vec::new();
    let mut aux = Vec::new();
    if meta.tag == TAG_STRING {
        aux.extend_from_slice(&0u64.to_le_bytes());
    }
    for value in values {
        if meta.tag == TAG_VARCHAR {
            let (entry, payload) = encode_varchar(meta, value, data.len())?;
            data.extend_from_slice(&payload);
            aux.extend_from_slice(&entry);
        } else {
            data.extend_from_slice(&encode_fixed_value(&[], meta, value)?);
            if meta.tag == TAG_STRING {
                aux.extend_from_slice(&(data.len() as u64).to_le_bytes());
            }
        }
    }
    Ok((data, aux))
}

// The reference's dedup comparers order fixed integers by signed value
// and variable-width keys by length, then by their stored bytes.
pub(super) fn compare_dedup_values(tag: i32, left: &Scalar, right: &Scalar) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (left, right) {
        (Scalar::Null, Scalar::Null) => Ordering::Equal,
        (Scalar::Null, _) => Ordering::Less,
        (_, Scalar::Null) => Ordering::Greater,
        (Scalar::Int(a), Scalar::Int(b)) => a.cmp(b),
        (Scalar::Long(a), Scalar::Long(b)) => a.cmp(b),
        (Scalar::Text(a), Scalar::Text(b)) if tag == TAG_STRING => a
            .encode_utf16()
            .count()
            .cmp(&b.encode_utf16().count())
            .then_with(|| {
                a.encode_utf16()
                    .flat_map(u16::to_le_bytes)
                    .cmp(b.encode_utf16().flat_map(u16::to_le_bytes))
            }),
        (Scalar::Text(a), Scalar::Text(b)) => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
        _ => Ordering::Equal,
    }
}

pub(super) fn dedup_key(
    state: &State,
    columns: &[Vec<Scalar>],
    r: usize,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    for &i in &state.keys {
        let col = &state.meta.columns[i];
        let (data, aux) = column(col, std::iter::once(&columns[i][r]))?;
        bytes.extend_from_slice(&(data.len() as u64).to_le_bytes());
        bytes.extend_from_slice(&data);
        bytes.extend_from_slice(&aux);
    }
    Ok(bytes)
}

pub(super) fn encode(
    state: &State,
    seq: i64,
    rows: &[Vec<Scalar>],
    replace: bool,
) -> Result<Vec<u8>, Error> {
    if !replace && rows.is_empty() {
        return Err(Error::new("empty WAL batch"));
    }
    for row in rows {
        if row.len() != state.meta.column_count {
            return Err(Error::new("WAL row width mismatch"));
        }
        let Scalar::Timestamp(time) = row[state.meta.timestamp_index as usize] else {
            return Err(Error::new("WAL requires a non-null designated timestamp"));
        };
        if time == qdb_types::LONG_NULL
            || partition_start(state.meta.partition_by, time).is_none()
            || partition_dir_name(state.meta.partition_by, time).is_none()
        {
            return Err(Error::new("WAL timestamp outside calendar"));
        }
    }
    let mut bytes = if replace { b"QRREP001" } else { b"QREVT001" }.to_vec();
    bytes.extend_from_slice(&state.pos.generation.to_le_bytes());
    bytes.extend_from_slice(&seq.to_le_bytes());
    bytes.extend_from_slice(&(rows.len() as u64).to_le_bytes());
    for (i, col) in state.meta.columns.iter().enumerate() {
        let (data, aux) = column(col, rows.iter().map(|row| &row[i]))?;
        for block in [data, aux] {
            bytes.extend_from_slice(&(block.len() as u64).to_le_bytes());
            bytes.extend_from_slice(&block);
        }
    }
    Ok(seal(bytes))
}

fn block<'a>(buf: &mut &'a [u8]) -> Result<&'a [u8], Error> {
    let length = usize::try_from(i64_at(buf, 0, "WAL block length")?)
        .map_err(|_| Error::new("invalid WAL block length"))?;
    let (data, rest) = buf[8..]
        .split_at_checked(length)
        .ok_or_else(|| Error::new("truncated WAL column"))?;
    *buf = rest;
    Ok(data)
}

pub(super) fn decode(state: &State, seq: i64, bytes: &[u8]) -> Result<Event, Error> {
    let data = verified(bytes)?;
    if data.len() < 32
        || !matches!(&data[..8], b"QREVT001" | b"QRREP001")
        || data[8..16] != state.pos.generation.to_le_bytes()
        || data[16..24] != seq.to_le_bytes()
    {
        return Err(Error::new("wrong WAL version, generation or sequence"));
    }
    let rows = usize::try_from(i64_at(data, 24, "WAL rows")?)
        .map_err(|_| Error::new("invalid WAL row count"))?;
    let mut buf = &data[32..];
    let replace = &data[..8] == b"QRREP001";
    if (!replace && rows == 0) || rows > buf.len() / 8 {
        return Err(Error::new("invalid WAL row count"));
    }
    let mut columns = Vec::new();
    for col in &state.meta.columns {
        let data = block(&mut buf)?;
        let aux = block(&mut buf)?;
        columns.push(crate::column::read_column(
            col,
            rows,
            data,
            Some(aux),
            None,
        )?);
    }
    if !buf.is_empty() {
        return Err(Error::new("trailing bytes in WAL event"));
    }
    Ok(Event { columns, replace })
}
