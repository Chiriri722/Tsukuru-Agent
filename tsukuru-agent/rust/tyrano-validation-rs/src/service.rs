use crate::scenario::{decode, encode, file_suffix, segments};
use crate::{inspect_project, io_error, OpResult};
use core_policy_rs::contracts::read_extract_manifest;
use core_policy_rs::manifest::{create_manifest, sha256_bytes, sha256_text, MANIFEST_FILE};
use core_policy_rs::path_safety::{
    enumerate_regular_files_without_links, find_linked_path_component, is_symlink_or_reparse,
    is_within_path, resolve_contained_path_without_links, resolve_lexical,
};
use core_policy_rs::types::{error_codes as err, OperationError};
use core_runtime_rs::{atomic::atomic_write_file, workspace_transaction::WorkspaceTransaction};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use uuid::Uuid;

fn failure(code: &str, message: impl Into<String>) -> OperationError {
    OperationError::new(code, message, None)
}

fn safe_child(root: &Path, rel: &str, label: &str) -> OpResult<PathBuf> {
    let resolved = resolve_contained_path_without_links(root, Some(rel)).map_err(|reason| {
        let message = match reason {
            "outside" => format!("Tyrano {label} 경로가 작업 루트 밖을 가리킵니다"),
            "linked" => format!("Tyrano {label} 경로에 심볼릭 링크/정션이 있습니다"),
            _ => format!("안전하지 않은 Tyrano {label} 경로입니다"),
        };
        OperationError::new(
            err::MAPPING_CORRUPT,
            message,
            Some(json!({"relativePath":rel})),
        )
    })?;
    if find_linked_path_component(&resolved)
        .map_err(io_error)?
        .is_some()
    {
        return Err(OperationError::new(
            err::MAPPING_CORRUPT,
            format!("Tyrano {label} 경로에 심볼릭 링크/정션이 있습니다"),
            Some(json!({"relativePath":rel})),
        ));
    }
    Ok(resolved)
}

fn write_staged(path: &Path, bytes: &[u8]) -> OpResult<()> {
    fs::create_dir_all(path.parent().ok_or_else(|| io_error("no parent"))?).map_err(io_error)?;
    fs::write(path, bytes).map_err(io_error)
}

fn verify_structure(root: &Path, message: &str) -> OpResult<Value> {
    let report = inspect_project(root)?;
    if report["ok"] == true {
        Ok(report)
    } else {
        Err(OperationError::new(
            err::VERIFY_FAILED,
            message,
            Some(report),
        ))
    }
}

