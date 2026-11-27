use crate::archive_policy::archive_entry_collision_key;
use crate::types::ContainerInfo;
use core_policy_rs::contracts::schema_registry::{validate_contract, ContractKind};
use core_policy_rs::path_safety::{
    find_linked_path_component, is_symlink_or_reparse, resolve_lexical,
};
use core_policy_rs::types::OperationError;
use core_runtime_rs::atomic::atomic_write_file;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub const CONTAINER_PROVENANCE_FILE: &str = ".tsukuru-container.json";
const PROVENANCE_SCHEMA_VERSION: i64 = 1;
const MAX_ARCHIVE_FILES: usize = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProvenanceEngine {
    #[serde(rename = "type")]
    pub engine_type: String,
    pub root: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContainerProvenance {
    pub schema_version: u32,
    pub container_type: String,
    pub archive_relative_path: String,
    pub archive_sha256: String,
    pub engine: ProvenanceEngine,
    pub archive_files: Vec<String>,
    pub unpacked_files: Vec<String>,
    pub required_entries: Vec<String>,
    pub invalid_entry_count: usize,
}

fn invalid(message: impl Into<String>, details: Option<Value>) -> OperationError {
    OperationError::new("E_CONTAINER_PROVENANCE_INVALID", message, details)
}

fn normalize_relative(value: &str, allow_empty: bool) -> Result<String, OperationError> {
    let normalized = value
        .replace('\\', "/")
        .trim_start_matches('/')
        .trim_end_matches('/')
        .to_string();
    if normalized.is_empty() && allow_empty {
        return Ok(String::new());
    }
    let has_drive = normalized.len() >= 2
        && normalized.as_bytes()[0].is_ascii_alphabetic()
        && normalized.as_bytes()[1] == b':';
    let bad_segment = normalized
        .split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == "..");
    if (normalized.is_empty() && !allow_empty)
        || normalized.starts_with('/')
        || has_drive
        || normalized.contains('\0')
        || bad_segment
    {
        return Err(invalid(
            "provenance에 안전하지 않은 상대 경로가 있습니다",
            Some(json!({ "value": value })),
        ));
    }
    Ok(normalized)
}

fn regular_files(root: &Path) -> Result<Vec<String>, OperationError> {
    let mut files = Vec::new();
    fn visit(current: &Path, relative: &str, files: &mut Vec<String>) -> Result<(), OperationError> {
        let dir = fs::read_dir(current)
            .map_err(|e| invalid(format!("컨테이너 작업본을 읽을 수 없습니다: {e}"), None))?;
        for entry in dir {
            let entry = entry
                .map_err(|e| invalid(format!("컨테이너 작업본 항목 읽기 오류: {e}"), None))?;
            let child = entry.path();
            let meta = fs::symlink_metadata(&child)
                .map_err(|e| invalid(format!("컨테이너 작업본 메타데이터 오류: {e}"), None))?;
            if is_symlink_or_reparse(&meta) {
                return Err(invalid(
                    "컨테이너 작업본에 심볼릭 링크/정션을 사용할 수 없습니다",
                    Some(json!({ "path": child.to_string_lossy() })),
                ));
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let child_rel = if relative.is_empty() {
                name
            } else {
                format!("{relative}/{name}")
            };
            if meta.is_dir() {
                visit(&child, &child_rel, files)?;
            } else if meta.is_file() {
                if files.len() >= MAX_ARCHIVE_FILES {
                    return Err(invalid(
                        "컨테이너 파일 수 제한을 초과했습니다",
                        Some(json!({ "maxFiles": MAX_ARCHIVE_FILES })),
                    ));
                }
                files.push(normalize_relative(&child_rel, false)?);
            }
        }
        Ok(())
    }
    visit(&resolve_lexical(root), "", &mut files)?;
    files.sort();
    Ok(files)
}

fn relative_path_string(from: &Path, to: &Path) -> String {
    let from_abs = resolve_lexical(from);
    let to_abs = resolve_lexical(to);
    let from_comps: Vec<Component<'_>> = from_abs.components().collect();
    let to_comps: Vec<Component<'_>> = to_abs.components().collect();
    let mut common = 0usize;
    while common < from_comps.len() && common < to_comps.len() {
        let eq = if cfg!(windows) {
            from_comps[common]
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&to_comps[common].as_os_str().to_string_lossy())
        } else {
            from_comps[common] == to_comps[common]
        };
        if !eq {
            break;
        }
        common += 1;
    }
    let mut out = PathBuf::new();
    for _ in common..from_comps.len() {
        out.push("..");
    }
    for comp in &to_comps[common..] {
        out.push(comp.as_os_str());
    }
    out.to_string_lossy().into_owned()
}

