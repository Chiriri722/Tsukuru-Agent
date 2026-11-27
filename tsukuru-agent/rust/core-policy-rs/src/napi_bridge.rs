use crate::contracts::{
    finalize_agent_result, parse_extract_manifest, read_extract_manifest, validate_contract,
    ContractKind,
};
use crate::diagnostics::{
    assert_diagnostic_report_target, redact_sensitive_paths, redact_sensitive_value,
    write_diagnostic_report, DiagnosticReportOptions, ProtectedPath,
};
use crate::encoding::{decode_encoding, encode_text_strict};
use crate::manifest::{build_rpg_manifest, build_wolf_manifest, sha256_bytes, sha256_text};
use crate::path_safety::{
    enumerate_regular_files_without_links, find_linked_path_component,
    resolve_contained_path_without_links,
};
use crate::public_error::public_error_message;
use crate::resource_policy::{
    inspect_resource_preflight, ResourceLimits, ResourcePreflightOptions,
};
use crate::schema::{empty_result, validate_request, validate_resolved_request};
use crate::translation_dictionary::load_rpg_translation_dictionary;
use crate::translation_lint::{
    assert_translation_quality, inspect_translations, translation_quality_summary,
    TranslationCandidate, TranslationQualityReport,
};
use crate::types::OperationError;
use napi::bindgen_prelude::Buffer;
use napi_derive::napi;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn wrap_result<T: serde::Serialize>(res: Result<T, OperationError>) -> String {
    match res {
        Ok(val) => serde_json::to_string(&json!({ "ok": true, "value": val }))
            .unwrap_or_else(|_| "{\"ok\":false}".to_string()),
        Err(err) => serde_json::to_string(&json!({ "ok": false, "error": err.to_json() }))
            .unwrap_or_else(|_| "{\"ok\":false}".to_string()),
    }
}

#[napi]
pub fn validate_contract_json(kind: String, version: i64, value_json: String) -> String {
    let Some(parsed_kind) = ContractKind::parse(&kind) else {
        return serde_json::to_string(&json!({
            "ok": false,
            "errors": [{
                "path": "/schemaVersion",
                "keyword": "supportedVersion",
                "message": format!("unsupported {kind} schema version: {version}"),
            }]
        }))
        .unwrap();
    };
    let val: Value = serde_json::from_str(&value_json).unwrap_or(Value::Null);
    let res = validate_contract(parsed_kind, version, &val);
    serde_json::to_string(&res).unwrap()
}

#[napi]
pub fn validate_request_json(raw_json: String) -> String {
    let val: Value = serde_json::from_str(&raw_json).unwrap_or(Value::Null);
    wrap_result(validate_request(&val))
}

#[napi]
pub fn validate_resolved_request_json(request_json: String, format: String) -> String {
    let val: Value = serde_json::from_str(&request_json).unwrap_or(Value::Null);
    wrap_result(validate_resolved_request(&val, &format))
}

#[napi]
pub fn empty_result_json(schema_version: u32) -> String {
    serde_json::to_string(&empty_result(schema_version as u8)).unwrap()
}

#[napi]
pub fn finalize_agent_result_json(result_json: String, schema_version: u32) -> String {
    let val: Value = serde_json::from_str(&result_json).unwrap_or(Value::Null);
    wrap_result(finalize_agent_result(val, schema_version as u8))
}

#[napi]
pub fn parse_extract_manifest_json(raw_json: String) -> String {
    let val: Value = serde_json::from_str(&raw_json).unwrap_or(Value::Null);
    wrap_result(parse_extract_manifest(&val))
}

#[napi]
pub fn read_extract_manifest_json(manifest_path: String) -> String {
    wrap_result(read_extract_manifest(Path::new(&manifest_path)))
}

#[napi]
pub fn sha256_text_napi(text: String) -> String {
    sha256_text(&text)
}

#[napi]
pub fn sha256_bytes_napi(data: Buffer) -> String {
    sha256_bytes(data.as_ref())
}

#[napi]
pub fn build_rpg_manifest_json(gb_json: String) -> String {
    let val: Value = serde_json::from_str(&gb_json).unwrap_or(Value::Null);
    serde_json::to_string(&build_rpg_manifest(&val)).unwrap()
}

#[napi]
pub fn build_wolf_manifest_json(
    ext_data_json: String,
    source_dir: String,
    encoding: String,
    wolf_ver: u32,
) -> String {
    let val: Value = serde_json::from_str(&ext_data_json).unwrap_or(Value::Null);
    serde_json::to_string(&build_wolf_manifest(&val, &source_dir, &encoding, wolf_ver)).unwrap()
}

#[napi]
pub fn decode_encoding_napi(data: Buffer, wolf_ver: u32) -> String {
    decode_encoding(data.as_ref(), wolf_ver)
}

#[napi]
pub fn encode_text_strict_json(text: String, encoding: String) -> String {
    wrap_result(encode_text_strict(&text, &encoding))
}

#[napi]
pub fn public_error_message_napi(message: Option<String>, fallback: Option<String>) -> String {
    let fb = fallback
        .as_deref()
        .unwrap_or("The GUI operation failed.");
    public_error_message(message.as_deref(), fb)
}