pub fn extract(project: &Path, force: bool) -> OpResult<Value> {
    let root = resolve_lexical(project);
    let scenario = root.join("data").join("scenario");
    if !scenario.is_dir() {
        return Err(OperationError::new(
            err::PATH_NOT_FOUND,
            "Tyrano data/scenario 폴더가 없습니다",
            Some(json!({"scenarioRoot":scenario})),
        ));
    }
    verify_structure(&root, "Tyrano 원본 구조 검증에 실패했습니다")?;
    let extract_dir = root.join("data").join("_Extract");
    if extract_dir.exists() && !force {
        return Err(OperationError::new(
            err::EXTRACT_EXISTS,
            "Tyrano _Extract 폴더가 이미 존재합니다",
            Some(json!({"extractDir":extract_dir})),
        ));
    }
    let mut tx = WorkspaceTransaction::new(&extract_dir, force, None)?;
    let mut files = enumerate_regular_files_without_links(&scenario)
        .map_err(|msg| failure(err::VERIFY_FAILED, msg))?;
    files.sort_by_cached_key(|p| p.to_string_lossy().encode_utf16().collect::<Vec<_>>());
    let mut snapshots = Map::new();
    let mut entries = Vec::new();
    let mut extracted_files = 0;
    for file in files {
        if !file_suffix(&file).eq_ignore_ascii_case("ks") {
            continue;
        }
        let relative = file
            .strip_prefix(&root)
            .map_err(io_error)?
            .to_string_lossy()
            .replace('\\', "/");
        let bytes = fs::read(file).map_err(io_error)?;
        let decoded = decode(&bytes);
        if decoded.encoding == "unknown" {
            return Err(OperationError::new(
                err::VERIFY_FAILED,
                "Tyrano KS 인코딩을 안전하게 판별할 수 없습니다",
                Some(json!({"file":relative})),
            ));
        }
        snapshots.insert(
            relative.clone(),
            json!({"hash":sha256_bytes(&bytes),"encoding":decoded.encoding}),
        );
        let spans = segments(&decoded.text);
        if spans.is_empty() {
            continue;
        }
        let extract_file = format!(
            "{}.txt",
            relative
                .strip_prefix("data/")
                .ok_or_else(|| io_error("invalid scenario path"))?
        );
        let mut texts = Vec::with_capacity(spans.len());
        for (i, span) in spans.iter().enumerate() {
            let text = &decoded.text[span.bytes.clone()];
            texts.push(text);
            let hash = sha256_text(text);
            entries.push(json!({
                "id":format!("{relative}#L{}:C{}-{}",span.line+1,span.start+1,span.end+1),
                "sourceFile":relative,
                "dataPath":format!("line:{}:columns:{}-{}",span.line,span.start,span.end),
                "extractFile":extract_file,"lineStart":i,"lineEnd":i+1,"hash":hash,
                "encoding":decoded.encoding,"nullTerminated":false,
                "tyrano":{"line":span.line,"start":span.start,"end":span.end,"sourceHash":hash}
            }));
        }
        write_staged(
            &safe_child(&tx.staging_path, &extract_file, "추출 파일")?,
            texts.join("\n").as_bytes(),
        )?;
        extracted_files += 1;
    }
    let total = entries.len();
    let mut manifest = create_manifest("tyrano");
    manifest["entries"] = Value::Array(entries);
    manifest["sourceSnapshots"] = Value::Object(snapshots);
    write_staged(
        &tx.staging_path.join(MANIFEST_FILE),
        &serde_json::to_vec_pretty(&manifest).map_err(io_error)?,
    )?;
    tx.commit(vec![])?;
    Ok(
        json!({"extractDir":extract_dir,"manifestPath":extract_dir.join(MANIFEST_FILE),
        "extractedFiles":extracted_files,"extractedEntries":total}),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    source_file: String,
    extract_file: String,
    line_start: usize,
    line_end: usize,
    hash: String,
    tyrano: Option<Coordinates>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Coordinates {
    line: usize,
    start: usize,
    end: usize,
    source_hash: String,
}

struct Replacement {
    id: String,
    position: Coordinates,
    text: String,
}

struct SourceGroup {
    relative: String,
    entries: Vec<Replacement>,
}

fn collect_replacements(dir: &Path, entries: &[Value]) -> OpResult<Vec<SourceGroup>> {
    let mut groups: Vec<SourceGroup> = Vec::new();
    let mut indices = HashMap::new();
    let mut seen = HashSet::new();
    let mut cache = HashMap::new();
    for entry in entries {
        let entry = Entry::deserialize(entry)
            .map_err(|e| failure(err::MANIFEST_CORRUPT, e.to_string()))?;
        if !seen.insert(entry.id.clone()) {
            return Err(failure(
                err::MANIFEST_CORRUPT,
                format!("Tyrano manifest에 중복 id가 있습니다: {}", entry.id),
            ));
        }
        let position = entry.tyrano.ok_or_else(|| {
            failure(
                err::MANIFEST_CORRUPT,
                format!("Tyrano 위치 metadata가 없습니다: {}", entry.id),
            )
        })?;
        let rel = entry.source_file.replace('\\', "/");
        // Only regular scenario files can receive edits. Reject aliases before grouping by path.
        let lower = rel.to_ascii_lowercase();
        if !lower.starts_with("data/scenario/")
            || !lower.ends_with(".ks")
            || lower.len() <= "data/scenario/.ks".len()
            || rel
                .split('/')
                .any(|s| s.is_empty() || s == ".." || s == "." || s.contains(':'))
        {
            return Err(failure(
                err::MAPPING_CORRUPT,
                format!(
                    "Tyrano manifest sourceFile은 data/scenario 아래 KS만 허용합니다: {}",
                    entry.source_file
                ),
            ));
        }
        // Validate on each actual read. Reusing the cached lines for this exact
        // manifest spelling never requires reopening the file or its ancestors.
        let lines = match cache.entry(entry.extract_file) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let path = safe_child(dir, e.key(), "추출 파일")?;
                if !path.is_file() {
                    return Err(failure(
                        err::MAPPING_CORRUPT,
                        format!("Tyrano 추출 텍스트 파일이 없습니다: {}", e.key()),
                    ));
                }
                let raw = fs::read(path).map_err(io_error)?;
                e.insert(
                    String::from_utf8_lossy(&raw)
                        .split('\n')
                        .map(str::to_owned)
                        .collect::<Vec<_>>(),
                )
            }
        };
        if entry.line_start >= entry.line_end || entry.line_end > lines.len() {
            return Err(failure(
                err::MAPPING_CORRUPT,
                format!("Tyrano 추출 줄 매핑이 손상되었습니다: {}", entry.id),
            ));
        }
        let text = lines[entry.line_start..entry.line_end].join("\n");
        if sha256_text(&text) != entry.hash {
            return Err(failure(
                err::PATCH_HASH_MISMATCH,
                format!(
                    "Tyrano 추출 텍스트 해시가 manifest와 다릅니다: {}",
                    entry.id
                ),
            ));
        }
        let index = *indices.entry(entry.source_file.clone()).or_insert_with(|| {
            groups.push(SourceGroup {
                relative: entry.source_file,
                entries: Vec::new(),
            });
            groups.len() - 1
        });
        groups[index].entries.push(Replacement {
            id: entry.id,
            position,
            text,
        });
    }
    Ok(groups)
}