fn choose_required_entries(files: &[String], engine_root: &str) -> Vec<String> {
    let prefix = if engine_root.is_empty() {
        String::new()
    } else {
        format!("{engine_root}/")
    };
    let mut candidates: Vec<Option<String>> = vec![
        Some("package.json".to_string()),
        Some(format!("{prefix}package.json")),
        Some(format!("{prefix}js/rmmz_core.js")),
        Some(format!("{prefix}index.html")),
        Some(format!("{prefix}data.js")),
        files
            .iter()
            .find(|e| e.starts_with(&format!("{prefix}gdjs/")) && e.ends_with(".js"))
            .cloned(),
        files
            .iter()
            .find(|e| e.starts_with(&format!("{prefix}data/")) && e.ends_with(".json"))
            .cloned(),
    ];
    let file_set: HashSet<&str> = files.iter().map(String::as_str).collect();
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for cand in candidates.drain(..).flatten() {
        if file_set.contains(cand.as_str()) && seen.insert(cand.clone()) {
            result.push(cand);
        }
    }
    result
}

pub fn create_container_provenance(
    info: &ContainerInfo,
    extracted_root: &Path,
) -> Result<ContainerProvenance, OperationError> {
    if (info.container_type != "electron-asar" && info.container_type != "nwjs-package")
        || info.archive.is_none()
        || info.archive_path.is_none()
    {
        return Err(invalid(
            "지원하는 archive 정보가 없어 provenance를 만들 수 없습니다",
            None,
        ));
    }
    if info.engine.engine_type != "rpgmv"
        && info.engine.engine_type != "rpgmz"
        && info.engine.engine_type != "gdevelop"
    {
        return Err(invalid(
            "지원하지 않는 provenance 엔진입니다",
            Some(json!({ "engine": info.engine.engine_type })),
        ));
    }
    let archive = info.archive.as_ref().unwrap();
    let archive_path = info.archive_path.as_ref().unwrap();
    let extracted_files: HashSet<String> = regular_files(extracted_root)?.into_iter().collect();
    let mut archive_files = archive.file_entries.clone();
    archive_files.sort();
    let missing_files: Vec<String> = archive_files
        .iter()
        .filter(|e| !extracted_files.contains(*e))
        .cloned()
        .collect();
    if !missing_files.is_empty() {
        return Err(invalid(
            "추출된 컨테이너 작업본에 원본 파일이 누락되었습니다",
            Some(json!({ "missingFiles": missing_files.into_iter().take(20).collect::<Vec<_>>() })),
        ));
    }
    let engine_root = normalize_relative(&info.engine.root, true)?;
    let archive_rel =
        normalize_relative(&relative_path_string(Path::new(&info.root_path), Path::new(archive_path)), false)?;
    let archive_set: HashSet<&str> = archive_files.iter().map(String::as_str).collect();
    let unpacked_files = archive
        .unpacked_entries
        .iter()
        .filter(|e| archive_set.contains(e.as_str()))
        .cloned()
        .collect();
    let required_entries = choose_required_entries(&archive_files, &engine_root);

    Ok(ContainerProvenance {
        schema_version: 1,
        container_type: info.container_type.clone(),
        archive_relative_path: archive_rel,
        archive_sha256: archive.sha256.clone(),
        engine: ProvenanceEngine {
            engine_type: info.engine.engine_type.clone(),
            root: engine_root,
        },
        archive_files,
        unpacked_files,
        required_entries,
        invalid_entry_count: archive.invalid_entry_count,
    })
}

