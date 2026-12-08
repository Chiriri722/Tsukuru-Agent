use core_policy_rs::types::error_codes;
use napi_derive::napi;
use serde_json::Value;
use std::path::Path;
use wolf_rs::apply::{apply_to_copy, inspect_wolf_binary_mappings};
use wolf_rs::extract::extract;

#[napi(js_name = "inspectWolfBinaryMappings")]
pub fn inspect_mappings(root: String, manifest: String) -> napi::Result<String> {
    let manifest =
        serde_json::from_str(&manifest).map_err(|err| napi::Error::from_reason(err.to_string()))?;
    inspect_wolf_binary_mappings(Path::new(&root), &manifest)
        .map(|report| report.to_string())
        .map_err(napi::Error::from_reason)
}

#[napi(js_name = "applyWolfToCopy")]
pub fn apply_copy(source: String, output: String) -> napi::Result<String, String> {
    let report = apply_to_copy(Path::new(&source), Path::new(&output))
        .map_err(|err| napi::Error::new(err.code, err.message))?;
    serde_json::to_string(&report)
        .map_err(|err| napi::Error::new(error_codes::INTERNAL.to_owned(), err.to_string()))
}

#[napi_derive::napi(js_name = "extractWolf")]
pub fn extract_node(folder: String, options: Value) -> napi::Result<Value, String> {
    let opt = serde_json::from_value(options)
        .map_err(|e| napi::Error::new(error_codes::REQUEST_INVALID.to_owned(), e.to_string()))?;
    extract(Path::new(&folder), &opt, None, |msg| eprintln!("{msg}"))
        .map_err(|e| napi::Error::new(e.code, e.message))
}
