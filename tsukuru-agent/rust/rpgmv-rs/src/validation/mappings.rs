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
                    js_json::parse(text).map_err(|e| js_json::syntax_error(text, &e))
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
