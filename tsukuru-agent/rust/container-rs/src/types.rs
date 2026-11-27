use crate::nwjs_appended_zip::NwAppendedZipInspection;
use serde::{Deserialize, Serialize};

pub const DEFAULT_MAX_FILES: usize = 20_000;
pub const DEFAULT_MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContainerLimits {
    pub max_files: Option<usize>,
    pub max_bytes: Option<u64>,
    pub max_file_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub struct EffectiveContainerLimits {
    pub max_files: usize,
    pub max_bytes: u64,
    pub max_file_bytes: u64,
}

pub fn effective_container_limits(limits: &ContainerLimits) -> EffectiveContainerLimits {
    EffectiveContainerLimits {
        max_files: limits.max_files.unwrap_or(DEFAULT_MAX_FILES),
        max_bytes: limits.max_bytes.unwrap_or(DEFAULT_MAX_BYTES),
        max_file_bytes: limits.max_file_bytes.unwrap_or(DEFAULT_MAX_FILE_BYTES),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveInspection {
    pub path: String,
    pub entries: Vec<String>,
    pub file_entries: Vec<String>,
    pub file_count: usize,
    pub directory_count: usize,
    pub total_bytes: u64,
    pub sha256: String,
    pub integrity: String,
    pub invalid_entry_count: usize,
    pub invalid_entries: Vec<String>,
    pub unsafe_link_count: usize,
    pub unpacked_entries: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub appended_zip: Option<NwAppendedZipInspection>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EngineDetection {
    #[serde(rename = "type")]
    pub engine_type: String,
    pub root: String,
    pub wrapper: Option<String>,
    pub features: Vec<String>,
    pub confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ContainerInfo {
    #[serde(rename = "type")]
    pub container_type: String,
    pub root_path: String,
    pub archive_path: Option<String>,
    pub unpacked_path: Option<String>,
    pub package_path: Option<String>,
    pub archive: Option<ArchiveInspection>,
    pub engine: EngineDetection,
    pub entries: Vec<String>,
}

pub fn unknown_container_info(input_path: &str) -> ContainerInfo {
    ContainerInfo {
        container_type: "unknown".to_string(),
        root_path: input_path.to_string(),
        archive_path: None,
        unpacked_path: None,
        package_path: None,
        archive: None,
        engine: EngineDetection {
            engine_type: "unknown".to_string(),
            root: String::new(),
            wrapper: None,
            features: Vec::new(),
            confidence: 0.0,
        },
        entries: Vec::new(),
    }
}
