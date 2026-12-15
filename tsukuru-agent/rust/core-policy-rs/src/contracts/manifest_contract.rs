use crate::contracts::schema_registry::{validate_contract, ContractKind};
use crate::js_json;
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
    let version = obj.get("schemaVersion");
    let schema_version = match version.and_then(Value::as_f64) {
        Some(1.0) => 1,
        Some(2.0) => 2,
        _ => {
            let mut details = json!({});
            if let Some(value) = version {
                details["schemaVersion"] = value.clone();
            }
            details["expected"] = json!(SUPPORTED_MANIFEST_SCHEMA_VERSIONS);
            return Err(corrupt(
                "지원하지 않는 manifest schemaVersion입니다",
                Some(details),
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
    let parse_error = |cause: String| {
        corrupt(
            "manifest.json 파싱에 실패했습니다",
            Some(json!({
                "manifestPath": manifest_path,
                "cause": cause,
            })),
        )
    };
    let bytes = fs::read(manifest_path).map_err(|error| {
        let message = match error.kind() {
            std::io::ErrorKind::NotFound => format!(
                "ENOENT: no such file or directory, open '{}'",
                manifest_path.display()
            ),
            _ if manifest_path.is_dir() => "EISDIR: illegal operation on a directory, read".into(),
            _ => error.to_string(),
        };
        parse_error(message)
    })?;
    let content = String::from_utf8_lossy(&bytes);
    let raw = js_json::parse(&content).map_err(|error| {
        let description = js_json::syntax_error(&content, &error);
        parse_error(description.trim_start_matches("SyntaxError: ").to_string())
    })?;
    parse_extract_manifest(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_null_versions_have_distinct_public_details() {
        for (manifest, expected) in [
            (json!({}), json!({"expected":[1,2]})),
            (
                json!({"schemaVersion":null}),
                json!({"schemaVersion":null,"expected":[1,2]}),
            ),
        ] {
            let error = parse_extract_manifest(&manifest).unwrap_err();
            assert_eq!(error.details, Some(expected));
        }
        let decimal_version = json!({"schemaVersion":1.0,"format":"rpgmv","entries":[]});
        assert_eq!(
            parse_extract_manifest(&decimal_version).unwrap(),
            decimal_version
        );
    }
}