fn assert_sources(root: &Path, snapshots: &Map<String, Value>) -> OpResult<()> {
    for (relative, snapshot) in snapshots {
        let file = safe_child(root, relative, "원본")?;
        if !file.is_file() || snapshot["hash"] != sha256_bytes(&fs::read(&file).map_err(io_error)?)
        {
            return Err(OperationError::new(
                err::SOURCE_CHANGED,
                "Tyrano 원본 시나리오가 extract 이후 변경되었습니다",
                Some(json!({"sourceFile":relative})),
            ));
        }
    }
    Ok(())
}

fn apply_group(bytes: &[u8], group: SourceGroup, snapshot: &Value) -> OpResult<Vec<u8>> {
    let relative = &group.relative;
    let decoded = decode(bytes);
    if decoded.encoding != snapshot["encoding"] || decoded.encoding == "unknown" {
        return Err(failure(
            err::SOURCE_CHANGED,
            format!("Tyrano 원본 인코딩이 변경되었습니다: {relative}"),
        ));
    }
    // Look up only original, translatable spans. Map manifest UTF-16 columns to byte offsets once.
    let allowed: HashMap<_, _> = segments(&decoded.text)
        .into_iter()
        .map(|s| ((s.line, s.start, s.end), s.bytes))
        .collect();
    let mut changes: Vec<(Range<usize>, String, String)> = Vec::with_capacity(group.entries.len());
    let eol = if decoded.text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    for entry in group.entries {
        let pos = entry.position;
        let span = allowed
            .get(&(pos.line, pos.start, pos.end))
            .ok_or_else(|| {
                failure(
                    err::MAPPING_CORRUPT,
                    format!("Tyrano 원본 column 매핑이 손상되었습니다: {}", entry.id),
                )
            })?;
        if sha256_text(&decoded.text[span.clone()]) != pos.source_hash {
            return Err(failure(
                err::SOURCE_CHANGED,
                format!(
                    "Tyrano 원본 대사 위치가 extract 이후 변경되었습니다: {}",
                    entry.id
                ),
            ));
        }
        let replacement = entry.text.replace("\r\n", "\n").replace('\n', eol);
        changes.push((span.clone(), entry.id, replacement));
    }
    changes.sort_by_key(|(span, _, _)| span.start);
    let mut offset = 0;
    let mut output = String::with_capacity(decoded.text.len());
    for (span, id, replacement) in changes {
        if span.start < offset {
            return Err(failure(
                err::MAPPING_CORRUPT,
                format!("Tyrano 원본 대사 범위가 겹칩니다: {id}"),
            ));
        }
        output.push_str(&decoded.text[offset..span.start]);
        output.push_str(&replacement);
        offset = span.end;
    }
    output.push_str(&decoded.text[offset..]);
    encode(output, decoded.encoding, relative)
}

fn copy_project(source: &Path, target: &Path, excluded: &Path) -> OpResult<()> {
    for entry in fs::read_dir(source).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(io_error)?;
        if is_symlink_or_reparse(&meta) || !(meta.is_dir() || meta.is_file()) {
            return Err(failure(
                err::VERIFY_FAILED,
                "Tyrano 복사 중 심볼릭 링크/정션 또는 일반 파일이 아닌 항목이 발견되었습니다",
            ));
        }
        if path == excluded {
            continue;
        }
        let dest = target.join(entry.file_name());
        if meta.is_dir() {
            fs::create_dir(&dest).map_err(io_error)?;
            copy_project(&path, &dest, excluded)?;
        } else {
            fs::copy(&path, &dest).map_err(io_error)?;
        }
    }
    Ok(())
}

