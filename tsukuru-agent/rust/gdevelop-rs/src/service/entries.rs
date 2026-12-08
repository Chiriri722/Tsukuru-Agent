use super::{error, internal, project, safe_child, OpResult};
use crate::profile::{analyze_source, find_code_files, rewrite_source, Replacement};
use core_policy_rs::{
    manifest::{sha256_bytes, sha256_text},
    types::{error_codes as err, OperationError},
};
use serde_json::{json, Map, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

pub(super) type LineCache = HashMap<PathBuf, Vec<String>>;

pub(super) fn unique(entry: &Value, ids: &mut HashSet<String>) -> OpResult<()> {
    let id = field(entry, "id");
    if !ids.insert(id.into()) {
        return Err(error(
            err::MANIFEST_CORRUPT,
            format!("GDevelop manifest에 중복 id가 있습니다: {id}"),
        ));
    }
    Ok(())
}

pub(super) fn field<'a>(object: &'a Value, key: &str) -> &'a str {
    object[key].as_str().unwrap_or_default()
}

fn integer(value: &Value) -> Option<usize> {
    value.as_u64().and_then(|n| usize::try_from(n).ok())
}

fn replacement(
    dir: &Path,
    entry: &Value,
    cache: &mut LineCache,
    is_code: bool,
) -> OpResult<String> {
    let label = if is_code { "code " } else { "" };
    let extract_file = field(entry, "extractFile");
    let path = safe_child(dir, extract_file, "추출 파일")?;
    if !path.is_file() {
        return Err(error(
            err::MAPPING_CORRUPT,
            format!("GDevelop 추출 텍스트 파일이 없습니다: {extract_file}"),
        ));
    }
    let lines = match cache.entry(path) {
        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
        std::collections::hash_map::Entry::Vacant(e) => {
            let bytes = fs::read(e.key()).map_err(internal)?;
            e.insert(
                String::from_utf8_lossy(&bytes)
                    .split('\n')
                    .map(str::to_string)
                    .collect(),
            )
        }
    };
    let id = field(entry, "id");
    let range = integer(&entry["lineStart"])
        .zip(integer(&entry["lineEnd"]))
        .filter(|(a, b)| a < b && *b <= lines.len())
        .ok_or_else(|| {
            error(
                err::MAPPING_CORRUPT,
                format!("GDevelop {label}추출 줄 매핑이 손상되었습니다: {id}"),
            )
        })?;
    let text = lines[range.0..range.1].join("\n");
    if entry["hash"] != sha256_text(&text) {
        return Err(error(
            err::PATCH_HASH_MISMATCH,
            format!("GDevelop {label}추출 텍스트 해시가 manifest와 다릅니다: {id}"),
        ));
    }
    Ok(text)
}

pub(super) fn patch_data(
    root: &Path,
    extract: &Path,
    source_relative: &str,
    data: &mut Value,
    entry: &Value,
    cache: &mut LineCache,
    ids: &mut HashSet<String>,
) -> OpResult<()> {
    unique(entry, ids)?;
    let meta = &entry["gdevelop"];
    let id = field(entry, "id");
    if !meta.is_object()
        || (meta["kind"].is_string() && meta["kind"] != "project-data")
        || field(entry, "sourceFile").replace('\\', "/") != source_relative
        || meta["jsonPointer"] != entry["dataPath"]
    {
        return Err(error(
            err::MAPPING_CORRUPT,
            format!("GDevelop source/JSON Pointer 매핑이 올바르지 않습니다: {id}"),
        ));
    }
    safe_child(root, field(entry, "sourceFile"), "원본")?;
    let object_type = field(meta, "objectType");
    let target_field = field(meta, "field");
    if project::text_field(object_type) != Some(target_field) {
        return Err(error(
            err::MAPPING_CORRUPT,
            format!("허용되지 않은 GDevelop 텍스트 객체 필드입니다: {id}"),
        ));
    }
    let text = replacement(extract, entry, cache, false)?;
    let (object, key) = project::target(data, field(meta, "jsonPointer"))?;
    let source = object.get(&key).and_then(Value::as_str);
    if key != target_field
        || object.get("type").and_then(Value::as_str) != Some(object_type)
        || !source.is_some_and(|s| sha256_text(s) == field(meta, "sourceHash"))
    {
        return Err(error(
            err::SOURCE_CHANGED,
            format!("GDevelop 원본 텍스트 객체가 extract 이후 변경되었습니다: {id}"),
        ));
    }
    object.insert(key, Value::String(text));
    Ok(())
}

