//! Manifest-addressed translation patches on an extracted workspace.
mod files;
mod mapping;
#[cfg(test)]
mod tests;

use crate::{attach_translation_quality, internal, paths::patch_workspace_path, Detected};
use core_policy_rs::{
    contracts::read_extract_manifest,
    js_json,
    manifest::{sha256_text, MANIFEST_FILE},
    translation_dictionary::{load_rpg_translation_dictionary, PatchEntry},
    translation_lint::{assert_translation_quality, diagnostic_label},
    types::{error_codes as codes, OperationError},
};
use core_runtime_rs::{
    atomic::{atomic_write_files, AtomicFileWrite},
    operation_runtime::OperationRuntime,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

type OpResult<T> = Result<T, OperationError>;

fn error(code: &str, message: impl Into<String>) -> OperationError {
    OperationError::new(code, message, None)
}

fn corrupt(message: impl ToString) -> OperationError {
    error(codes::MAPPING_CORRUPT, message.to_string())
}

pub fn handle(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> OpResult<()> {
    if detected
        .container
        .as_ref()
        .is_some_and(|c| c.container_type == "electron-asar")
    {
        return Err(OperationError::new(
            codes::NOT_IMPLEMENTED,
            "원본 ASAR 직접 패치는 아직 지원하지 않습니다. 먼저 별도 작업 디렉터리로 추출하세요",
            Some(json!({"format":detected.format})),
        ));
    }
    let format = match detected.format.as_str() {
        "rpgmv" | "rpgmz" => "rpgmv",
        known @ ("wolf" | "tyrano" | "gdevelop") => known,
        "nwjs" => {
            return Err(OperationError::new(
                codes::NOT_IMPLEMENTED,
                format!(
                    "현재 엔진 프로파일은 진단만 지원합니다: {}",
                    detected.format
                ),
                Some(json!({"format":detected.format})),
            ))
        }
        _ => {
            return Err(error(
                codes::FORMAT_UNKNOWN,
                format!(
                    "지원되는 엔진 프로파일을 찾을 수 없습니다: {}",
                    detected.format
                ),
            ))
        }
    };
    let root = patch_workspace_path(detected);
    let (patches, stats) =
        if let Some(directory) = request["options"]["translationDirectory"].as_str() {
            if format != "rpgmv" {
                return Err(error(
                    codes::NOT_IMPLEMENTED,
                    "translationDirectory 자동 조립은 RPG MV/MZ만 지원합니다",
                ));
            }
            let dictionary = load_rpg_translation_dictionary(&root, Path::new(directory))?;
            if let Some(warnings) = result["warnings"].as_array_mut() {
                warnings.extend(dictionary.warnings.into_iter().map(Value::String));
            }
            (dictionary.patches, Some(dictionary.stats))
        } else {
            let patches = request
                .get("patches")
                .map(|v| serde_json::from_value::<Vec<PatchEntry>>(v.clone()))
                .transpose()
                .map_err(|e| error(codes::REQUEST_INVALID, e.to_string()))?
                .unwrap_or_default();
            (patches, None)
        };
    if patches.is_empty() {
        return Err(error(
            codes::PATCH_EMPTY,
            "적용 가능한 번역 사전 항목이 없습니다",
        ));
    }
    let out = apply_patches(&root, format, &patches, runtime)?;
    attach_translation_quality(result, &out["translationQuality"]);
    result["ok"] = json!(true);
    result["artifacts"] = json!([root.join(MANIFEST_FILE)]);
    result["stats"] = json!({"patched":out["patched"],"files":out["files"]});
    if let Some(stats) = stats {
        result["stats"]["dictionary"] = json!(stats);
    }
    Ok(())
}

fn index_entries<'a>(
    entries: &'a [Value],
    patches: &[PatchEntry],
) -> OpResult<HashMap<&'a str, usize>> {
    let mut seen = HashSet::new();
    for p in patches {
        if !seen.insert(&p.id) {
            return Err(error(
                codes::PATCH_DUPLICATE_ID,
                format!("중복 patch id입니다: {}", p.id),
            ));
        }
    }
    let mut by_id = HashMap::with_capacity(entries.len());
    for (i, entry) in entries.iter().enumerate() {
        let id = entry["id"].as_str().unwrap_or_default();
        if by_id.insert(id, i).is_some() {
            return Err(error(
                codes::MANIFEST_CORRUPT,
                format!("manifest에 중복 id가 있습니다: {id}"),
            ));
        }
    }
    for p in patches {
        let i = by_id.get(p.id.as_str()).ok_or_else(|| {
            error(
                codes::PATCH_NOT_FOUND,
                format!("patch id를 찾을 수 없습니다: {}", p.id),
            )
        })?;
        if js_truthy(&entries[*i]["mv"]["conf"]["isComment"]) {
            return Err(error(
                codes::PATCH_NOT_FOUND,
                format!("주석 항목은 patch할 수 없습니다: {}", p.id),
            ));
        }
    }
    Ok(by_id)
}

fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

pub fn apply_patches(
    extract_dir: &Path,
    format: &str,
    patches: &[PatchEntry],
    runtime: &OperationRuntime,
) -> OpResult<Value> {
    runtime.throw_if_aborted(Some("patch-validate"))?;
    let manifest_path = files::resolve(extract_dir, MANIFEST_FILE)?;
    if !manifest_path.exists() {
        return Err(OperationError::new(
            codes::MANIFEST_MISSING,
            "manifest.json이 없습니다. 먼저 extract를 실행하세요",
            Some(json!({"manifestPath":manifest_path})),
        ));
    }
    let mut manifest = read_extract_manifest(&manifest_path)?;
    if manifest["format"].as_str() != Some(format) {
        return Err(error(
            codes::FORMAT_MISMATCH,
            format!(
                "manifest 포맷({})과 실제 포맷({format})이 다릅니다",
                js_json::js_text(manifest.get("format"))
            ),
        ));
    }
    let entries = manifest["entries"]
        .as_array_mut()
        .ok_or_else(|| error(codes::MANIFEST_CORRUPT, "manifest entries가 없습니다"))?;
    let by_id = index_entries(entries, patches)?;
    let files = files::Affected::load(
        extract_dir,
        entries,
        patches.iter().map(|p| by_id[p.id.as_str()]),
    )?;
    // ECMAScript sorts strings by UTF-16 code unit. Only the first 100 conflicts are reported.
    let mut ordered: Vec<_> = patches
        .iter()
        .map(|p| {
            let e = &entries[by_id[p.id.as_str()]];
            (
                format!(
                    "{}\0{}",
                    e["extractFile"].as_str().unwrap_or_default(),
                    p.id
                )
                .encode_utf16()
                .collect::<Vec<_>>(),
                p,
                e,
            )
        })
        .collect();
    ordered.sort_by(|a, b| a.0.cmp(&b.0));
    let mut conflicts = Vec::new();
    let mut total = 0;
    for (_, p, e) in ordered {
        let file = e["extractFile"].as_str().unwrap_or_default();
        let (start, end) = files::coordinates(e).expect("all affected coordinates were checked");
        if sha256_text(&files.get(file).lines[start..end].join("\n")) != p.expected_hash {
            total += 1;
            if conflicts.len() < 100 {
                conflicts.push(json!({"id":diagnostic_label(&p.id),"file":diagnostic_label(file)}));
            }
        }
    }
    if total != 0 {
        return Err(OperationError::new(
            codes::PATCH_HASH_MISMATCH,
            "원문 해시가 일치하지 않습니다",
            Some(
                json!({"id":conflicts[0]["id"],"totalConflicts":total,"conflicts":conflicts,"omittedCount":total-conflicts.len()}),
            ),
        ));
    }
    let replacements: HashMap<_, _> = patches
        .iter()
        .map(|p| (p.id.clone(), p.text.clone()))
        .collect();
    let quality = if format == "rpgmv" {
        let plan = rpgmv_rs::apply::load_plan(
            extract_dir
                .parent()
                .ok_or_else(|| corrupt("RPG data 경로가 없습니다"))?,
        )?;
        let (_, q) = rpgmv_rs::apply::plan_translations(&plan, false, false, Some(&replacements))?;
        assert_translation_quality(&q)?;
        Some(q)
    } else {
        None
    };
    let names = files
        .ordered
        .iter()
        .map(|f| f.name.clone())
        .collect::<Vec<_>>();
    let mut texts = files.rewrite(entries, &replacements);
    let mut writes = Vec::with_capacity(texts.len() + 2);
    if let Some(mapping) = mapping::regenerate(extract_dir, format, entries, &names)? {
        writes.push(mapping);
    }
    writes.append(&mut texts);
    writes.push(AtomicFileWrite {
        file: manifest_path,
        data: js_json::pretty(&manifest, 2).into_bytes(),
    });
    runtime.throw_if_aborted(Some("patch-commit"))?;
    atomic_write_files(&writes).map_err(internal)?;
    let mut outcome = json!({"patched":patches.len(),"files":names.len()});
    if let Some(q) = quality {
        outcome["translationQuality"] = json!(q);
    }
    Ok(outcome)
}
