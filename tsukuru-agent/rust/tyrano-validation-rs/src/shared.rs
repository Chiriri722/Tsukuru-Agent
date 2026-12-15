pub mod presentation;

use core_policy_rs::path_safety::{
    find_linked_path_component, is_symlink_or_reparse, resolve_lexical,
};
use core_runtime_rs::rpg_translation_pack::sha256_file_stream;
use icu_collator::{Collator, CollatorBorrowed};
use icu_locale_core::Locale;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

pub fn calculate_verification_score(input: &Value) -> Result<Value, String> {
    if input.is_null() {
        return Err(
            "TypeError: Cannot read properties of null (reading 'extractionCoverage')".into(),
        );
    }
    let mut components = json!({});
    let mut weighted = 0.0;
    for (axis, weight) in [
        ("extractionCoverage", 0.2),
        ("mappingIntegrity", 0.2),
        ("reinsertionValidity", 0.3),
        ("protectedScriptIntegrity", 0.2),
        ("containerIntegrity", 0.1),
    ] {
        let value = input[axis]
            .as_f64()
            .unwrap_or(0.0)
            .round()
            .clamp(0.0, 100.0);
        components[axis] = json!(value as u8);
        weighted += value * weight;
    }
    let total = weighted.round() as u8;
    let issues = match &input["critical"] {
        Value::Array(items) => items.clone(),
        Value::String(text) => text.chars().map(|ch| json!(ch.to_string())).collect(),
        Value::Null => Vec::new(),
        _ => return Err("TypeError: (intermediate value)(intermediate value)(intermediate value) is not iterable".into()),
    };
    let risk = match (issues.is_empty(), total) {
        (false, _) => "critical",
        (_, 90..) => "low",
        (_, 75..) => "medium",
        (_, 50..) => "high",
        _ => "critical",
    };
    let mut result = components.clone();
    result["total"] = json!(total);
    result["risk"] = json!(risk);
    result["ok"] = json!(issues.is_empty() && total >= 75);
    result["issues"] = Value::Array(issues);
    result["components"] = components;
    Ok(result)
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtectedProfile {
    ElectronRpg,
    Gdevelop,
}

const ALL_PROFILES: &[ProtectedProfile] =
    &[ProtectedProfile::ElectronRpg, ProtectedProfile::Gdevelop];

pub fn matches_protected_path(path: &str, profiles: &[ProtectedProfile]) -> bool {
    // JS /i without /u folds ASCII but never folds non-ASCII into ASCII.
    static RPG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?:^|/)(?:package\.json|main\.js|preload[^/]*\.js|electronformz\.js|js/rmmz_[^/]*\.js|js/plugins\.js)$"
    ).expect("static RPG protected paths")
    });
    static GDEVELOP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|/)(?:(?:gdjs|extensions)/[^\r\n\x{2028}\x{2029}]*\.js|code[0-9]*\.js)$")
            .expect("static GDevelop protected paths")
    });
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    profiles.iter().any(|profile| match profile {
        ProtectedProfile::ElectronRpg => RPG.is_match(&normalized),
        ProtectedProfile::Gdevelop => GDEVELOP.is_match(&normalized),
    })
}

#[derive(Debug, Deserialize, Serialize)]
pub struct FileMapEntry {
    pub path: String,
    pub size: u64,
    pub hash: String,
    #[serde(default)]
    pub protected: bool,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiff {
    pub files_changed: u64,
    pub bytes_changed: u64,
    pub protected_files_changed: u64,
    pub protected_bytes_changed: u64,
    pub added_files: u64,
    pub removed_files: u64,
    pub protected_script_damage: u8,
    pub text_bytes_changed: u64,
}

pub fn diff_file_maps(
    before: &[FileMapEntry],
    after: &[FileMapEntry],
    approved: &HashSet<String>,
) -> FileDiff {
    fn by_path(entries: &[FileMapEntry]) -> HashMap<&str, &FileMapEntry> {
        entries
            .iter()
            .map(|entry| (entry.path.as_str(), entry))
            .collect()
    }
    let old = by_path(before);
    let new = by_path(after);
    let paths: HashSet<_> = old.keys().chain(new.keys()).copied().collect();
    let mut diff = FileDiff::default();
    for path in paths {
        let (a, b) = (old.get(path), new.get(path));
        if matches!((a, b), (Some(a), Some(b)) if a.hash == b.hash && a.size == b.size) {
            continue;
        }
        let old_size = a.map_or(0, |e| e.size);
        let new_size = b.map_or(0, |e| e.size);
        let delta = old_size.abs_diff(new_size);
        diff.files_changed += 1;
        diff.added_files += u64::from(a.is_none());
        diff.removed_files += u64::from(b.is_none());
        diff.bytes_changed += delta;
        if (a.is_some_and(|e| e.protected) || b.is_some_and(|e| e.protected))
            && !approved.contains(&path.replace('\\', "/"))
        {
            diff.protected_files_changed += 1;
            diff.protected_bytes_changed += old_size.max(new_size);
            diff.protected_script_damage = 100;
        } else if path.rsplit_once('.').is_some_and(|(_, ext)| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "json" | "txt" | "ks" | "tjs" | "yaml" | "yml" | "csv" | "js" | "html" | "css"
            )
        }) {
            diff.text_bytes_changed += delta;
        }
    }
    diff
}

