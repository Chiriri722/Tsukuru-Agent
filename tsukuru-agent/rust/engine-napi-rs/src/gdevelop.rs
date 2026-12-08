use crate::outcome;
use core_policy_rs::types::{error_codes, OperationError};
use gdevelop_rs::{profile, service, verify};
use napi::{Env, Error, JsFunction};
use napi_derive::napi;
use serde_json::{json, Value};
use std::path::Path;

#[napi(js_name = "gdevelopExtract")]
pub fn extract(project: String, force: bool, experimental: bool) -> String {
    outcome(service::extract(Path::new(&project), force, experimental))
}

#[napi(js_name = "gdevelopApply")]
pub fn apply(project: String, output: String, force: bool, experimental: bool) -> String {
    outcome(service::apply_to_copy(
        Path::new(&project),
        Path::new(&output),
        force,
        experimental,
    ))
}

#[napi(js_name = "gdevelopVerify")]
pub fn verify_workspace(project: String) -> String {
    outcome(service::verify_workspace(Path::new(&project)))
}

fn input(json: &str) -> Result<Value, OperationError> {
    serde_json::from_str(json)
        .map_err(|e| OperationError::new(error_codes::REQUEST_INVALID, e.to_string(), None))
}

#[napi(js_name = "gdevelopVerifyOperation")]
pub fn verify_operation(detected: String, result: String, human_summary: bool) -> String {
    outcome((|| {
        let detected = input(&detected)?;
        let mut result = input(&result)?;
        let stderr = verify::verify_gdevelop(&detected, &mut result, human_summary)?;
        Ok(json!({"result": result, "stderr": stderr}))
    })())
}

#[napi(js_name = "analyzeGDevelopCodeSource")]
pub fn analyze_source(env: Env, source: String, file: String) -> napi::Result<Value> {
    match profile::analyze_source(&source, &file) {
        Ok(report) => serde_json::to_value(report).map_err(|e| Error::from_reason(e.to_string())),
        Err(error) => {
            let constructor: JsFunction = env.get_global()?.get_named_property("SyntaxError")?;
            let message =
                env.create_string(error.strip_prefix("SyntaxError: ").unwrap_or(&error))?;
            Err(constructor.new_instance(&[message])?.into_unknown().into())
        }
    }
}

#[napi(js_name = "analyzeGDevelopCodeProject")]
pub fn analyze_project(project: String) -> napi::Result<Value, String> {
    let analysis =
        profile::analyze_project(Path::new(&project)).map_err(|e| Error::new(e.code, e.message))?;
    serde_json::to_value(analysis)
        .map_err(|e| Error::new(error_codes::INTERNAL.to_owned(), e.to_string()))
}

#[napi(js_name = "rewriteGDevelopCodeSource")]
pub fn rewrite_source(source: String, entries: Value) -> napi::Result<String> {
    let entries: Vec<profile::Replacement> =
        serde_json::from_value(entries).map_err(|e| Error::from_reason(e.to_string()))?;
    profile::rewrite_source(&source, &entries).map_err(Error::from_reason)
}

#[napi(js_name = "encodeJavaScriptString")]
pub fn encode_javascript_string(value: String, quote: String) -> napi::Result<String> {
    profile::encode_javascript_string(&value, &quote).map_err(Error::from_reason)
}
