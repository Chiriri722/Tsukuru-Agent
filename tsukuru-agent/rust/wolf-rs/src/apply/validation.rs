use crate::encoding::decode_wolf_bytes;
use core_policy_rs::{manifest::sha256_text, path_safety::resolve_contained_path_without_links};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use tyrano_validation_rs::shared::finalize_validation_report;

// JSON callers use JavaScript numbers, so 4 and 4.0 must be equivalent.
fn index(value: &Value) -> Option<usize> {
    if let Some(value) = value.as_u64() {
        return usize::try_from(value).ok();
    }
    let value = value.as_f64()?;
    (value.fract() == 0.0 && (0.0..usize::MAX as f64).contains(&value)).then_some(value as usize)
}

fn field_range(wolf: &Value, file_size: usize) -> Option<(usize, usize, usize)> {
    let prefix = index(&wolf["pos1"])?;
    let start = index(&wolf["pos2"])?;
    let end = index(&wolf["pos3"])?;
    let len = index(&wolf["len"])?;
    (prefix.checked_add(4)? == start && start.checked_add(len)? == end && end <= file_size)
        .then_some((prefix, start, end))
}

pub fn inspect_wolf_binary_mappings(root: &Path, manifest: &Value) -> Result<Value, String> {
    let entries = manifest["entries"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut issues = Vec::new();
    let mut files = HashSet::new();
    let mut utf8 = 0;
    let mut shift_jis = 0;
    let mut unknown = 0;
    let mut valid_entries = 0;

    // Entries extracted from one map are adjacent. Retain only that snapshot
    // instead of reopening and loading its entire binary for every message.
    let mut snapshot: Option<(&str, Vec<u8>)> = None;
    for entry in entries {
        let source = entry["sourceFile"].as_str().unwrap_or("");
        let id = entry["id"].as_str().unwrap_or("(unknown)");
        let version = match entry["encoding"].as_str() {
            Some("shift_jis") => {
                shift_jis += 1;
                2
            }
            Some("utf8") => {
                utf8 += 1;
                3
            }
            _ => {
                unknown += 1;
                -1
            }
        };
        let before = issues.len();
        let mut issue = |code: &str, message: &str| {
            issues.push(json!({
                "code": code, "severity": "critical", "file": if source.is_empty() { None } else { Some(source) },
                "entryId": id, "message": message
            }));
        };
        if snapshot.as_ref().map(|s| s.0) != Some(source) {
            let target = resolve_contained_path_without_links(root, Some(source));
            if let Ok(path) = target {
                if path.exists() {
                    snapshot = Some((source, fs::read(path).map_err(|err| err.to_string())?));
                }
            }
        }
        let Some((_, bytes)) = snapshot.as_ref().filter(|s| s.0 == source) else {
            issue(
                "WOLF_SOURCE_MISSING",
                "Wolf 원본 파일이 없거나 데이터 루트 밖을 가리킵니다",
            );
            continue;
        };
        files.insert(source);
        let Some((prefix, start, end)) = field_range(&entry["wolf"], bytes.len()) else {
            issue(
                "WOLF_OFFSET_INVALID",
                "Wolf 길이 prefix offset이 파일 범위를 벗어났습니다",
            );
            continue;
        };
        let length = u32::from_le_bytes(
            bytes[prefix..start]
                .try_into()
                .map_err(|_| "invalid Wolf prefix")?,
        );
        if length as usize != end - start {
            issue(
                "WOLF_LENGTH_PREFIX_MISMATCH",
                &format!(
                    "Wolf 길이 prefix가 manifest와 다릅니다: {length} != {}",
                    end - start
                ),
            );
        }
        let mut payload = &bytes[start..end];
        if entry["nullTerminated"].as_bool() == Some(true) {
            if let Some(content) = payload.strip_suffix(&[0]) {
                payload = content;
            } else {
                issue(
                    "WOLF_NULL_TERMINATOR_MISSING",
                    "Wolf 문자열의 필수 널 종료 바이트가 없습니다",
                );
            }
        }
        let decoded = decode_wolf_bytes(payload, version);
        let actual_hash = sha256_text(&decoded.replace('\\', "\\\\"));
        if !entry["hash"]
            .as_str()
            .is_some_and(|hash| hash.eq_ignore_ascii_case(&actual_hash))
        {
            issue(
                "WOLF_SOURCE_HASH_MISMATCH",
                "Wolf 원문 바이트를 디코딩한 해시가 manifest와 다릅니다",
            );
        }
        if issues.len() == before {
            valid_entries += 1;
        }
    }
    let mut report = json!({
        "profile":"wolf", "ok": valid_entries == entries.len(), "filesChecked":files.len(),
        "entriesChecked":entries.len(), "validEntries":valid_entries, "invalidEntries":entries.len()-valid_entries,
        "encodingCounts":{"utf8":utf8, "shiftJis":shift_jis, "unknown":unknown},
        "encodingWarnings":0, "tokenErrors":0, "issues":issues
    });
    finalize_validation_report(&mut report)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_accept_integral_json_floats_and_reject_overflow_or_inconsistent_lengths() {
        assert_eq!(
            field_range(&json!({"pos1":0.0, "pos2":4, "pos3":4, "len":0}), 4),
            Some((0, 4, 4))
        );
        for wolf in [
            json!({"pos1":usize::MAX, "pos2":3, "pos3":3, "len":0}),
            json!({"pos1":0, "pos2":4, "pos3":4, "len":usize::MAX}),
            json!({"pos1":0.5, "pos2":4, "pos3":4, "len":0}),
        ] {
            assert_eq!(field_range(&wolf, 16), None);
        }
    }
}
