use crate::encoding::decode_encoding;
use crate::js_json::js_text;
use crate::path_safety::relative_path_string;
use chrono::{SecondsFormat, Utc};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

pub const MANIFEST_FILE: &str = "manifest.json";
pub const MANIFEST_SCHEMA_VERSION: i64 = 1;

pub fn sha256_bytes(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub fn sha256_text(text: &str) -> String {
    sha256_bytes(text.as_bytes())
}

pub fn create_manifest(format: &str) -> Value {
    json!({
        "schemaVersion": MANIFEST_SCHEMA_VERSION,
        "format": format,
        "createdAt": Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        "entries": [],
    })
}

// Object.keys enumerates integer-index properties before other own properties.
fn properties(object: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut entries: Vec<_> = object.iter().collect();
    entries.sort_by_cached_key(|(key, _)| {
        key.parse::<u32>()
            .ok()
            .filter(|index| *index != u32::MAX && index.to_string() == key.as_str())
            .unwrap_or(u32::MAX)
    });
    entries
}

fn line_number(key: &str) -> Value {
    let key =
        key.trim_start_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'));
    let (negative, value) = match key.strip_prefix('-') {
        Some(tail) => (true, tail),
        None => (false, key.strip_prefix('+').unwrap_or(key)),
    };
    let (radix, digits) = match value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        Some(tail) => (16, tail),
        None => (10, value),
    };
    let len = digits
        .bytes()
        .take_while(|b| char::from(*b).is_digit(radix))
        .count();
    if len == 0 {
        return Value::Null;
    } // JSON.stringify(NaN)
    if let Ok(number) = i64::from_str_radix(&digits[..len], radix) {
        return json!(if negative { -number } else { number });
    }
    let number = if radix == 10 {
        digits[..len].parse().unwrap_or(f64::INFINITY)
    } else {
        digits[..len].chars().fold(0.0, |n, c| {
            n * 16.0 + f64::from(c.to_digit(16).unwrap_or(0))
        })
    };
    json!(if negative { -number } else { number })
}

pub fn build_rpg_manifest(gb: &Value) -> Value {
    let mut manifest = create_manifest("rpgmv");
    let mut entries = Vec::new();
    if let Some(gb_obj) = gb.as_object() {
        for (jpath, file_entry) in properties(gb_obj) {
            let extract_file = if jpath == "ext_javascript.json" {
                "ext_javascript.js".to_string()
            } else {
                let stem = Path::new(jpath)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(jpath);
                format!("{stem}.txt")
            };
            if let Some(data_obj) = file_entry.get("data").and_then(Value::as_object) {
                for (cid, entry) in properties(data_obj) {
                    let line_start = line_number(cid);
                    let origin = js_text(entry.get("origin"));
                    let origin_text = entry
                        .get("originText")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let val_str = js_text(entry.get("val"));
                    let end_line = entry
                        .get("m")
                        .filter(|v| !v.is_null())
                        .unwrap_or(&line_start);
                    let qpath = entry
                        .get("qpath")
                        .filter(|v| !v.is_null())
                        .cloned()
                        .unwrap_or_else(|| json!(""));

                    let mut mv = Map::new();
                    mv.insert("qpath".to_string(), json!(qpath));
                    if let Some(conf) = entry.get("conf") {
                        mv.insert("conf".to_string(), conf.clone());
                    }
                    mv.insert("endLine".to_string(), json!(end_line));
                    if let Some(origin) = entry.get("origin") {
                        mv.insert("originFile".to_string(), origin.clone());
                    }

                    entries.push(json!({
                        "id": format!("{origin}#{val_str}"),
                        "sourceFile": format!("Backup/{origin}"),
                        "dataPath": val_str,
                        "extractFile": extract_file,
                        "lineStart": line_start,
                        "lineEnd": end_line,
                        "hash": sha256_text(origin_text),
                        "encoding": "utf8",
                        "nullTerminated": false,
                        "mv": Value::Object(mv),
                    }));
                }
            }
        }
    }
    if let Some(obj) = manifest.as_object_mut() {
        obj.insert("entries".to_string(), Value::Array(entries));
    }
    manifest
}

pub fn build_wolf_manifest(
    ext_data: &Value,
    source_dir: &str,
    encoding: &str,
    wolf_ver: u32,
) -> Value {
    let mut manifest = create_manifest("wolf");
    let mut entries = Vec::new();
    if let Some(items) = ext_data.as_array() {
        for (idx, item) in items.iter().enumerate() {
            let raw_bytes: Vec<u8> = item
                .get("str")
                .and_then(|s| s.get("str"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|b| b.as_u64().map(|v| v as u8))
                        .collect()
                })
                .unwrap_or_default();
            let mut decoded = decode_encoding(&raw_bytes, wolf_ver).replace("\\\\", "\\\\\\\\");
            if decoded.ends_with('\0') {
                decoded.pop();
            }
            let source_file = item.get("sourceFile").and_then(Value::as_str).unwrap_or("");
            let rel = if !source_dir.is_empty() {
                relative_path_string(Path::new(source_dir), Path::new(source_file))
            } else {
                source_file.to_string()
            };
            let effective_rel = if rel.is_empty() {
                source_file.to_string()
            } else {
                rel
            };
            let mut lines: Vec<i64> = item
                .get("textLineNumber")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_i64).collect())
                .unwrap_or_default();
            lines.sort_unstable();
            let line_start = lines.first().copied().unwrap_or(0);
            let line_end = lines.last().map(|last| last + 1).unwrap_or(0);
            let extract_file = item
                .get("extractFile")
                .and_then(Value::as_str)
                .unwrap_or("");
            let code_str = item.get("codeStr").and_then(Value::as_str).unwrap_or("");
            let ends_with_null = item
                .get("endsWithNull")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let str_obj = item.get("str");
            let pos1 = str_obj
                .and_then(|s| s.get("pos1"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let pos2 = str_obj
                .and_then(|s| s.get("pos2"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let pos3 = str_obj
                .and_then(|s| s.get("pos3"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let len = str_obj
                .and_then(|s| s.get("len"))
                .and_then(Value::as_i64)
                .unwrap_or(0);

            entries.push(json!({
                "id": format!("{effective_rel}#{idx}"),
                "sourceFile": effective_rel,
                "dataPath": code_str,
                "extractFile": format!("Texts/{extract_file}.txt"),
                "lineStart": line_start,
                "lineEnd": line_end,
                "hash": sha256_text(&decoded),
                "encoding": encoding,
                "nullTerminated": ends_with_null,
                "wolf": {
                    "sourceFile": source_file,
                    "pos1": pos1,
                    "pos2": pos2,
                    "pos3": pos3,
                    "len": len,
                },
            }));
        }
    }
    if let Some(obj) = manifest.as_object_mut() {
        obj.insert("entries".to_string(), Value::Array(entries));
    }
    manifest
}