#[napi]
pub fn find_linked_path_component_napi(target_path: String) -> Option<String> {
    find_linked_path_component(Path::new(&target_path))
        .ok()
        .flatten()
        .map(|p| p.to_string_lossy().into_owned())
}

#[napi]
pub fn enumerate_regular_files_without_links_json(root_path: String) -> String {
    match enumerate_regular_files_without_links(Path::new(&root_path)) {
        Ok(files) => {
            let strs: Vec<String> = files
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            serde_json::to_string(&json!({ "ok": true, "value": strs })).unwrap()
        }
        Err(msg) => serde_json::to_string(&json!({ "ok": false, "error": msg })).unwrap(),
    }
}

#[napi]
pub fn resolve_contained_path_without_links_json(
    root_path: String,
    relative_path: Option<String>,
) -> String {
    match resolve_contained_path_without_links(Path::new(&root_path), relative_path.as_deref()) {
        Ok(path) => serde_json::to_string(&json!({
            "ok": true,
            "path": path.to_string_lossy(),
        }))
        .unwrap(),
        Err(reason) => serde_json::to_string(&json!({
            "ok": false,
            "reason": reason,
        }))
        .unwrap(),
    }
}

#[napi]
pub fn inspect_resource_preflight_json(
    input_path: String,
    operation: String,
    limits_json: String,
    options_json: String,
) -> String {
    let limits: ResourceLimits = serde_json::from_str(&limits_json).unwrap_or_default();
    let opts_val: Value = serde_json::from_str(&options_json).unwrap_or(json!({}));
    let mut opts = ResourcePreflightOptions::default();
    if let Some(arr) = opts_val.get("additionalInputPaths").and_then(Value::as_array) {
        opts.additional_input_paths = arr
            .iter()
            .filter_map(Value::as_str)
            .map(PathBuf::from)
            .collect();
    }
    opts.estimated_temp_bytes = opts_val.get("estimatedTempBytes").and_then(Value::as_u64);
    opts.temp_root = opts_val
        .get("tempRoot")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    opts.aborted = opts_val
        .get("aborted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if let Some(free_val) = opts_val.get("freeSpaceOverride") {
        opts.free_space_override = Some(free_val.as_u64());
    }
    wrap_result(inspect_resource_preflight(
        Path::new(&input_path),
        &operation,
        &limits,
        &opts,
    ))
}

#[napi]
pub fn redact_sensitive_paths_napi(message: String, protected_roots_json: String) -> String {
    let roots: Vec<ProtectedPath> =
        serde_json::from_str(&protected_roots_json).unwrap_or_default();
    redact_sensitive_paths(&message, &roots)
}

#[napi]
pub fn redact_sensitive_value_json(value_json: String, protected_roots_json: String) -> String {
    let val: Value = serde_json::from_str(&value_json).unwrap_or(Value::Null);
    let roots: Vec<ProtectedPath> =
        serde_json::from_str(&protected_roots_json).unwrap_or_default();
    serde_json::to_string(&redact_sensitive_value(&val, &roots)).unwrap()
}

#[napi]
pub fn assert_diagnostic_report_target_json(
    report_path: String,
    forbidden_root: Option<String>,
) -> String {
    let res = assert_diagnostic_report_target(
        Path::new(&report_path),
        forbidden_root.as_deref().map(Path::new),
    )
    .map(|p| p.to_string_lossy().into_owned());
    wrap_result(res)
}

#[napi]
pub fn write_diagnostic_report_json(
    report_path: String,
    report_json: String,
    options_json: String,
) -> String {
    let report: Value = serde_json::from_str(&report_json).unwrap_or(Value::Null);
    let opts_val: Value = serde_json::from_str(&options_json).unwrap_or(json!({}));
    let protected_roots: Vec<ProtectedPath> = opts_val
        .get("protectedRoots")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let forbidden_root = opts_val
        .get("forbiddenRoot")
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let opts = DiagnosticReportOptions {
        protected_roots,
        forbidden_root,
    };
    let res = write_diagnostic_report(Path::new(&report_path), &report, &opts)
        .map(|p| p.to_string_lossy().into_owned());
    wrap_result(res)
}

#[napi]
pub fn inspect_translations_json(candidates_json: String) -> String {
    let candidates: Vec<TranslationCandidate> =
        serde_json::from_str(&candidates_json).unwrap_or_default();
    serde_json::to_string(&inspect_translations(&candidates)).unwrap()
}

#[napi]
pub fn translation_quality_summary_napi(quality_json: String) -> Option<String> {
    let quality: TranslationQualityReport = serde_json::from_str(&quality_json).ok()?;
    translation_quality_summary(&quality)
}

#[napi]
pub fn assert_translation_quality_json(quality_json: String) -> String {
    let Ok(quality) = serde_json::from_str::<TranslationQualityReport>(&quality_json) else {
        return "{\"ok\":false}".to_string();
    };
    wrap_result(assert_translation_quality(&quality))
}

#[napi]
pub fn load_rpg_translation_dictionary_json(
    extract_dir: String,
    translation_directory: String,
) -> String {
    wrap_result(load_rpg_translation_dictionary(
        Path::new(&extract_dir),
        Path::new(&translation_directory),
    ))
}
