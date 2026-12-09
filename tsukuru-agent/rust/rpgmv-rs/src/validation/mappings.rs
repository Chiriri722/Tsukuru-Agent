use super::{issue, OpResult};
use core_policy_rs::{
    js_json, manifest::sha256_text, path_safety::resolve_contained_path_without_links,
    types::internal_operation_error,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

fn data_path<'a>(mut value: &'a Value, path: &str) -> Option<&'a Value> {
    if path.is_empty() {
        return None;
    }
    for key in path.split('.') {
        value = if value.is_array() {
            let i = key.parse::<usize>().ok()?;
            if i.to_string() != key {
                return None;
            }
            value.get(i)?
        } else {
            value.get(key)?
        };
    }
    Some(value)
}

fn line_index(value: &Value) -> Option<usize> {
    let n = value.as_f64()?;
    (n.fract() == 0.0 && n >= 0.0 && n < usize::MAX as f64).then_some(n as usize)
}

/// Recover the current container and whether the last complete string was an object key.
/// serde_json groups several different truncated inputs under one EOF error.
fn context(prefix: &str) -> (Option<u8>, bool) {
    let mut parents = Vec::new();
    let mut string = false;
    let mut was_key = false;
    let mut previous = None;
    let mut bytes = prefix.bytes();
    while let Some(byte) = bytes.next() {
        if string {
            match byte {
                b'\\' => {
                    bytes.next();
                }
                b'"' => {
                    string = false;
                    previous = Some(byte);
                }
                _ => {}
            }
        } else {
            match byte {
                b'"' => {
                    was_key =
                        parents.last() == Some(&b'{') && matches!(previous, Some(b'{' | b','));
                    string = true;
                }
                b'{' | b'[' => parents.push(byte),
                b'}' | b']' => {
                    parents.pop();
                }
                b' ' | b'\t' | b'\r' | b'\n' => continue,
                _ => {}
            }
            previous = Some(byte);
        }
    }
    (parents.pop(), was_key)
}

