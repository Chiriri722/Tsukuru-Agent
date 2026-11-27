use crate::contracts::schema_registry::{validate_contract, ContractKind};
use crate::types::{error_codes, OperationError};
use serde_json::{json, Map, Value};

pub const REQUEST_SCHEMA_VERSION: i64 = 2;
pub const SUPPORTED_REQUEST_SCHEMA_VERSIONS: [i64; 2] = [1, 2];

pub fn empty_result(schema_version: u8) -> Value {
    let mut map = Map::new();
    if schema_version == 2 {
        map.insert("schemaVersion".to_string(), json!(2));
        map.insert("warningDetails".to_string(), json!([]));
    }
    map.insert("ok".to_string(), json!(false));
    map.insert("format".to_string(), Value::Null);
    map.insert("artifacts".to_string(), json!([]));
    map.insert("stats".to_string(), json!({}));
    map.insert("warnings".to_string(), json!([]));
    map.insert("error".to_string(), Value::Null);
    Value::Object(map)
}

fn invalid(message: impl Into<String>, details: Option<Value>) -> OperationError {
    OperationError::new(error_codes::REQUEST_INVALID, message, details)
}

pub fn validate_request(raw: &Value) -> Result<Value, OperationError> {
    let Some(r) = raw.as_object() else {
        return Err(invalid("요청은 JSON 객체여야 합니다", None));
    };

    let sv_val = r.get("schemaVersion");
    let schema_version = match sv_val.and_then(Value::as_i64) {
        Some(1) => 1i64,
        Some(2) => 2i64,
        _ => {
            let label = match sv_val {
                None => "undefined".to_string(),
                Some(Value::Null) => "null".to_string(),
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
            };
            return Err(invalid(
                format!("지원하지 않는 schemaVersion입니다: {label}"),
                Some(json!({ "expected": SUPPORTED_REQUEST_SCHEMA_VERSIONS })),
            ));
        }
    };

    let mut candidate = r.clone();
    if candidate.get("format").is_none_or(Value::is_null) {
        candidate.insert("format".to_string(), json!("auto"));
    }
    if candidate.get("profile").is_none_or(Value::is_null) {
        candidate.insert("profile".to_string(), json!("standard"));
    }
    if candidate.get("options").is_none_or(Value::is_null) {
        candidate.insert("options".to_string(), json!({}));
    }
    if candidate.get("patches").is_none_or(Value::is_null) {
        candidate.insert("patches".to_string(), json!([]));
    }
    let candidate_value = Value::Object(candidate.clone());

    let validation = validate_contract(ContractKind::Request, schema_version, &candidate_value);
    if !validation.ok {
        let patch_missing = candidate.get("operation").and_then(Value::as_str) == Some("patch")
            && candidate
                .get("patches")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
            && !candidate
                .get("options")
                .and_then(Value::as_object)
                .is_some_and(|opts| opts.contains_key("translationDirectory"));
        if patch_missing {
            return Err(OperationError::new(
                error_codes::PATCH_EMPTY,
                "patch 작업에는 최소 1개의 patches 항목이 필요합니다",
                None,
            ));
        }
        return Err(invalid(
            "요청 스키마 검증에 실패했습니다",
            Some(json!({ "violations": validation.errors })),
        ));
    }

    let normalized_patches: Vec<Value> = candidate
        .get("patches")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|patch| {
                    let id = patch.get("id").and_then(Value::as_str).unwrap_or("");
                    let hash = patch
                        .get("expectedHash")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    let text = patch.get("text").and_then(Value::as_str).unwrap_or("");
                    json!({
                        "id": id,
                        "expectedHash": hash,
                        "text": text,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let mut out = Map::new();
    out.insert("schemaVersion".to_string(), json!(schema_version));
    out.insert(
        "operation".to_string(),
        candidate.get("operation").cloned().unwrap_or(Value::Null),
    );
    out.insert(
        "format".to_string(),
        candidate.get("format").cloned().unwrap_or(json!("auto")),
    );
    out.insert(
        "projectPath".to_string(),
        candidate.get("projectPath").cloned().unwrap_or(Value::Null),
    );
    if let Some(output_path) = candidate.get("outputPath") {
        if !output_path.is_null() {
            out.insert("outputPath".to_string(), output_path.clone());
        }
    }
    out.insert(
        "profile".to_string(),
        candidate.get("profile").cloned().unwrap_or(json!("standard")),
    );
    out.insert(
        "options".to_string(),
        candidate.get("options").cloned().unwrap_or(json!({})),
    );
    out.insert("patches".to_string(), Value::Array(normalized_patches));
    Ok(Value::Object(out))
}

pub fn validate_resolved_request(request: &Value, format: &str) -> Result<Value, OperationError> {
    if request.get("schemaVersion").and_then(Value::as_i64) == Some(1) {
        return Ok(request.clone());
    }
    let operation = request
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("");
    let options = request.get("options").cloned().unwrap_or(json!({}));
    let payload = json!({
        "operation": operation,
        "format": format,
        "options": options,
    });
    let validation = validate_contract(ContractKind::EngineOptions, 2, &payload);
    let unsupported = (operation == "recover" && format != "rpgmv" && format != "rpgmz")
        || (format == "nwjs" && operation != "verify")
        || format == "unknown";
    if !validation.ok || unsupported {
        return Err(invalid(
            "탐지된 엔진과 요청 옵션 조합이 호환되지 않습니다",
            Some(json!({
                "operation": operation,
                "format": format,
                "violations": validation.errors,
            })),
        ));
    }
    Ok(request.clone())
}
