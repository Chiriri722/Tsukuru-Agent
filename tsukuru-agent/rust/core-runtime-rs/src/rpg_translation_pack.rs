use core_policy_rs::contracts::{validate_contract, ContractKind};
use core_policy_rs::path_safety::{
    enumerate_regular_files_without_links, is_symlink_or_reparse, relative_path_string,
    resolve_contained_path_without_links, resolve_lexical,
};
use core_policy_rs::resource_policy::MAX_SAFE_INTEGER;
use core_policy_rs::types::{error_codes, OperationError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

pub const RPG_PACK_FILE: &str = ".tsukuru-rpg-pack.json";
pub const RPG_PACK_ARTIFACTS: [&str; 3] = ["Backup", "Extract", ".extracteddata"];
pub const RPG_PACK_FLAGS: [&str; 6] = [
    "ext_plugin",
    "ext_src",
    "ext_javascript",
    "ext_note",
    "exJson",
    "autoline",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RpgPackFlags {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ext_plugin: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ext_src: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ext_javascript: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ext_note: Option<bool>,
    #[serde(rename = "exJson", skip_serializing_if = "Option::is_none")]
    pub ex_json: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autoline: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RpgPackFile {
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RpgPackSource {
    #[serde(rename = "type")]
    pub source_type: String,
    pub engine_root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive_sha256: Option<String>,
    pub inputs: Vec<RpgPackFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RpgTranslationPack {
    pub schema_version: i64,
    pub kind: String,
    pub engine: String,
    pub extraction: RpgPackFlags,
    pub source: RpgPackSource,
    pub immutable: Vec<RpgPackFile>,
}

fn invalid(message: &str) -> OperationError {
    OperationError::new(error_codes::MAPPING_CORRUPT, message, None)
}

pub fn sha256_file_stream(file_path: &Path) -> Result<String, String> {
    let mut file = File::open(file_path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn is_unsafe_relative_entry(value: &str) -> bool {
    let normalized = value.replace('\\', "/");
    if normalized.is_empty()
        || normalized.contains('\0')
        || normalized.starts_with('/')
        || (normalized.len() >= 2
            && normalized.as_bytes()[0].is_ascii_alphabetic()
            && normalized.as_bytes()[1] == b':')
    {
        return true;
    }
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return true;
    }
    trimmed.split('/').any(|part| {
        part.is_empty()
            || part == "."
            || part == ".."
            || part.ends_with(' ')
            || part.ends_with('.')
            || part.len() > 255
    })
}

pub fn rpg_pack_path(root: &Path, relative: &str) -> Result<PathBuf, OperationError> {
    if is_unsafe_relative_entry(relative) || relative.contains('\\') {
        return Err(invalid("작업팩 상대 경로가 안전하지 않습니다"));
    }
    resolve_contained_path_without_links(root, Some(relative))
        .map_err(|_| invalid("작업팩 경로에 링크 또는 외부 경로가 있습니다"))
}

pub fn rpg_pack_file_hash(root: &Path, relative: &str) -> Result<RpgPackFile, OperationError> {
    let file = rpg_pack_path(root, relative)?;
    let stat = fs::symlink_metadata(&file)
        .map_err(|_| invalid("작업팩 입력은 일반 파일이어야 합니다"))?;
    if !stat.is_file() || is_symlink_or_reparse(&stat) {
        return Err(invalid("작업팩 입력은 일반 파일이어야 합니다"));
    }
    let sha256 = sha256_file_stream(&file)
        .map_err(|_| invalid("작업팩 입력 해시 계산에 실패했습니다"))?;
    Ok(RpgPackFile {
        path: relative.to_string(),
        sha256,
    })
}

pub fn rpg_pack_immutable_files(root: &Path) -> Result<Vec<RpgPackFile>, OperationError> {
    let backup_dir = rpg_pack_path(root, "Backup")?;
    let backup_files = enumerate_regular_files_without_links(&backup_dir)
        .map_err(|_| invalid("작업팩 Backup 열거에 실패했습니다"))?;
    let resolved_root = resolve_lexical(root);
    let mut relatives: Vec<String> = vec![".extracteddata".to_string()];
    for file in backup_files {
        let rel = relative_path_string(&resolved_root, &file).replace('\\', "/");
        relatives.push(rel);
    }
    relatives.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    relatives
        .iter()
        .map(|rel| rpg_pack_file_hash(root, rel))
        .collect()
}

pub fn read_rpg_translation_pack(
    root: &Path,
) -> Result<Option<RpgTranslationPack>, OperationError> {
    let target = root.join(RPG_PACK_FILE);
    if fs::symlink_metadata(&target).is_err() {
        return Ok(None);
    }
    let file = rpg_pack_path(root, RPG_PACK_FILE)?;
    let stat = fs::symlink_metadata(&file)
        .map_err(|_| invalid("작업팩 metadata 크기/형식이 올바르지 않습니다"))?;
    if !stat.is_file() || is_symlink_or_reparse(&stat) || stat.len() > 8 * 1024 * 1024 {
        return Err(invalid("작업팩 metadata 크기/형식이 올바르지 않습니다"));
    }
    let raw_text = fs::read_to_string(&file)
        .map_err(|_| invalid("작업팩 metadata JSON을 읽을 수 없습니다"))?;
    let raw_val: Value = serde_json::from_str(&raw_text)
        .map_err(|_| invalid("작업팩 metadata JSON을 읽을 수 없습니다"))?;
    if !validate_contract(ContractKind::RpgTranslationPack, 1, &raw_val).ok {
        return Err(invalid("작업팩 metadata 계약이 올바르지 않습니다"));
    }
    let pack: RpgTranslationPack = serde_json::from_value(raw_val)
        .map_err(|_| invalid("작업팩 metadata 계약이 올바르지 않습니다"))?;

    if !pack.source.engine_root.is_empty() {
        rpg_pack_path(root, &pack.source.engine_root)?;
    }
    if let Some(ref archive_path) = pack.source.archive_path {
        if !archive_path.is_empty() {
            rpg_pack_path(root, archive_path)?;
        }
    }

    for list in [&pack.source.inputs, &pack.immutable] {
        let mut aliases: HashSet<String> = HashSet::new();
        for item in list {
            rpg_pack_path(root, &item.path)?;
            let key = item.path.nfc().collect::<String>().to_lowercase();
            if !aliases.insert(key) {
                return Err(invalid("작업팩 metadata에 중복 경로가 있습니다"));
            }
        }
    }

    let current_immutable = rpg_pack_immutable_files(root)?;
    if current_immutable != pack.immutable {
        return Err(OperationError::new(
            error_codes::SOURCE_CHANGED,
            "작업팩 원문 또는 매핑이 변경되었습니다. 원본에서 다시 추출하세요",
            None,
        ));
    }

    Ok(Some(pack))
}

pub fn rpg_pack_input_paths(
    container_type: &str,
    engine_type: &str,
    engine_root: &str,
    entries: &[String],
    flags: &RpgPackFlags,
) -> Result<Vec<String>, OperationError> {
    if (container_type != "directory" && container_type != "electron-asar")
        || (engine_type != "rpgmv" && engine_type != "rpgmz")
    {
        return Err(OperationError::new(
            error_codes::NOT_IMPLEMENTED,
            "번역 작업팩은 RPG MV/MZ 게임 폴더와 Electron ASAR에서 지원합니다",
            None,
        ));
    }
    let prefix = if engine_root.is_empty() {
        String::new()
    } else {
        format!("{engine_root}/")
    };
    let data = format!("{prefix}data/");
    let ex_json = flags.ex_json.unwrap_or(false);
    let mut selected: Vec<String> = entries
        .iter()
        .filter(|entry| {
            let Some(name) = entry.strip_prefix(&data) else {
                return false;
            };
            !name.contains('/')
                && !name.starts_with("._")
                && (name.ends_with(".json")
                    || name.ends_with(".json.yaml")
                    || (ex_json && name == "ExternMessage.csv"))
        })
        .cloned()
        .collect();
    if flags.ext_plugin.unwrap_or(false) {
        selected.push(format!("{prefix}js/plugins.js"));
    }
    if !selected
        .iter()
        .any(|name| name.ends_with(".json") || name.ends_with(".json.yaml"))
    {
        return Err(OperationError::new(
            error_codes::FORMAT_UNKNOWN,
            "추출할 RPG data 입력이 없습니다",
            None,
        ));
    }
    selected.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    Ok(selected)
}

pub fn rpg_pack_estimated_temp_bytes_from_sizes(file_sizes: &[u64]) -> u64 {
    let total: u64 = file_sizes.iter().fold(0u64, |acc, &s| acc.saturating_add(s));
    total.saturating_mul(32).min(MAX_SAFE_INTEGER)
}