fn syntax_error(text: &str, error: &serde_json::Error) -> String {
    // V8 reports positions in UTF-16 code units. serde_json columns count bytes.
    let line_start: usize = text
        .split_inclusive('\n')
        .take(error.line().saturating_sub(1))
        .map(str::len)
        .sum();
    let mut byte = if error.is_eof() {
        text.len()
    } else {
        (line_start + error.column().saturating_sub(1)).min(text.len())
    };
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    let description = error.to_string();
    let description = description
        .split(" at line ")
        .next()
        .unwrap_or(&description);
    let mut kind = description;
    if matches!(kind, "EOF while parsing a string" | "invalid escape") {
        let prefix = &text[..byte];
        if let Some((slash, _)) = prefix.rmatch_indices("\\u").next() {
            let escaped = prefix[..slash]
                .bytes()
                .rev()
                .take_while(|b| *b == b'\\')
                .count()
                % 2
                != 0;
            if !escaped && byte - slash <= 6 {
                let start = slash + 2;
                let digits = text.as_bytes()[start..]
                    .iter()
                    .take(4)
                    .take_while(|b| b.is_ascii_hexdigit())
                    .count();
                if digits < 4 {
                    byte = start + digits;
                    kind = "invalid unicode escape";
                }
            }
        }
    }
    let prefix = &text[..byte];
    let prior = prefix
        .trim_end_matches([' ', '\t', '\r', '\n'])
        .chars()
        .next_back();
    let positional = match kind {
        "key must be a string" | "EOF while parsing an object" if prior == Some('{') => {
            Some("Expected property name or '}'")
        }
        "key must be a string"
        | "trailing comma"
        | "EOF while parsing an object"
        | "EOF while parsing a value"
            if prior == Some(',') && context(prefix).0 == Some(b'{') =>
        {
            Some("Expected double-quoted property name")
        }
        "expected `:`" => Some("Expected ':' after property name"),
        "EOF while parsing an object" if prior == Some('"') && context(prefix).1 => {
            Some("Expected ':' after property name")
        }
        "expected `,` or `]`" | "EOF while parsing a list"
            if prior != Some('[') && prior != Some(',') =>
        {
            Some("Expected ',' or ']' after array element")
        }
        "expected `,` or `}`" | "EOF while parsing an object" => {
            Some("Expected ',' or '}' after property value")
        }
        "invalid number" | "EOF while parsing a value" if prefix.ends_with('.') => {
            Some("Unterminated fractional number")
        }
        "invalid number" | "EOF while parsing a value"
            if prefix.trim_end_matches(['+', '-']).ends_with(['e', 'E']) =>
        {
            Some("Exponent part is missing a number")
        }
        "invalid number" | "EOF while parsing a value" if prefix.ends_with('-') => {
            Some("No number after minus sign")
        }
        "invalid number" if prior == Some('0') => Some("Unexpected number"),
        "invalid unicode escape" => Some("Bad Unicode escape"),
        "EOF while parsing a string"
            if prefix.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 0 =>
        {
            Some("Unterminated string")
        }
        "invalid escape" => Some("Bad escaped character"),
        "control character (\\u0000-\\u001F) found while parsing a string" => {
            Some("Bad control character in string literal")
        }
        "trailing characters" => Some("Unexpected non-whitespace character after JSON"),
        _ => None,
    };
    if let Some(label) = positional {
        let units = prefix.encode_utf16().count();
        let lines = prefix.replace("\r\n", "\n").replace('\r', "\n");
        let line = lines.bytes().filter(|b| *b == b'\n').count() + 1;
        let col = lines
            .rsplit('\n')
            .next()
            .unwrap_or("")
            .encode_utf16()
            .count()
            + 1;
        let where_ = if kind == "trailing characters" {
            ""
        } else {
            " in JSON"
        };
        return format!(
            "SyntaxError: {label}{where_} at position {units} (line {line} column {col})"
        );
    }
    let Some(token) = text[byte..].chars().next() else {
        return "SyntaxError: Unexpected end of JSON input".into();
    };
    if matches!(text, "undefined" | "NaN" | "Infinity" | "[object Object]") {
        return format!("SyntaxError: \"{text}\" is not valid JSON");
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let pos = prefix.encode_utf16().count();
    let (lo, hi) = if units.len() <= 20 {
        (0, units.len())
    } else {
        (pos.saturating_sub(10), (pos + 10).min(units.len()))
    };
    let preview = String::from_utf16_lossy(&units[lo..hi]);
    format!(
        "SyntaxError: Unexpected token '{token}', {}\"{preview}\"{} is not valid JSON",
        if lo > 0 { "..." } else { "" },
        if hi < units.len() { "..." } else { "" }
    )
}

struct Source {
    relative: String,
    parsed: Result<Value, String>,
}

pub(super) fn inspect_entries(
    root: &Path,
    entries: &[Value],
    issues: &mut Vec<Value>,
) -> OpResult<usize> {
    let mut ids = HashSet::new();
    let mut text_files = HashMap::<&str, Option<Vec<String>>>::new();
    let mut sources = HashMap::<&str, Option<Source>>::new();
    let mut invalid = 0;
    let extract = root.join("Extract");
    for (index, entry) in entries.iter().enumerate() {
        let default_id = format!("(entry-{index})");
        let id = entry["id"].as_str().unwrap_or(&default_id);
        let before = issues.len();
        let mut fail = |code, msg: &str, file: Option<&str>| {
            issues.push(issue(code, "critical", file, Some(id), msg))
        };
        if !ids.insert(id.to_owned()) {
            fail(
                "RPG_MANIFEST_DUPLICATE_ID",
                "RPG manifest에 중복 id가 있습니다",
                None,
            );
        }
        let extract_file = entry["extractFile"].as_str();
        let lines = match text_files.entry(extract_file.unwrap_or("")) {
            std::collections::hash_map::Entry::Occupied(slot) => slot.into_mut(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                let target = contained(&extract, extract_file);
                let lines = if let Some(path) = target {
                    if !path.is_file() {
                        return Err(internal_operation_error());
                    }
                    let bytes = fs::read(path).map_err(|_| internal_operation_error())?;
                    Some(
                        String::from_utf8_lossy(&bytes)
                            .split('\n')
                            .map(str::to_owned)
                            .collect(),
                    )
                } else {
                    None
                };
                slot.insert(lines)
            }
        };
        if let Some(lines) = lines {
            let start = line_index(&entry["lineStart"]);
            let end = line_index(&entry["lineEnd"]);
            if let Some((a, b)) = start.zip(end).filter(|(a, b)| a < b && *b <= lines.len()) {
                let hash = sha256_text(&lines[a..b].join("\n"));
                if !entry["hash"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&hash))
                {
                    fail(
                        "RPG_EXTRACT_HASH_MISMATCH",
                        "RPG 추출 텍스트 해시가 manifest와 다릅니다",
                        extract_file,
                    );
                }
            } else {
                fail(
                    "RPG_LINE_MAPPING_INVALID",
                    &format!(
                        "RPG 추출 줄 범위가 올바르지 않습니다: {}..{} / {}",
                        js_json::js_text(entry.get("lineStart")),
                        js_json::js_text(entry.get("lineEnd")),
                        lines.len()
                    ),
                    extract_file,
                );
            }
        } else {
            fail(
                "RPG_EXTRACT_FILE_MISSING",
                "RPG 추출 텍스트 파일이 없거나 Extract 밖을 가리킵니다",
                extract_file,
            );
        }

        let name = entry["sourceFile"].as_str();
        let source = sources.entry(name.unwrap_or("")).or_insert_with(|| {
            let path = contained(root, name)?;
            let relative = path
                .strip_prefix(root)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/");
            let parsed = if path.is_dir() {
                Err("Error: EISDIR: illegal operation on a directory, read".into())
            } else if !path.is_file() {
                return None;
            } else {
                fs::read(path).map_err(|e| e.to_string()).and_then(|bytes| {
                    let raw = String::from_utf8_lossy(&bytes);
                    let text = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
                    js_json::parse(text).map_err(|e| syntax_error(text, &e))
                })
            };
            Some(Source { relative, parsed })
        });
        match source {
            None => fail(
                "RPG_SOURCE_FILE_MISSING",
                "RPG manifest 원본 JSON이 없거나 data 폴더 밖을 가리킵니다",
                name,
            ),
            Some(Source {
                relative,
                parsed: Err(error),
            }) => fail(
                "RPG_SOURCE_JSON_PARSE_ERROR",
                &format!("RPG manifest 원본 JSON 파싱에 실패했습니다: {error}"),
                Some(relative),
            ),
            Some(Source {
                relative,
                parsed: Ok(value),
            }) if entry["mv"]["conf"]["isComment"] != true
                && !entry["dataPath"]
                    .as_str()
                    .and_then(|p| data_path(value, p))
                    .is_some_and(Value::is_string) =>
            {
                fail(
                    "RPG_DATA_PATH_INVALID",
                    "RPG manifest dataPath가 원본 문자열을 가리키지 않습니다",
                    Some(relative),
                )
            }
            _ => {}
        }
        invalid += usize::from(issues.len() != before);
    }
    Ok(invalid)
}

fn contained(root: &Path, raw: Option<&str>) -> Option<PathBuf> {
    resolve_contained_path_without_links(root, raw)
        .ok()
        .filter(|p| p.exists())
}