pub fn snapshot_directory(root: &Path, max_files: usize) -> Result<Vec<FileMapEntry>, String> {
    fn visit(
        root: &Path,
        dir: &Path,
        max_files: usize,
        out: &mut Vec<FileMapEntry>,
    ) -> Result<(), String> {
        let entries: Vec<_> = fs::read_dir(dir)
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        // libuv uses scandir's name order on Unix and native enumeration order on Windows.
        #[cfg(unix)]
        let entries = {
            let mut entries = entries;
            entries.sort_by_cached_key(|entry| entry.file_name());
            entries
        };
        for entry in entries {
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if is_symlink_or_reparse(&meta) {
                return Err(format!(
                    "심볼릭 링크/정션은 검증할 수 없습니다: {}",
                    path.display()
                ));
            }
            if matches!(
                entry.file_name().to_str(),
                Some("Extract" | "_Extract" | "Backup" | "Completed" | ".extracteddata" | ".git")
            ) {
                continue;
            }
            if meta.is_dir() {
                visit(root, &path, max_files, out)?;
            } else if meta.is_file() {
                if out.len() >= max_files {
                    return Err(format!("스냅샷 파일 수 제한 초과: {max_files}"));
                }
                let relative = path
                    .strip_prefix(root)
                    .map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push(FileMapEntry {
                    protected: matches_protected_path(&relative, ALL_PROFILES),
                    path: relative,
                    size: meta.len(),
                    hash: sha256_file_stream(&path)?,
                });
            }
        }
        Ok(())
    }
    let root = resolve_lexical(root);
    if let Some(link) = find_linked_path_component(&root).map_err(|e| e.to_string())? {
        return Err(format!(
            "심볼릭 링크/정션은 검증할 수 없습니다: {}",
            link.display()
        ));
    }
    let mut out = Vec::new();
    visit(&root, &root, max_files, &mut out)?;
    Ok(out)
}

pub fn compare_text(left: &str, right: &str) -> Ordering {
    static COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
        let prefs = sys_locale::get_locale()
            .and_then(|tag| tag.parse::<Locale>().ok())
            .map(Into::into)
            .unwrap_or_default();
        Collator::try_new(prefs, Default::default()).expect("compiled ICU collation data")
    });
    COLLATOR.compare(left, right)
}

fn issue_severity(code: &str) -> Option<&'static str> {
    match code {
        "RPG_ROOT_TYPE_MISMATCH"
        | "RPG_ID_INDEX_MISMATCH"
        | "RPG_REFERENCE_MISSING"
        | "RPG_MAP_FILE_MISSING"
        | "TYRANO_TJS_UNTERMINATED_STRING"
        | "TYRANO_TJS_UNEXPECTED_CLOSER"
        | "TYRANO_TJS_UNTERMINATED_COMMENT"
        | "TYRANO_TJS_UNCLOSED_DELIMITER"
        | "TYRANO_KS_UNTERMINATED_TAG"
        | "TYRANO_KS_UNEXPECTED_CLOSER"
        | "TYRANO_KS_UNCLOSED_BLOCK" => Some("error"),
        "RPG_JSON_PARSE_ERROR"
        | "RPG_MANIFEST_DUPLICATE_ID"
        | "RPG_EXTRACT_FILE_MISSING"
        | "RPG_LINE_MAPPING_INVALID"
        | "RPG_EXTRACT_HASH_MISMATCH"
        | "RPG_SOURCE_FILE_MISSING"
        | "RPG_DATA_PATH_INVALID"
        | "RPG_SOURCE_JSON_PARSE_ERROR"
        | "RPG_LINKED_PATH"
        | "WOLF_SOURCE_MISSING"
        | "WOLF_OFFSET_INVALID"
        | "WOLF_LENGTH_PREFIX_MISMATCH"
        | "WOLF_NULL_TERMINATOR_MISSING"
        | "WOLF_SOURCE_HASH_MISMATCH"
        | "TYRANO_LINKED_PATH" => Some("critical"),
        "RPG_REFERENCE_MISSING_BASELINE"
        | "RPG_MAP_FILE_MISSING_BASELINE"
        | "TYRANO_ENCODING_UNCERTAIN" => Some("warning"),
        _ => None,
    }
}

fn field<'a>(issue: &'a Value, name: &str) -> &'a str {
    issue[name].as_str().unwrap_or_default()
}

pub fn finalize_validation_report(report: &mut Value) -> Result<(), String> {
    let issues = report["issues"]
        .as_array_mut()
        .ok_or("expected a validation issues array")?;
    for issue in issues.iter_mut() {
        if let Some(severity) = issue_severity(field(issue, "code")) {
            issue["severity"] = json!(severity);
        }
    }
    let severity = |issue: &Value| match field(issue, "severity") {
        "critical" => 0,
        "error" => 1,
        _ => 2,
    };
    issues.sort_by(|a, b| {
        let text = |name| compare_text(field(a, name), field(b, name));
        let number = |name: &str| {
            a[name]
                .as_i64()
                .unwrap_or(0)
                .cmp(&b[name].as_i64().unwrap_or(0))
        };
        severity(a)
            .cmp(&severity(b))
            .then_with(|| text("file"))
            .then_with(|| number("line"))
            .then_with(|| number("column"))
            .then_with(|| text("entryId"))
            .then_with(|| text("code"))
            .then_with(|| text("message"))
    });
    Ok(())
}
