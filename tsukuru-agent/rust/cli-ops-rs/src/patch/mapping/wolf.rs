//! Edit only the MessagePack spans for line numbers. Cache binaries and unknown
//! legacy fields remain opaque and are copied directly into the final buffer.
use super::super::{corrupt, files::coordinates, OpResult};
use core_policy_rs::{
    js_json,
    path_safety::is_symlink_or_reparse,
    types::{error_codes, OperationError},
};
use rmp::{
    decode::{read_array_len, read_map_len, read_str_len},
    encode::{write_array_len, write_map_len, write_str, write_uint},
    Marker,
};
use rpgmv_rs::formats::{compress_mapping_bytes, inflate_mapping_bytes};
use serde_json::{json, Value};
use std::{collections::HashMap, fs, io::Read, ops::Range, path::Path};

const MAX_COMPRESSED: u64 = 256 * 1024 * 1024;

fn compressed_input(path: &Path) -> Result<Vec<u8>, String> {
    let stat = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !stat.is_file() || is_symlink_or_reparse(&stat) {
        return Err("mapping path is not a regular file".into());
    }
    let too_large = |n| format!("compressed mapping exceeds {MAX_COMPRESSED} bytes: {n}");
    if stat.len() > MAX_COMPRESSED {
        return Err(too_large(stat.len()));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(MAX_COMPRESSED + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_COMPRESSED {
        return Err(too_large(bytes.len() as u64));
    }
    inflate_mapping_bytes(path, &bytes)
}

fn consume<'a>(cursor: &mut &'a [u8], len: usize) -> Result<&'a [u8], String> {
    if len > cursor.len() {
        return Err("Offset is outside the bounds of the DataView".into());
    }
    let (used, rest) = cursor.split_at(len);
    *cursor = rest;
    Ok(used)
}

fn length(cursor: &mut &[u8], width: usize) -> Result<usize, String> {
    Ok(consume(cursor, width)?
        .iter()
        .fold(0, |n, b| n * 256 + usize::from(*b)))
}

fn take_value<'a>(cursor: &mut &'a [u8]) -> Result<&'a [u8], String> {
    // Skip whole values without allocating a deserialized cache or recursing on game data.
    let before = *cursor;
    let mut pending = 1u64;
    while pending != 0 {
        pending -= 1;
        let marker = Marker::from_u8(consume(cursor, 1)?[0]);
        let bytes = match marker {
            Marker::FixPos(_) | Marker::FixNeg(_) | Marker::Null | Marker::True | Marker::False => {
                0
            }
            Marker::Reserved => return Err("Unrecognized type byte: 0xc1".into()),
            Marker::FixStr(n) => usize::from(n),
            Marker::FixMap(n) => {
                pending += u64::from(n) * 2;
                0
            }
            Marker::FixArray(n) => {
                pending += u64::from(n);
                0
            }
            Marker::Array16 | Marker::Array32 | Marker::Map16 | Marker::Map32 => {
                let width = if matches!(marker, Marker::Map16 | Marker::Array16) {
                    2
                } else {
                    4
                };
                let n = length(cursor, width)? as u64;
                pending += if matches!(marker, Marker::Map16 | Marker::Map32) {
                    n * 2
                } else {
                    n
                };
                0
            }
            Marker::U8 | Marker::I8 => 1,
            Marker::U16 | Marker::I16 | Marker::FixExt1 => 2,
            Marker::FixExt2 => 3,
            Marker::U32 | Marker::I32 | Marker::F32 => 4,
            Marker::FixExt4 => 5,
            Marker::U64 | Marker::I64 | Marker::F64 => 8,
            Marker::FixExt8 => 9,
            Marker::FixExt16 => 17,
            Marker::Str8 | Marker::Bin8 => length(cursor, 1)?,
            Marker::Str16 | Marker::Bin16 => length(cursor, 2)?,
            Marker::Str32 | Marker::Bin32 => length(cursor, 4)?,
            Marker::Ext8 => 1 + length(cursor, 1)?,
            Marker::Ext16 => 1 + length(cursor, 2)?,
            Marker::Ext32 => 1 + length(cursor, 4)?,
        };
        if bytes > cursor.len()
            && matches!(
                marker,
                Marker::FixStr(_)
                    | Marker::Str8
                    | Marker::Str16
                    | Marker::Str32
                    | Marker::Bin8
                    | Marker::Bin16
                    | Marker::Bin32
            )
        {
            return Err("Insufficient data".into());
        }
        consume(cursor, bytes)?;
    }
    Ok(&before[..before.len() - cursor.len()])
}

fn key_is(mut key: &[u8], name: &str) -> bool {
    read_str_len(&mut key).is_ok_and(|len| len as usize == name.len() && key == name.as_bytes())
}