fn prepare_copy(project: &Path, output: &Path, force: bool, publish: bool) -> OpResult<Value> {
    let root = resolve_lexical(project);
    let output = resolve_lexical(output);
    if is_within_path(&root, &output) || is_within_path(&output, &root) {
        return Err(OperationError::new(
            err::OUTPUT_CONFLICT,
            "Tyrano 출력은 원본 프로젝트 밖이어야 합니다",
            Some(json!({"outputRoot":output})),
        ));
    }
    if output.exists() && !force {
        return Err(OperationError::new(
            err::OUTPUT_CONFLICT,
            "Tyrano 출력 경로가 이미 존재합니다",
            Some(json!({"outputRoot":output})),
        ));
    }
    let extract_dir = root.join("data").join("_Extract");
    let manifest_path = safe_child(&extract_dir, MANIFEST_FILE, "manifest")?;
    if !manifest_path.is_file() {
        return Err(OperationError::new(
            err::MANIFEST_MISSING,
            "Tyrano manifest.json이 없습니다. 먼저 extract를 실행하세요",
            Some(json!({"manifestPath":manifest_path})),
        ));
    }
    let manifest = read_extract_manifest(&manifest_path)?;
    let corrupt = || {
        failure(
            err::MANIFEST_CORRUPT,
            "Tyrano manifest 구조가 올바르지 않습니다",
        )
    };
    if manifest["format"] != "tyrano" {
        return Err(corrupt());
    }
    let snapshots = manifest["sourceSnapshots"]
        .as_object()
        .ok_or_else(corrupt)?;
    let entries = manifest["entries"].as_array().ok_or_else(corrupt)?;
    enumerate_regular_files_without_links(&root).map_err(|_| {
        failure(
            err::VERIFY_FAILED,
            "Tyrano 원본 복사 경로에 심볼릭 링크/정션 또는 일반 파일이 아닌 항목이 있습니다",
        )
    })?;
    assert_sources(&root, snapshots)?;
    let groups = collect_replacements(&extract_dir, entries)?;
    let count = groups.len();
    let mut tx = WorkspaceTransaction::new(&output, force, None)?;
    copy_project(&root, &tx.staging_path, &extract_dir)?;
    let mut seen_sources = HashSet::new();
    for group in groups {
        let relative = &group.relative;
        let source = safe_child(&root, relative, "원본")?;
        let key = if cfg!(windows) {
            source.to_string_lossy().to_lowercase()
        } else {
            source.to_string_lossy().into_owned()
        };
        if !seen_sources.insert(key) {
            return Err(failure(
                err::MAPPING_CORRUPT,
                format!("Tyrano 중복 원본 경로: {relative}"),
            ));
        }
        let snapshot = snapshots.get(relative).ok_or_else(|| {
            failure(
                err::MANIFEST_CORRUPT,
                format!("Tyrano source snapshot이 없습니다: {relative}"),
            )
        })?;
        let dest = safe_child(&tx.staging_path, relative, "출력")?;
        let bytes = fs::read(source).map_err(io_error)?;
        let patched = apply_group(&bytes, group, snapshot)?;
        atomic_write_file(&dest, &patched).map_err(io_error)?;
    }
    let mut validation =
        verify_structure(&tx.staging_path, "Tyrano 적용본 구조 검증에 실패했습니다")?;
    validation["entriesChecked"] = json!(entries.len());
    validation["validEntries"] = json!(entries.len());
    validation["invalidEntries"] = json!(0);
    assert_sources(&root, snapshots)?;
    if publish {
        tx.commit(vec![])?;
    }
    Ok(
        json!({"outputRoot":output,"appliedFiles":count,"appliedEntries":entries.len(),"validation":validation}),
    )
}

pub fn apply_to_copy(project: &Path, output: &Path, force: bool) -> OpResult<Value> {
    prepare_copy(project, output, force, true)
}

pub fn verify_workspace(project: &Path) -> OpResult<Value> {
    let output = std::env::temp_dir().join(format!("tsukuru-tyrano-verify-{}", Uuid::new_v4()));
    let mut report = prepare_copy(project, &output, false, false)?;
    Ok(report["validation"].take())
}
