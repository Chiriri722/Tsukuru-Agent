use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fmt;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProgressEvent {
    pub stage: String,
    pub completed: u64,
    pub total: u64,
    pub unit: String,
    pub operation_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OperationError {
    pub code: String,
    pub message: String,
    pub details: Option<Value>,
}

impl OperationError {
    pub fn new(code: impl Into<String>, message: impl Into<String>, details: Option<Value>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            details,
        }
    }

    pub fn to_json(&self) -> Value {
        match &self.details {
            Some(details) => json!({
                "code": self.code,
                "message": self.message,
                "details": details,
            }),
            None => json!({
                "code": self.code,
                "message": self.message,
            }),
        }
    }
}

impl fmt::Display for OperationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for OperationError {}

pub mod error_codes {
    pub const REQUEST_INVALID: &str = "E_REQUEST_INVALID";
    pub const PATH_NOT_FOUND: &str = "E_PATH_NOT_FOUND";
    pub const FORMAT_UNKNOWN: &str = "E_FORMAT_UNKNOWN";
    pub const FORMAT_MISMATCH: &str = "E_FORMAT_MISMATCH";
    pub const OUTPUT_CONFLICT: &str = "E_OUTPUT_CONFLICT";
    pub const EXTRACT_EXISTS: &str = "E_EXTRACT_EXISTS";
    pub const MANIFEST_MISSING: &str = "E_MANIFEST_MISSING";
    pub const MANIFEST_CORRUPT: &str = "E_MANIFEST_CORRUPT";
    pub const PATCH_EMPTY: &str = "E_PATCH_EMPTY";
    pub const PATCH_NOT_FOUND: &str = "E_PATCH_NOT_FOUND";
    pub const PATCH_DUPLICATE_ID: &str = "E_PATCH_DUPLICATE_ID";
    pub const PATCH_HASH_MISMATCH: &str = "E_PATCH_HASH_MISMATCH";
    pub const TRANSLATION_LINT: &str = "E_TRANSLATION_LINT";
    pub const MAPPING_CORRUPT: &str = "E_MAPPING_CORRUPT";
    pub const WOLF_BYTES_MISMATCH: &str = "E_WOLF_BYTES_MISMATCH";
    pub const VERIFY_FAILED: &str = "E_VERIFY_FAILED";
    pub const CONTAINER_PROVENANCE_INVALID: &str = "E_CONTAINER_PROVENANCE_INVALID";
    pub const RUNTIME_INTEGRITY: &str = "E_RUNTIME_INTEGRITY";
    pub const LAUNCH_PROBE_FAILED: &str = "E_LAUNCH_PROBE_FAILED";
    pub const SOURCE_CHANGED: &str = "E_SOURCE_CHANGED";
    pub const OPERATION_CANCELLED: &str = "E_OPERATION_CANCELLED";
    pub const OPERATION_TIMEOUT: &str = "E_OPERATION_TIMEOUT";
    pub const RESOURCE_LIMIT_EXCEEDED: &str = "E_RESOURCE_LIMIT_EXCEEDED";
    pub const RESOURCE_PREFLIGHT_UNAVAILABLE: &str = "E_RESOURCE_PREFLIGHT_UNAVAILABLE";
    pub const TEMP_SPACE_INSUFFICIENT: &str = "E_TEMP_SPACE_INSUFFICIENT";
    pub const EXPERIMENTAL_FEATURE_DISABLED: &str = "E_EXPERIMENTAL_FEATURE_DISABLED";
    pub const EXPERIMENTAL_FEATURE_UNSAFE: &str = "E_EXPERIMENTAL_FEATURE_UNSAFE";
    pub const EXTERNAL_BINARY_INTEGRITY: &str = "E_EXTERNAL_BINARY_INTEGRITY";
    pub const ENCODING_UNREPRESENTABLE: &str = "E_ENCODING_UNREPRESENTABLE";
    pub const IPC_PAYLOAD_INVALID: &str = "E_IPC_PAYLOAD_INVALID";
    pub const IPC_CHANNEL_UNKNOWN: &str = "E_IPC_CHANNEL_UNKNOWN";
    pub const IPC_SENDER_INVALID: &str = "E_IPC_SENDER_INVALID";
    pub const IPC_ROUTE_INVALID: &str = "E_IPC_ROUTE_INVALID";
    pub const EXTERNAL_URL_INVALID: &str = "E_EXTERNAL_URL_INVALID";
    pub const LOCAL_PATH_INVALID: &str = "E_LOCAL_PATH_INVALID";
    pub const IPC_INTERNAL: &str = "E_IPC_INTERNAL";
    pub const NOT_IMPLEMENTED: &str = "E_NOT_IMPLEMENTED";
    pub const INTERNAL: &str = "E_INTERNAL";
}

pub mod warning_codes {
    pub const LEGACY_MESSAGE: &str = "W_LEGACY_MESSAGE";
    pub const STRUCTURAL_VALIDATION: &str = "W_STRUCTURAL_VALIDATION";
    pub const TRANSLATION_ENTRY_SKIPPED: &str = "W_TRANSLATION_ENTRY_SKIPPED";
    pub const TRANSLATION_REVIEW: &str = "W_TRANSLATION_REVIEW";
    pub const EXTRACTION_INCOMPLETE: &str = "W_EXTRACTION_INCOMPLETE";
    pub const CONTAINER_DIAGNOSTIC: &str = "W_CONTAINER_DIAGNOSTIC";
    pub const RUNTIME_DIAGNOSTIC: &str = "W_RUNTIME_DIAGNOSTIC";
}

pub fn internal_operation_error() -> OperationError {
    OperationError::new(error_codes::INTERNAL, "내부 오류가 발생했습니다", None)
}