pub(super) struct CodeFile<'a> {
    pub relative: String,
    pub entries: Vec<&'a Value>,
    pub output: String,
}

pub(super) fn patch_code<'a>(
    root: &Path,
    extract: &Path,
    entries: &[&'a Value],
    snapshots: &Map<String, Value>,
    cache: &mut LineCache,
    ids: &mut HashSet<String>,
) -> OpResult<Vec<CodeFile<'a>>> {
    if entries.is_empty() {
        return Ok(Vec::new());
    }
    let allowed: HashSet<_> = find_code_files(root)?.into_iter().collect();
    let mut groups: Vec<CodeFile> = Vec::new();
    let mut indices = HashMap::new();
    for &entry in entries {
        let relative = field(entry, "sourceFile").replace('\\', "/");
        if !allowed.contains(&relative) {
            return Err(error(
                err::MAPPING_CORRUPT,
                format!("허용되지 않은 GDevelop code 파일입니다: {relative}"),
            ));
        }
        let idx = *indices.entry(relative.clone()).or_insert_with(|| {
            groups.push(CodeFile {
                relative,
                entries: Vec::new(),
                output: String::new(),
            });
            groups.len() - 1
        });
        groups[idx].entries.push(entry);
    }
    for file in &mut groups {
        let relative = &file.relative;
        let source_path = safe_child(root, relative, "code 원본")?;
        let bytes = fs::read(&source_path).map_err(internal)?;
        if !snapshots.get(relative).is_some_and(|snapshot| {
            snapshot["encoding"] == "utf8" && snapshot["hash"] == sha256_bytes(&bytes)
        }) {
            return Err(error(
                err::SOURCE_CHANGED,
                format!("GDevelop code 파일이 extract 이후 변경되었습니다: {relative}"),
            ));
        }
        // Extraction records offsets against the complete JS source, including its BOM.
        let source = std::str::from_utf8(&bytes).map_err(|_| {
            error(
                err::SOURCE_CHANGED,
                format!("GDevelop code 파일 인코딩이 변경되었습니다: {relative}"),
            )
        })?;
        let analyzed = analyze_source(source, relative).map_err(|cause| {
            OperationError::new(
                err::MAPPING_CORRUPT,
                format!("GDevelop code AST 매핑을 검증할 수 없습니다: {relative}"),
                Some(json!({"file": relative, "cause": cause})),
            )
        })?;
        let safe: HashSet<usize> = analyzed
            .safe_candidates
            .iter()
            .map(|c| c.candidate_index)
            .collect();
        let mut replacements = Vec::with_capacity(file.entries.len());
        for &entry in &file.entries {
            unique(entry, ids)?;
            let meta = &entry["gdevelop"];
            let id = field(entry, "id");
            let candidate = integer(&meta["candidateIndex"])
                .and_then(|i| analyzed.approved_context_candidates.get(i))
                .filter(|c| {
                    safe.contains(&c.candidate_index)
                        && integer(&meta["sourceStart"]) == Some(c.start)
                        && integer(&meta["sourceEnd"]) == Some(c.end)
                        && meta["quote"] == c.quote
                        && meta["callee"] == c.callee
                        && meta["sourceHash"] == sha256_text(&c.value)
                })
                .ok_or_else(|| {
                    error(
                        err::MAPPING_CORRUPT,
                        format!("GDevelop code AST 매핑이 올바르지 않습니다: {id}"),
                    )
                })?;
            replacements.push(Replacement {
                candidate: candidate.clone(),
                source_hash: field(meta, "sourceHash").into(),
                replacement: replacement(extract, entry, cache, true)?,
            });
        }
        file.output = rewrite_source(source, &replacements).map_err(|cause| {
            OperationError::new(
                err::MAPPING_CORRUPT,
                format!("GDevelop code literal 재작성에 실패했습니다: {relative}"),
                Some(json!({"error":format!("Error: {cause}")})),
            )
        })?;
    }
    Ok(groups)
}

pub(super) fn valid_code_entries(file: &CodeFile, staged: &Path) -> OpResult<usize> {
    let text =
        fs::read_to_string(safe_child(staged, &file.relative, "code 검증")?).map_err(internal)?;
    let analyzed = analyze_source(&text, &file.relative).map_err(internal)?;
    Ok(file
        .entries
        .iter()
        .filter(|entry| {
            integer(&entry["gdevelop"]["candidateIndex"])
                .and_then(|i| analyzed.approved_context_candidates.get(i))
                .is_some_and(|c| entry["hash"] == sha256_text(&c.value))
        })
        .count())
}