pub fn write_container_provenance(
    root: &Path,
    provenance: &ContainerProvenance,
) -> Result<String, OperationError> {
    let val = serde_json::to_value(provenance)
        .map_err(|e| invalid(format!("provenance 직렬화 오류: {e}"), None))?;
    let contract = validate_contract(ContractKind::ContainerProvenance, PROVENANCE_SCHEMA_VERSION, &val);
    if !contract.ok {
        return Err(invalid(
            "컨테이너 provenance 스키마 검증에 실패했습니다",
            Some(json!({ "violations": contract.errors })),
        ));
    }
    let target = resolve_lexical(root).join(CONTAINER_PROVENANCE_FILE);
    let body = serde_json::to_string_pretty(provenance)
        .map_err(|e| invalid(format!("provenance 직렬화 오류: {e}"), None))?;
    atomic_write_file(&target, body.as_bytes())
        .map_err(|e| invalid(format!("provenance 쓰기 실패: {e}"), None))?;
    Ok(target.to_string_lossy().into_owned())
}

pub fn read_container_provenance(root: &Path) -> Result<Option<ContainerProvenance>, OperationError> {
    let target = resolve_lexical(root).join(CONTAINER_PROVENANCE_FILE);
    if let Some(linked) = find_linked_path_component(&target).map_err(|e| {
        invalid(
            "컨테이너 provenance 경로를 검사할 수 없습니다",
            Some(json!({ "path": target.to_string_lossy(), "cause": e.to_string() })),
        )
    })? {
        return Err(invalid(
            "컨테이너 provenance 경로에 심볼릭 링크/정션을 사용할 수 없습니다",
            Some(json!({ "path": linked.to_string_lossy() })),
        ));
    }
    let meta = match fs::symlink_metadata(&target) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(invalid(
                "컨테이너 provenance 메타데이터를 읽을 수 없습니다",
                Some(json!({ "path": target.to_string_lossy(), "cause": err.to_string() })),
            ));
        }
    };
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err(invalid(
            "컨테이너 provenance는 일반 파일이어야 합니다",
            Some(json!({ "path": target.to_string_lossy() })),
        ));
    }
    let text = fs::read_to_string(&target).map_err(|e| {
        invalid(
            "컨테이너 provenance JSON을 읽을 수 없습니다",
            Some(json!({ "path": target.to_string_lossy(), "cause": e.to_string() })),
        )
    })?;
    let raw: Value = serde_json::from_str(&text).map_err(|e| {
        invalid(
            "컨테이너 provenance JSON을 읽을 수 없습니다",
            Some(json!({ "path": target.to_string_lossy(), "cause": e.to_string() })),
        )
    })?;
    let Some(obj) = raw.as_object() else {
        return Err(invalid("컨테이너 provenance는 객체여야 합니다", None));
    };
    let contract = validate_contract(ContractKind::ContainerProvenance, PROVENANCE_SCHEMA_VERSION, &raw);
    if !contract.ok {
        return Err(invalid(
            "컨테이너 provenance 스키마 검증에 실패했습니다",
            Some(json!({ "violations": contract.errors })),
        ));
    }
    let schema_version = obj.get("schemaVersion").and_then(Value::as_i64);
    let container_type = obj.get("containerType").and_then(Value::as_str);
    if schema_version != Some(PROVENANCE_SCHEMA_VERSION)
        || !matches!(container_type, Some("electron-asar" | "nwjs-package"))
    {
        return Err(invalid(
            "지원하지 않는 컨테이너 provenance입니다",
            Some(json!({ "schemaVersion": obj.get("schemaVersion"), "containerType": obj.get("containerType") })),
        ));
    }
    let (Some(archive_rel), Some(archive_sha)) = (
        obj.get("archiveRelativePath").and_then(Value::as_str),
        obj.get("archiveSha256").and_then(Value::as_str),
    ) else {
        return Err(invalid("provenance의 archive 식별자가 잘못되었습니다", None));
    };
    if archive_sha.len() != 64 || !archive_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("provenance의 archive 식별자가 잘못되었습니다", None));
    }
    let Some(engine_obj) = obj.get("engine").and_then(Value::as_object) else {
        return Err(invalid("provenance의 engine 정보가 잘못되었습니다", None));
    };
    let (Some(engine_type), Some(engine_root)) = (
        engine_obj.get("type").and_then(Value::as_str),
        engine_obj.get("root").and_then(Value::as_str),
    ) else {
        return Err(invalid(
            "provenance의 engine 프로파일이 잘못되었습니다",
            Some(json!({ "engine": engine_obj })),
        ));
    };
    if !matches!(engine_type, "rpgmv" | "rpgmz" | "gdevelop") {
        return Err(invalid(
            "provenance의 engine 프로파일이 잘못되었습니다",
            Some(json!({ "engine": engine_obj })),
        ));
    }

    let (Some(raw_archive_files), Some(raw_unpacked), Some(raw_required)) = (
        obj.get("archiveFiles").and_then(Value::as_array),
        obj.get("unpackedFiles").and_then(Value::as_array),
        obj.get("requiredEntries").and_then(Value::as_array),
    ) else {
        return Err(invalid("provenance의 archive 파일 목록이 잘못되었습니다", None));
    };
    if raw_archive_files.is_empty() || raw_archive_files.len() > MAX_ARCHIVE_FILES {
        return Err(invalid("provenance의 archive 파일 목록이 잘못되었습니다", None));
    }

    let mut archive_files = Vec::with_capacity(raw_archive_files.len());
    let mut archive_set = HashSet::with_capacity(raw_archive_files.len());
    let mut collision_set = HashSet::with_capacity(raw_archive_files.len());
    for item in raw_archive_files {
        let Some(s) = item.as_str() else {
            return Err(invalid("provenance archiveFiles에는 문자열만 허용됩니다", None));
        };
        let norm = normalize_relative(s, false)?;
        let key = archive_entry_collision_key(&norm);
        if !collision_set.insert(key) || !archive_set.insert(norm.clone()) {
            return Err(invalid("provenance archiveFiles에 중복 경로가 있습니다", None));
        }
        archive_files.push(norm);
    }

    let mut unpacked_files = Vec::with_capacity(raw_unpacked.len());
    for item in raw_unpacked {
        let Some(s) = item.as_str() else {
            return Err(invalid("provenance unpackedFiles에는 문자열만 허용됩니다", None));
        };
        let norm = normalize_relative(s, false)?;
        if !archive_set.contains(&norm) {
            return Err(invalid(
                "provenance unpacked 항목이 archive 파일 목록에 없습니다",
                None,
            ));
        }
        unpacked_files.push(norm);
    }

    let mut required_entries = Vec::with_capacity(raw_required.len());
    for item in raw_required {
        let Some(s) = item.as_str() else {
            return Err(invalid("provenance requiredEntries에는 문자열만 허용됩니다", None));
        };
        let norm = normalize_relative(s, false)?;
        if !archive_set.contains(&norm) {
            return Err(invalid(
                "provenance 필수 항목이 archive 파일 목록에 없습니다",
                None,
            ));
        }
        required_entries.push(norm);
    }

    let invalid_entry_count = obj
        .get("invalidEntryCount")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid("provenance invalidEntryCount가 잘못되었습니다", None))?;

    Ok(Some(ContainerProvenance {
        schema_version: 1,
        container_type: container_type.unwrap().to_string(),
        archive_relative_path: normalize_relative(archive_rel, false)?,
        archive_sha256: archive_sha.to_ascii_lowercase(),
        engine: ProvenanceEngine {
            engine_type: engine_type.to_string(),
            root: normalize_relative(engine_root, true)?,
        },
        archive_files,
        unpacked_files,
        required_entries,
        invalid_entry_count: invalid_entry_count as usize,
    }))
}
