mod validation;
pub use validation::inspect_wolf_binary_mappings;

use crate::encoding::encode_replacement;
use crate::metadata::{decode, Entry};
use core_policy_rs::path_safety::{
    find_linked_path_component, is_within_path, relative_path,
    resolve_contained_path_without_links, resolve_lexical,
};
use core_policy_rs::types::{error_codes, OperationError};
use core_runtime_rs::atomic::{atomic_write_files, AtomicFileWrite};
use core_runtime_rs::operation_runtime::{throw_if_aborted, CancellationToken};
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedEntry {
    pub source_file: String,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct ApplyResult {
    pub applied: usize,
    pub skipped: Vec<SkippedEntry>,
}

fn corrupt(message: &str, details: Option<Value>) -> OperationError {
    OperationError::new(error_codes::MAPPING_CORRUPT, message, details)
}

fn artifact(root: &Path, relative: &str, label: &str) -> Result<PathBuf, OperationError> {
    resolve_contained_path_without_links(root, Some(relative)).map_err(|why| {
        let message = match why {
            "linked" => format!("Wolf {label} 경로에 심볼릭 링크/정션이 있습니다"),
            "outside" => format!("Wolf {label} 경로가 작업 루트 밖을 가리킵니다"),
            _ => format!("안전하지 않은 Wolf {label} 경로입니다"),
        };
        corrupt(&message, Some(json!({"relativePath":relative})))
    })
}

fn regular_file(path: &Path) -> std::io::Result<Vec<u8>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    fs::read(path)
}

fn snapshot_matches(
    path: &Path,
    expected: &[u8],
    source: &str,
    output: bool,
) -> Result<(), OperationError> {
    let details = Some(json!({"sourceFile":source}));
    let actual = regular_file(path).map_err(|_| {
        let message = if output {
            "Wolf 적용 대상 바이너리가 없거나 일반 파일이 아닙니다"
        } else {
            "Wolf 원본 바이너리가 없거나 일반 파일이 아닙니다"
        };
        OperationError::new(error_codes::SOURCE_CHANGED, message, details.clone())
    })?;
    if actual != expected {
        let message = if output {
            "Wolf 적용 대상 바이너리가 원본 snapshot과 다릅니다"
        } else {
            "Wolf 원본 바이너리가 extract 이후 변경되었습니다"
        };
        return Err(OperationError::new(
            error_codes::SOURCE_CHANGED,
            message,
            details,
        ));
    }
    Ok(())
}

struct RecordEdit {
    prefix: usize,
    end: usize,
    bytes: Option<Vec<u8>>,
}

struct SourcePlan<'a> {
    source: PathBuf,
    output: PathBuf,
    original: &'a [u8],
    version: i32,
    edits: Vec<RecordEdit>,
}

fn open_source<'a>(
    from: &Path,
    to: &Path,
    key: &str,
    original: &'a [u8],
    metadata_version: i32,
) -> Result<SourcePlan<'a>, OperationError> {
    if key.trim().is_empty() {
        return Err(corrupt(
            "Wolf sourceFile 경로가 올바르지 않습니다",
            Some(json!({"sourceFile":key})),
        ));
    }
    let resolved = resolve_lexical(&from.join(key));
    let relative = relative_path(from, &resolved).unwrap_or(resolved);
    let name = relative.to_string_lossy();
    let source = artifact(from, &name, "원본")?;
    let output = artifact(to, &name, "출력")?;
    snapshot_matches(&source, original, key, false)?;
    snapshot_matches(&output, original, key, true)?;
    Ok(SourcePlan {
        source,
        output,
        original,
        version: crate::parser::map_version(original).unwrap_or(metadata_version),
        edits: Vec::new(),
    })
}

fn load_lines(extract: &Path, name: &str) -> Result<Vec<String>, OperationError> {
    if name.trim().is_empty() {
        return Err(corrupt(
            "Wolf .extracteddata 항목 구조가 올바르지 않습니다",
            None,
        ));
    }
    let texts = artifact(extract, "Texts", "추출 텍스트")?;
    let path = artifact(&texts, &format!("{name}.txt"), "추출 텍스트")?;
    let bytes = regular_file(&path).map_err(|_| {
        corrupt(
            "Wolf 추출 텍스트 파일이 없거나 일반 파일이 아닙니다",
            Some(json!({"extractFile":name})),
        )
    })?;
    Ok(String::from_utf8_lossy(&bytes)
        .split('\n')
        .map(str::to_owned)
        .collect())
}

