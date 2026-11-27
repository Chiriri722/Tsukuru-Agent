use crate::contracts::schema_registry::{validate_contract, ContractKind};
use crate::types::{error_codes, warning_codes, OperationError};
use serde_json::{json, Value};
use std::collections::HashSet;

pub fn finalize_agent_result(
    mut result: Value,
    schema_version: u8,
) -> Result<Value, OperationError> {
    let Some(obj) = result.as_object_mut() else {
        return Err(OperationError::new(
            error_codes::INTERNAL,
            "결과 계약 검증에 실패했습니다",
            Some(json!({ "schemaVersion": schema_version, "violations": [] })),
        ));
    };

    if schema_version == 1 {
        obj.shift_remove("schemaVersion");
        obj.shift_remove("warningDetails");
    } else {
        obj.insert("schemaVersion".to_string(), json!(2));
        let mut details = match obj.get("warningDetails").and_then(Value::as_array) {
            Some(arr) => arr.clone(),
            None => Vec::new(),
        };
        let mut detailed_messages: HashSet<String> = details
            .iter()
            .filter_map(|w| w.get("message").and_then(Value::as_str).map(String::from))
            .collect();
        if let Some(warnings) = obj.get("warnings").and_then(Value::as_array) {
            for w in warnings {
                if let Some(msg) = w.as_str() {
                    if detailed_messages.insert(msg.to_string()) {
                        details.push(json!({
                            "code": warning_codes::LEGACY_MESSAGE,
                            "message": msg,
                        }));
                    }
                }
            }
        }
        obj.insert("warningDetails".to_string(), Value::Array(details));
    }

    let validation = validate_contract(ContractKind::Result, i64::from(schema_version), &result);
    if !validation.ok {
        return Err(OperationError::new(
            error_codes::INTERNAL,
            "결과 계약 검증에 실패했습니다",
            Some(json!({
                "schemaVersion": schema_version,
                "violations": validation.errors,
            })),
        ));
    }
    Ok(result)
}