fn index(id: &str) -> OpResult<usize> {
    let suffix = id
        .rsplit('#')
        .next()
        .unwrap_or("")
        .trim_start_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}');
    let digits = suffix.strip_prefix(['+', '-']).unwrap_or(suffix);
    let end = digits.bytes().take_while(u8::is_ascii_digit).count();
    let n = digits[..end]
        .parse::<u64>()
        .ok()
        .filter(|n| *n <= 9_007_199_254_740_991 && (!suffix.starts_with('-') || *n == 0));
    n.and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| corrupt(format!(".extracteddata 인덱스가 올바르지 않습니다: {id}")))
}

struct Edit {
    range: Range<usize>,
    bytes: Vec<u8>,
}

fn replace_line_numbers(row: &[u8], offset: usize, entry: &Value) -> OpResult<Vec<Edit>> {
    let mut cursor = row;
    let members = read_map_len(&mut cursor).map_err(|_| {
        corrupt(format!(
            ".extracteddata 항목을 찾을 수 없습니다: {}",
            js_json::js_text(entry.get("id"))
        ))
    })?;
    let header_len = row.len() - cursor.len();
    let (start, end) = coordinates(entry).unwrap();
    let mut encoded = Vec::new();
    write_array_len(
        &mut encoded,
        u32::try_from(end - start).map_err(|_| corrupt("Wolf 줄 번호 수가 너무 큽니다"))?,
    )
    .map_err(corrupt)?;
    for line in start..end {
        write_uint(&mut encoded, line as u64).map_err(corrupt)?;
    }
    let mut span = None;
    for _ in 0..members {
        let key = take_value(&mut cursor).map_err(corrupt)?;
        let a = offset + row.len() - cursor.len();
        let value = take_value(&mut cursor).map_err(corrupt)?;
        if key_is(key, "textLineNumber") {
            span = Some(a..a + value.len());
        }
    }
    if let Some(range) = span {
        return Ok(vec![Edit {
            range,
            bytes: encoded,
        }]);
    }
    let mut header = Vec::new();
    write_map_len(
        &mut header,
        members
            .checked_add(1)
            .ok_or_else(|| corrupt("Wolf 항목이 너무 큽니다"))?,
    )
    .map_err(corrupt)?;
    let mut field = Vec::new();
    write_str(&mut field, "textLineNumber").map_err(corrupt)?;
    field.extend(encoded);
    let at = offset + row.len();
    Ok(vec![
        Edit {
            range: offset..offset + header_len,
            bytes: header,
        },
        Edit {
            range: at..at,
            bytes: field,
        },
    ])
}

pub(super) fn regenerate(path: &Path, groups: &[Vec<&Value>]) -> OpResult<Vec<u8>> {
    let bad = |cause: String| {
        OperationError::new(
            error_codes::MAPPING_CORRUPT,
            "Wolf .extracteddata 파싱에 실패했습니다",
            Some(json!({"edPath":path,"cause":cause})),
        )
    };
    let shape = || corrupt("Wolf .extracteddata ext 매핑이 올바르지 않습니다");
    let bytes = compressed_input(path).map_err(bad)?;
    let trailing = |remaining: usize| {
        bad(format!(
            "Extra {remaining} of {} byte(s) found at buffer[{}]",
            bytes.len(),
            bytes.len() - remaining
        ))
    };
    let mut cursor = bytes.as_slice();
    let members = match read_map_len(&mut cursor) {
        Ok(members) => members,
        Err(_) => {
            let mut input = bytes.as_slice();
            take_value(&mut input).map_err(bad)?;
            return Err(if input.is_empty() {
                shape()
            } else {
                trailing(input.len())
            });
        }
    };
    let mut found = None;
    for _ in 0..members {
        let key = take_value(&mut cursor).map_err(bad)?;
        let offset = bytes.len() - cursor.len();
        let value = take_value(&mut cursor).map_err(bad)?;
        if key_is(key, "ext") {
            found = Some((offset, value));
        }
    }
    if !cursor.is_empty() {
        return Err(trailing(cursor.len()));
    }
    let (offset, ext) = found.ok_or_else(shape)?;
    let mut rows = ext;
    let count = read_array_len(&mut rows).map_err(|_| shape())? as usize;
    let mut selected = HashMap::new();
    for &e in groups.iter().flatten() {
        let id = e["id"].as_str().unwrap_or_default();
        let i = index(id)?;
        if i >= count {
            return Err(corrupt(format!(
                ".extracteddata 항목을 찾을 수 없습니다: {id}"
            )));
        }
        selected.insert(i, e);
    }
    let mut edits = Vec::new();
    for i in 0..count {
        let at = offset + ext.len() - rows.len();
        let row = take_value(&mut rows).map_err(bad)?;
        if let Some(&e) = selected.get(&i) {
            edits.extend(replace_line_numbers(row, at, e)?);
        }
    }
    let mut packed = Vec::with_capacity(bytes.len());
    let mut start = 0;
    for e in edits {
        packed.extend_from_slice(&bytes[start..e.range.start]);
        packed.extend(e.bytes);
        start = e.range.end;
    }
    packed.extend_from_slice(&bytes[start..]);
    Ok(compress_mapping_bytes(&packed))
}