fn plan_entry(
    plan: &mut SourcePlan,
    entry: &Entry,
    lines: &[String],
    result: &mut ApplyResult,
) -> Result<(), OperationError> {
    let span = &entry.str;
    if span.pos1.checked_add(4) != Some(span.pos2)
        || span.pos2.checked_add(span.len) != Some(span.pos3)
        || span.str.len() != span.len
        || span.pos3 > plan.original.len()
    {
        return Err(corrupt(
            "Wolf .extracteddata 항목 구조가 올바르지 않습니다",
            None,
        ));
    }
    let selected = entry
        .text_line_number
        .iter()
        .map(|line| {
            lines.get(*line).map(String::as_str).ok_or_else(|| {
                corrupt(
                    "Wolf 추출 텍스트 줄 매핑이 범위를 벗어납니다",
                    Some(json!({"extractFile":entry.extract_file})),
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let length = u32::from_le_bytes(
        plan.original[span.pos1..span.pos2]
            .try_into()
            .map_err(|_| corrupt("Wolf 길이 prefix가 잘못되었습니다", None))?,
    ) as usize;
    let original = &plan.original[span.pos2..span.pos3];
    let skipped = if length != span.len {
        Some(format!("length mismatch {length} != {}", span.len))
    } else if original != span.str.as_ref() {
        Some("original bytes mismatch".to_owned())
    } else {
        None
    };
    let mut edit = RecordEdit {
        prefix: span.pos1,
        end: span.pos3,
        bytes: None,
    };
    if let Some(reason) = skipped {
        result.skipped.push(SkippedEntry {
            source_file: entry.source_file.clone(),
            reason,
        });
    } else {
        let content = if entry.ends_with_null {
            original.strip_suffix(&[0]).ok_or_else(|| {
                corrupt(
                    "Wolf 문자열의 필수 널 종료 바이트가 없습니다",
                    Some(json!({"sourceFile":entry.source_file})),
                )
            })?
        } else {
            original
        };
        let translation = selected.join("\n").replace("\\\\", "\\");
        if translation.contains('\0') {
            return Err(corrupt(
                "Wolf 번역문에 널 바이트가 포함되어 있습니다",
                Some(json!({"sourceFile":entry.source_file})),
            ));
        }
        let mut bytes = encode_replacement(&translation, content, plan.version)?;
        if entry.ends_with_null {
            bytes.push(0);
        }
        i32::try_from(bytes.len())
            .map_err(|_| corrupt("Wolf 문자열 길이가 범위를 벗어납니다", None))?;
        if bytes != original {
            edit.bytes = Some(bytes);
        }
        result.applied += 1;
    }
    plan.edits.push(edit);
    Ok(())
}

fn build_binary(
    mut plan: SourcePlan,
    key: &str,
) -> Result<Option<AtomicFileWrite>, OperationError> {
    plan.edits.sort_by_key(|edit| edit.prefix);
    if plan
        .edits
        .windows(2)
        .any(|pair| pair[0].end > pair[1].prefix)
    {
        return Err(corrupt(
            "Wolf 바이너리 문자열 범위가 겹칩니다",
            Some(json!({"sourceFile":key})),
        ));
    }
    snapshot_matches(&plan.source, plan.original, key, false)?;
    snapshot_matches(&plan.output, plan.original, key, true)?;
    if !plan.edits.iter().any(|edit| edit.bytes.is_some()) {
        return Ok(None);
    }
    let mut data = Vec::with_capacity(plan.original.len());
    let mut cursor = 0;
    for edit in plan.edits {
        if let Some(bytes) = edit.bytes {
            data.extend_from_slice(&plan.original[cursor..edit.prefix]);
            let length = i32::try_from(bytes.len())
                .map_err(|_| corrupt("Wolf 문자열 길이가 범위를 벗어납니다", None))?;
            data.extend_from_slice(&length.to_le_bytes());
            data.extend_from_slice(&bytes);
            cursor = edit.end;
        }
    }
    data.extend_from_slice(&plan.original[cursor..]);
    Ok(Some(AtomicFileWrite {
        file: plan.output,
        data,
    }))
}

/// Read Node or Rust extraction metadata and edit an already-staged game copy.
pub fn apply_to_copy(source_root: &Path, copy_root: &Path) -> Result<ApplyResult, OperationError> {
    apply_to_copy_with_progress(source_root, copy_root, &|_| Ok(()))
}

pub fn apply_to_copy_with_progress(
    source_root: &Path,
    copy_root: &Path,
    progress: &dyn Fn(f64) -> Result<(), OperationError>,
) -> Result<ApplyResult, OperationError> {
    apply_maps(source_root, Destination::Copy(copy_root), progress)
}

/// The legacy desktop Apply button edits the selected maps. Public CLI callers
/// must use the copy-only API even when the output happens to equal the input.
pub fn apply_legacy_gui(
    source_root: &Path,
    token: &CancellationToken,
    progress: &dyn Fn(f64),
) -> Result<ApplyResult, OperationError> {
    apply_maps(source_root, Destination::Legacy(token), &|percent| {
        progress(percent);
        Ok(())
    })
}

enum Destination<'a> {
    Copy(&'a Path),
    Legacy(&'a CancellationToken),
}

fn apply_maps(
    source_root: &Path,
    destination: Destination<'_>,
    progress: &dyn Fn(f64) -> Result<(), OperationError>,
) -> Result<ApplyResult, OperationError> {
    let from = resolve_lexical(source_root);
    let to = match destination {
        Destination::Copy(root) => resolve_lexical(root),
        Destination::Legacy(_) => from.clone(),
    };
    let check = || match destination {
        Destination::Copy(_) => Ok(()),
        Destination::Legacy(token) => throw_if_aborted(token, Some("wolf-apply")),
    };
    check()?;
    for root in [&from, &to] {
        if !root.is_dir() {
            return Err(OperationError::new(
                error_codes::PATH_NOT_FOUND,
                "지정된 디렉토리가 없습니다",
                Some(json!({"dir":root})),
            ));
        }
        if find_linked_path_component(root)
            .map_err(|err| corrupt(&err.to_string(), None))?
            .is_some()
        {
            return Err(corrupt(
                "Wolf 작업 경로에 심볼릭 링크/정션이 있습니다",
                Some(json!({"dir":root})),
            ));
        }
    }
    if matches!(destination, Destination::Copy(_))
        && (is_within_path(&from, &to) || is_within_path(&to, &from))
    {
        return Err(OperationError::new(
            error_codes::OUTPUT_CONFLICT,
            "Wolf 적용 대상은 별도 복사본이어야 합니다",
            None,
        ));
    }
    let extract = artifact(&from, "_Extract", "추출 작업공간")?;
    let metadata_file = artifact(&extract, ".extracteddata", "추출 metadata")?;
    if !metadata_file.exists() {
        return Err(OperationError::new(
            error_codes::MANIFEST_MISSING,
            "_Extract/.extracteddata가 없습니다. 먼저 extract를 실행하세요",
            Some(json!({"dir":extract})),
        ));
    }
    let compressed = regular_file(&metadata_file).map_err(|err| corrupt(&err.to_string(), None))?;
    let metadata = decode(&compressed)
        .map_err(|_| corrupt("Wolf .extracteddata 구조가 올바르지 않습니다", None))?;
    let mut plans = IndexMap::new();
    let mut collision_keys = HashSet::new();
    let mut texts = HashMap::new();
    let mut result = ApplyResult {
        applied: 0,
        skipped: Vec::new(),
    };
    for (index, entry) in metadata.ext.iter().enumerate() {
        check()?;
        let key = entry.source_file.as_str();
        let plan = match plans.entry(key) {
            indexmap::map::Entry::Occupied(slot) => slot.into_mut(),
            indexmap::map::Entry::Vacant(slot) => {
                let cache = metadata.cache.get(key).ok_or_else(|| {
                    corrupt(
                        "Wolf .extracteddata 원본 cache가 없습니다",
                        Some(json!({"sourceFile":key})),
                    )
                })?;
                let plan = open_source(&from, &to, key, cache.as_ref(), metadata.meta.ver)?;
                if matches!(destination, Destination::Legacy(_))
                    && (plan
                        .source
                        .extension()
                        .is_none_or(|ext| !ext.eq_ignore_ascii_case("mps"))
                        || crate::parser::map_version(plan.original).is_none())
                {
                    return Err(corrupt(
                        "Wolf GUI 적용 대상이 올바른 MPS 지도가 아닙니다",
                        Some(json!({"sourceFile":key})),
                    ));
                }
                let mut target = plan.output.to_string_lossy().into_owned();
                if cfg!(windows) {
                    target = target.to_lowercase();
                }
                if !collision_keys.insert(target) {
                    return Err(corrupt(
                        "여러 Wolf 원본 경로가 같은 출력 파일을 가리킵니다",
                        Some(json!({"sourceFile":key})),
                    ));
                }
                slot.insert(plan)
            }
        };
        let name = entry.extract_file.as_str();
        let lines = match texts.entry(name) {
            std::collections::hash_map::Entry::Occupied(slot) => slot.into_mut(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(load_lines(&extract, name)?)
            }
        };
        plan_entry(plan, entry, lines, &mut result)?;
        progress(index as f64 / metadata.ext.len() as f64 * 100.0)?;
    }
    let mut writes = Vec::new();
    for (key, plan) in plans {
        check()?;
        if let Some(write) = build_binary(plan, key)? {
            writes.push(write);
        }
    }
    check()?;
    atomic_write_files(&writes)
        .map_err(|msg| OperationError::new(error_codes::INTERNAL, msg, None))?;
    progress(0.0)?;
    Ok(result)
}
