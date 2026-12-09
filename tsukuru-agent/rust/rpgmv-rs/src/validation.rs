mod mappings;
mod output;
mod quality;
mod references;
#[cfg(test)]
mod tests;

pub use output::{
    assert_plugin_source_matches_backup, can_preserve_plugin_source, publish_legacy_output,
    validate_output,
};
pub use quality::{
    event_lists, inspect_message_quality, message_blocks, MessageBlock, MessageLine,
};

use core_policy_rs::{
    js_json,
    path_safety::{
        find_linked_path_component, is_symlink_or_reparse, resolve_contained_path_without_links,
        resolve_lexical,
    },
    types::{internal_operation_error, OperationError},
};
use serde_json::{json, Map, Value};
use std::{collections::HashSet, fs, path::Path};
use tyrano_validation_rs::shared::finalize_validation_report;

type Parsed = Map<String, Value>;
type OpResult<T> = Result<T, OperationError>;

const ARRAY_ROOTS: &[&str] = &[
    "Actors.json",
    "Animations.json",
    "Armors.json",
    "Classes.json",
    "CommonEvents.json",
    "Enemies.json",
    "Items.json",
    "MapInfos.json",
    "Skills.json",
    "States.json",
    "Tilesets.json",
    "Troops.json",
    "Weapons.json",
];

fn map_file(file: &str, three_digits: bool) -> bool {
    let bytes = file.as_bytes();
    bytes.len() > 8
        && bytes[..3].eq_ignore_ascii_case(b"map")
        && bytes[bytes.len() - 5..].eq_ignore_ascii_case(b".json")
        && (!three_digits || bytes.len() == 11)
        && bytes[3..bytes.len() - 5].iter().all(u8::is_ascii_digit)
}

fn issue(code: &str, severity: &str, file: Option<&str>, id: Option<&str>, message: &str) -> Value {
    let mut issue = json!({"code":code, "severity":severity, "file":file});
    if let Some(id) = id {
        issue["entryId"] = json!(id);
    }
    issue["message"] = json!(message);
    issue
}

fn number(value: &Value) -> String {
    js_json::stringify(value)
}

fn json_files(dir: &Path, backup: bool, issues: &mut Vec<Value>) -> OpResult<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).map_err(|_| internal_operation_error())? {
        let entry = entry.map_err(|_| internal_operation_error())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let json = name.to_ascii_lowercase().ends_with(".json");
        if !(json || !backup && name == "Backup") {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path()).map_err(|_| internal_operation_error())?;
        if is_symlink_or_reparse(&meta) {
            let (file, message) = if backup {
                (
                    format!("Backup/{name}"),
                    "RPG Backup JSON 경로에 심볼릭 링크/정션을 사용할 수 없습니다",
                )
            } else {
                (
                    name,
                    "RPG 데이터/Backup JSON 경로에 심볼릭 링크/정션을 사용할 수 없습니다",
                )
            };
            issues.push(issue(
                "RPG_LINKED_PATH",
                "critical",
                Some(&file),
                None,
                message,
            ));
        } else if json && meta.is_file() && !name.starts_with("._") {
            names.push(name);
        }
    }
    names.sort_by(|l, r| l.encode_utf16().cmp(r.encode_utf16()));
    Ok(names)
}

