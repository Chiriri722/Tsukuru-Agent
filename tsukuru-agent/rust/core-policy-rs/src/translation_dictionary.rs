use crate::contracts::manifest_contract::read_extract_manifest;
use crate::manifest::MANIFEST_FILE;
use crate::path_safety::{is_symlink_or_reparse, resolve_contained_path_without_links};
use crate::types::{error_codes, OperationError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_DICTIONARY_FILE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PatchEntry {
    pub id: String,
    pub expected_hash: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TranslationDictionaryStats {
    pub files: usize,
    pub entries: usize,
    pub selected: usize,
    pub skipped_unknown: usize,
    pub skipped_blank: usize,
    pub skipped_unchanged: usize,
    pub skipped_comment: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TranslationDictionaryOutcome {
    pub patches: Vec<PatchEntry>,
    pub stats: TranslationDictionaryStats,
    pub warnings: Vec<String>,
}

fn resolve_dictionary_extract_path(
    extract_dir: &Path,
    relative_path: Option<&str>,
) -> Result<PathBuf, OperationError> {
    match resolve_contained_path_without_links(extract_dir, relative_path) {
        Ok(path) => Ok(path),
        Err("linked") => Err(OperationError::new(
            error_codes::MAPPING_CORRUPT,
            format!(
                "추출 파일 경로에 심볼릭 링크/정션이 있습니다: {}",
                relative_path.unwrap_or("undefined")
            ),
            None,
        )),
        Err("outside") => Err(OperationError::new(
            error_codes::MAPPING_CORRUPT,
            format!(
                "Extract 폴더 밖을 가리키는 경로입니다: {}",
                relative_path.unwrap_or("undefined")
            ),
            None,
        )),
        Err(_) => Err(OperationError::new(
            error_codes::MAPPING_CORRUPT,
            format!(
                "안전하지 않은 추출 파일 경로입니다: {}",
                relative_path.unwrap_or("undefined")
            ),
            None,
        )),
    }
}

pub fn load_rpg_translation_dictionary(
    extract_dir: &Path,
    translation_directory: &Path,
) -> Result<TranslationDictionaryOutcome, OperationError> {
    let dir_stat = fs::symlink_metadata(translation_directory).ok();
    let is_valid_dir = dir_stat
        .as_ref()
        .is_some_and(|s| s.is_dir() && !is_symlink_or_reparse(s));
    if !is_valid_dir {
        return Err(OperationError::new(
            error_codes::PATH_NOT_FOUND,
            "translationDirectory가 유효한 디렉터리가 아닙니다",
            Some(json!({ "translationDirectory": translation_directory.to_string_lossy() })),
        ));
    }

    let manifest_path = resolve_dictionary_extract_path(extract_dir, Some(MANIFEST_FILE))?;
    if !manifest_path.exists() {
        return Err(OperationError::new(
            error_codes::MANIFEST_MISSING,
            "manifest.json이 없습니다",
            Some(json!({ "manifestPath": manifest_path.to_string_lossy() })),
        ));
    }
    let manifest = read_extract_manifest(&manifest_path)?;
    if manifest.get("format").and_then(Value::as_str) != Some("rpgmv") {
        return Err(OperationError::new(
            error_codes::FORMAT_MISMATCH,
            "RPG MV/MZ manifest만 번역 사전 자동 조립을 지원합니다",
            None,
        ));
    }
    let Some(entries) = manifest.get("entries").and_then(Value::as_array) else {
        return Err(OperationError::new(
            error_codes::FORMAT_MISMATCH,
            "RPG MV/MZ manifest만 번역 사전 자동 조립을 지원합니다",
            None,
        ));
    };

    let mut by_id: HashMap<String, &Value> = HashMap::with_capacity(entries.len());
    for entry in entries {
        let id = entry.get("id").and_then(Value::as_str).unwrap_or("");
        if by_id.contains_key(id) {
            return Err(OperationError::new(
                error_codes::MANIFEST_CORRUPT,
                format!("manifest에 중복 id가 있습니다: {id}"),
                None,
            ));
        }
        by_id.insert(id.to_string(), entry);
    }

    let mut files: Vec<String> = Vec::new();
    let read_dir = fs::read_dir(translation_directory).map_err(|err| {
        OperationError::new(
            error_codes::INTERNAL,
            format!("translationDirectory를 읽을 수 없습니다: {err}"),
            None,
        )
    })?;
    for entry_res in read_dir {
        let entry = entry_res.map_err(|err| {
            OperationError::new(
                error_codes::INTERNAL,
                format!("translationDirectory 항목을 읽을 수 없습니다: {err}"),
                None,
            )
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("._") || !name.ends_with("_trans.json") {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(entry.path()) {
            if meta.is_file() && !is_symlink_or_reparse(&meta) {
                files.push(name);
            }
        }
    }
    files.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));

    if files.is_empty() {
        return Err(OperationError::new(
            error_codes::PATCH_EMPTY,
            "translationDirectory에 *_trans.json 파일이 없습니다",
            Some(json!({ "translationDirectory": translation_directory.to_string_lossy() })),
        ));
    }

    let mut stats = TranslationDictionaryStats {
        files: files.len(),
        entries: 0,
        selected: 0,
        skipped_unknown: 0,
        skipped_blank: 0,
        skipped_unchanged: 0,
        skipped_comment: 0,
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut patches: Vec<PatchEntry> = Vec::new();
    let mut file_lines: HashMap<String, Vec<String>> = HashMap::new();

    for file in &files {
        let file_path = translation_directory.join(file);
        let size = fs::metadata(&file_path).map(|m| m.len()).unwrap_or(0);
        if size > MAX_DICTIONARY_FILE_BYTES {
            return Err(OperationError::new(
                error_codes::REQUEST_INVALID,
                format!("번역 사전 파일이 너무 큽니다: {file}"),
                None,
            ));
        }
        let raw_text = fs::read_to_string(&file_path).map_err(|_| {
            OperationError::new(
                error_codes::REQUEST_INVALID,
                format!("번역 사전 JSON 파싱에 실패했습니다: {file}"),
                None,
            )
        })?;
        let dictionary: Value = serde_json::from_str(&raw_text).map_err(|_| {
            OperationError::new(
                error_codes::REQUEST_INVALID,
                format!("번역 사전 JSON 파싱에 실패했습니다: {file}"),
                None,
            )
        })?;
        let Some(dict_obj) = dictionary.as_object() else {
            return Err(OperationError::new(
                error_codes::REQUEST_INVALID,
                format!("번역 사전은 JSON 객체여야 합니다: {file}"),
                None,
            ));
        };

        for (id, value) in dict_obj {
            stats.entries += 1;
            if !seen.insert(id.clone()) {
                return Err(OperationError::new(
                    error_codes::PATCH_DUPLICATE_ID,
                    format!("번역 사전에 중복 id가 있습니다: {id}"),
                    None,
                ));
            }
            let Some(text) = value.as_str() else {
                return Err(OperationError::new(
                    error_codes::REQUEST_INVALID,
                    format!("번역 사전 값은 문자열이어야 합니다: {file} / {id}"),
                    None,
                ));
            };
            let Some(entry) = by_id.get(id) else {
                stats.skipped_unknown += 1;
                continue;
            };
            let is_comment = entry
                .get("mv")
                .and_then(|mv| mv.get("conf"))
                .and_then(|conf| conf.get("isComment"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if is_comment {
                stats.skipped_comment += 1;
                continue;
            }
            if text.is_empty() {
                stats.skipped_blank += 1;
                continue;
            }
            let extract_file = entry
                .get("extractFile")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !file_lines.contains_key(extract_file) {
                let extract_path =
                    resolve_dictionary_extract_path(extract_dir, Some(extract_file))?;
                if !extract_path.exists() {
                    return Err(OperationError::new(
                        error_codes::MAPPING_CORRUPT,
                        format!("추출 텍스트 파일이 없습니다: {extract_file}"),
                        None,
                    ));
                }
                let content = fs::read_to_string(&extract_path).map_err(|err| {
                    OperationError::new(
                        error_codes::MAPPING_CORRUPT,
                        format!("추출 텍스트 파일을 읽을 수 없습니다: {extract_file} ({err})"),
                        None,
                    )
                })?;
                let lines: Vec<String> = content.split('\n').map(String::from).collect();
                file_lines.insert(extract_file.to_string(), lines);
            }
            let lines = &file_lines[extract_file];
            let line_start = entry.get("lineStart").and_then(Value::as_i64).unwrap_or(-1);
            let line_end = entry.get("lineEnd").and_then(Value::as_i64).unwrap_or(-1);
            if line_start < 0
                || line_end > lines.len() as i64
                || line_start >= line_end
            {
                return Err(OperationError::new(
                    error_codes::MAPPING_CORRUPT,
                    format!("줄 매핑이 손상되었습니다: {id}"),
                    None,
                ));
            }
            let current = lines[line_start as usize..line_end as usize].join("\n");
            if text == current {
                stats.skipped_unchanged += 1;
                continue;
            }
            let expected_hash = entry
                .get("hash")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            patches.push(PatchEntry {
                id: id.clone(),
                expected_hash,
                text: text.to_string(),
            });
            stats.selected += 1;
        }
    }

    let mut warnings = Vec::new();
    if stats.skipped_unknown > 0 {
        warnings.push(format!(
            "manifest에 없는 번역 사전 항목 {}개를 건너뛰었습니다",
            stats.skipped_unknown
        ));
    }
    if stats.skipped_blank > 0 {
        warnings.push(format!(
            "빈 번역 사전 항목 {}개를 건너뛰었습니다",
            stats.skipped_blank
        ));
    }
    if stats.skipped_comment > 0 {
        warnings.push(format!(
            "주석 번역 사전 항목 {}개를 건너뛰었습니다",
            stats.skipped_comment
        ));
    }

    Ok(TranslationDictionaryOutcome {
        patches,
        stats,
        warnings,
    })
}
