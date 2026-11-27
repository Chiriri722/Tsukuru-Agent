use crate::contracts::schema_registry::{validate_contract, ContractKind};
use crate::types::{error_codes, OperationError};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

pub const SUPPORTED_MANIFEST_SCHEMA_VERSIONS: [i64; 2] = [1, 2];

fn corrupt(message: &str, details: Option<Value>) -> OperationError {
    OperationError::new(error_codes::MANIFEST_CORRUPT, message, details)
}

pub fn parse_extract_manifest(raw: &Value) -> Result<Value, OperationError> {
    let Some(obj) = raw.as_object() else {
        return Err(corrupt("manifest는 JSON 객체여야 합니다", None));
    };
    let version_val = obj.get("schemaVersion").cloned().unwrap_or(Value::Null);
    let schema_version = match version_val.as_i64() {
        Some(1) => 1,
        Some(2) => 2,
        _ => {
            return Err(corrupt(
                "지원하지 않는 manifest schemaVersion입니다",
                Some(json!({
                    "schemaVersion": version_val,
                    "expected": SUPPORTED_MANIFEST_SCHEMA_VERSIONS,
                })),
            ));
        }
    };
    let validation = validate_contract(ContractKind::Manifest, schema_version, raw);
    if !validation.ok {
        return Err(corrupt(
            "manifest 스키마 검증에 실패했습니다",
            Some(json!({ "violations": validation.errors })),
        ));
    }
    Ok(raw.clone())
}

pub fn read_extract_manifest(manifest_path: &Path) -> Result<Value, OperationError> {
    let content = fs::read_to_string(manifest_path).map_err(|error| {
        corrupt(
            "manifest.json 파싱에 실패했습니다",
            Some(json!({
                "manifestPath": manifest_path.to_string_lossy(),
                "cause": error.to_string(),
            })),
        )
    })?;
    let raw: Value = serde_json::from_str(&content).map_err(|error| {
        corrupt(
            "manifest.json 파싱에 실패했습니다",
            Some(json!({
                "manifestPath": manifest_path.to_string_lossy(),
                "cause": error.to_string(),
            })),
        )
    })?;
    parse_extract_manifest(&raw)
}