fn parse_files(dir: &Path, names: &[String], issues: &mut Vec<Value>) -> (Parsed, Value) {
    let mut utf8 = 0;
    let mut unknown = 0;
    let mut parsed = Parsed::new();
    for name in names {
        let mut surrogate = None;
        let value = fs::read_to_string(dir.join(name)).ok().and_then(|text| {
            utf8 += 1;
            // TextDecoder ignores the BOM, then the Node parser strips one more.
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            let text = text.strip_prefix('\u{feff}').unwrap_or(text);
            match js_json::parse(text) {
                Ok(value) => Some(value),
                Err(_) => {
                    surrogate = crate::game_json::surrogate_error(name, text.as_bytes());
                    None
                }
            }
        });
        let Some(value) = value else {
            unknown += 1;
            issues.push(issue(
                "RPG_JSON_PARSE_ERROR",
                "critical",
                Some(name),
                None,
                surrogate
                    .as_ref()
                    .map(|e| e.message.as_str())
                    .unwrap_or("RPG JSON 파일을 UTF-8 JSON으로 읽거나 파싱할 수 없습니다"),
            ));
            continue;
        };
        let wants_array = ARRAY_ROOTS.contains(&name.as_str());
        let wants_object = name == "System.json" || map_file(name, true);
        if wants_array && !value.is_array() || wants_object && !value.is_object() {
            let kind = if wants_array { "array" } else { "object" };
            issues.push(issue(
                "RPG_ROOT_TYPE_MISMATCH",
                "error",
                Some(name),
                None,
                &format!("RPG JSON 루트 타입이 엔진 규칙과 다릅니다: {kind} 필요"),
            ));
        }
        if wants_array {
            for (index, item) in value.as_array().into_iter().flatten().enumerate().skip(1) {
                if item["id"].as_f64().is_some_and(|id| id != index as f64) {
                    issues.push(issue(
                        "RPG_ID_INDEX_MISMATCH",
                        "error",
                        Some(name),
                        Some(&index.to_string()),
                        &format!(
                            "RPG 데이터 id가 배열 index와 다릅니다: {} != {index}",
                            number(&item["id"])
                        ),
                    ));
                }
            }
        }
        parsed.insert(name.clone(), value);
    }
    (parsed, json!({"utf8":utf8,"shiftJis":0,"unknown":unknown}))
}

fn is_reference(issue: &Value) -> bool {
    matches!(
        issue["code"].as_str(),
        Some("RPG_REFERENCE_MISSING" | "RPG_MAP_FILE_MISSING")
    )
}

fn reference_key(issue: &Value) -> String {
    json!([
        issue["code"],
        issue["file"],
        issue["entryId"],
        issue["message"]
    ])
    .to_string()
}

fn apply_baseline(issues: &mut [Value], keys: HashSet<String>) {
    for item in issues
        .iter_mut()
        .filter(|issue| is_reference(issue) && keys.contains(&reference_key(issue)))
    {
        item["code"] = json!(format!("{}_BASELINE", item["code"].as_str().unwrap_or("")));
        item["severity"] = json!("warning");
        item["message"] = json!(format!(
            "원본 Backup 기준선에도 존재하는 손상입니다: {}",
            item["message"].as_str().unwrap_or("")
        ));
    }
}

fn inspect(root: &Path, manifest: &Value, compare_backup: bool) -> OpResult<Value> {
    if find_linked_path_component(root)
        .map_err(|_| internal_operation_error())?
        .is_some()
    {
        return Err(internal_operation_error());
    }
    let mut issues = Vec::new();
    let root_files = json_files(root, false, &mut issues)?;
    let backup = root.join("Backup");
    let backup_present =
        resolve_contained_path_without_links(root, Some("Backup")).is_ok() && backup.is_dir();
    let backups = if backup_present {
        json_files(&backup, true, &mut issues)?
    } else {
        Vec::new()
    };
    let from_backup = root_files.is_empty() && backup_present;
    let (json_root, names) = if from_backup {
        (backup.as_path(), backups)
    } else {
        (root, root_files)
    };
    let (parsed, counts) = parse_files(json_root, &names, &mut issues);
    let entries = manifest["entries"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let invalid = mappings::inspect_entries(root, entries, &mut issues)?;
    references::inspect(&parsed, &mut issues);
    if compare_backup && backup_present && issues.iter().any(is_reference) {
        let baseline = if from_backup {
            issues
                .iter()
                .filter(|v| is_reference(v))
                .map(reference_key)
                .collect()
        } else {
            inspect(&backup, &Value::Null, false)?["issues"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| is_reference(v))
                .map(reference_key)
                .collect()
        };
        apply_baseline(&mut issues, baseline);
    }
    let blocking = issues.iter().filter(|i| i["severity"] != "warning").count();
    let mut report = json!({"profile":"rpgmv","ok":blocking==0,"filesChecked":names.len(),"entriesChecked":entries.len(),
        "validEntries":entries.len()-invalid,"invalidEntries":invalid,"encodingCounts":counts,"encodingWarnings":0,
        "tokenErrors":blocking,"issues":issues});
    finalize_validation_report(&mut report).map_err(|_| internal_operation_error())?;
    Ok(report)
}

pub fn inspect_project(root: &Path, manifest: &Value) -> OpResult<Value> {
    inspect(&resolve_lexical(root), manifest, true)
}
