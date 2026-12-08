use napi::{Error, Result};
use napi_derive::napi;
use serde_json::json;
use std::path::Path;
use tyrano_validation_rs::shared::*;

fn parse<T: serde::de::DeserializeOwned>(input: &str) -> Result<T> {
    serde_json::from_str(input).map_err(|e| Error::from_reason(e.to_string()))
}

#[napi(js_name = "verificationScore")]
pub fn score(input: String) -> Result<String> {
    Ok(calculate_verification_score(&parse(&input)?)
        .map_err(Error::from_reason)?
        .to_string())
}

#[napi(js_name = "finalizeReport")]
pub fn finalize(input: String) -> Result<String> {
    let mut report = parse(&input)?;
    finalize_validation_report(&mut report).map_err(Error::from_reason)?;
    Ok(report.to_string())
}

#[napi(js_name = "protectedPath")]
pub fn protected(path: String, profiles: Vec<String>) -> Result<bool> {
    let profiles: Vec<ProtectedProfile> =
        serde_json::from_value(json!(profiles)).map_err(|e| Error::from_reason(e.to_string()))?;
    Ok(matches_protected_path(&path, &profiles))
}

#[napi(js_name = "snapshotDirectory")]
pub fn snapshot(root: String, limit: u32) -> Result<String> {
    let files = snapshot_directory(Path::new(&root), limit as usize).map_err(Error::from_reason)?;
    serde_json::to_string(&files).map_err(|e| Error::from_reason(e.to_string()))
}

#[napi(js_name = "diffFileMaps")]
pub fn diff(before: String, after: String, approved: Vec<String>) -> Result<String> {
    let before: Vec<FileMapEntry> = parse(&before)?;
    let after: Vec<FileMapEntry> = parse(&after)?;
    serde_json::to_string(&diff_file_maps(
        &before,
        &after,
        &approved.into_iter().collect(),
    ))
    .map_err(|e| Error::from_reason(e.to_string()))
}
