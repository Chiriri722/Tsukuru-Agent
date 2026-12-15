use crate::service::verify_workspace;
use core_policy_rs::{
    path_safety::resolve_contained_path_without_links,
    types::{error_codes, OperationError},
};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use tyrano_validation_rs::shared::calculate_verification_score;
use tyrano_validation_rs::shared::presentation::{human_summary, issue_message, ProtectedMetric};

fn project_root(detected: &Value) -> Result<PathBuf, OperationError> {
    let container = &detected["container"];
    let root = container["rootPath"]
        .as_str()
        .map(Path::new)
        .or_else(|| {
            detected["dataDir"]
                .as_str()
                .and_then(|path| Path::new(path).parent())
        })
        .ok_or_else(|| {
            OperationError::new(
                error_codes::REQUEST_INVALID,
                "GDevelop 프로젝트 경로가 없습니다",
                None,
            )
        })?;
    let nested = container["engine"]["root"].as_str().unwrap_or("");
    if !nested.is_empty() && nested != "." {
        let candidate = resolve_contained_path_without_links(root, Some(nested)).map_err(|_| {
            OperationError::new(
                error_codes::MAPPING_CORRUPT,
                "GDevelop 프로젝트 경로가 안전하지 않습니다",
                None,
            )
        })?;
        if candidate.join("data.js").exists() || candidate.join("www/data.js").exists() {
            return Ok(candidate);
        }
    }
    Ok(root.to_owned())
}

fn failed_report(files: u64, entries: usize, utf8: u64, code: &str, message: &str) -> Value {
    json!({
        "profile":"gdevelop", "ok":false, "filesChecked":files, "entriesChecked":entries,
        "validEntries":entries.saturating_sub(1), "invalidEntries":u64::from(entries > 0),
        "encodingCounts":{"utf8":utf8,"shiftJis":0,"unknown":0}, "encodingWarnings":0,"tokenErrors":1,
        "issues":[{"code":code,"severity":"critical","file":null,"message":message}]
    })
}

fn validate_project(root: &Path) -> Value {
    let relative = "_Extract/manifest.json";
    if !root.join(relative).exists() {
        return failed_report(
            u64::from(root.join("data.js").exists()),
            0,
            0,
            "GDEVELOP_MANIFEST_MISSING",
            "GDevelop _Extract 작업본이 없습니다. 먼저 extract를 실행하세요",
        );
    }
    match verify_workspace(root) {
        Ok(report) => report,
        Err(error) => {
            // Counting entries is diagnostic only. Do not follow a rejected manifest path.
            let entries = resolve_contained_path_without_links(root, Some(relative))
                .ok()
                .and_then(|path| fs::read(path).ok())
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .and_then(|manifest| manifest["entries"].as_array().map(Vec::len))
                .unwrap_or(0);
            let code = match error.code.as_str() {
                error_codes::SOURCE_CHANGED => "GDEVELOP_SOURCE_CHANGED",
                error_codes::PATCH_HASH_MISMATCH => "GDEVELOP_EXTRACT_HASH_MISMATCH",
                _ => "GDEVELOP_REINSERTION_FAILED",
            };
            failed_report(1, entries, 1, code, &error.message)
        }
    }
}

/// Populate the engine-owned fields of a CLI result. The caller writes the
/// returned human summary to stderr when requested.
pub fn verify_gdevelop(
    detected: &Value,
    result: &mut Value,
    emit_summary: bool,
) -> Result<String, OperationError> {
    if !result.is_object() {
        return Err(OperationError::new(
            error_codes::REQUEST_INVALID,
            "GDevelop 검증 결과 객체가 필요합니다",
            None,
        ));
    }
    let report = validate_project(&project_root(detected)?);
    let entries = report["entriesChecked"].as_u64().unwrap_or(0);
    let valid = report["validEntries"].as_u64().unwrap_or(0);
    let ok = report["ok"] == true;
    let validity = if ok { 100 } else { 0 };
    let archive = &detected["container"]["archive"];
    let scores = calculate_verification_score(&json!({
        "extractionCoverage":if entries == 0 { 0 } else { 100 },
        "mappingIntegrity":if entries == 0 { 0.0 } else { (valid as f64 / entries as f64 * 100.0).round() },
        "reinsertionValidity":validity, "protectedScriptIntegrity":validity,
        "containerIntegrity":if archive.is_null() || archive["invalidEntryCount"].as_f64() == Some(0.0) { 100 } else { 0 },
        "critical":if ok { vec![] } else { vec!["gdevelop-workspace-invalid"] }
    })).map_err(|msg| OperationError::new(error_codes::INTERNAL, msg, None))?;

    let warnings: Vec<_> = report["issues"]
        .as_array()
        .into_iter()
        .flatten()
        .map(issue_message)
        .collect();
    let stats = json!({
        "entries":entries,"files":report["filesChecked"],"invalidEntries":report["invalidEntries"],
        "tokenErrors":report["tokenErrors"],"encodingWarnings":report["encodingWarnings"],"score":scores["total"]
    });
    result["validation"] = report;
    result["ok"] = json!(ok && scores["ok"] == true);
    result["warnings"] = json!(warnings);
    result["scores"] = json!({
        "total":scores["total"], "extractionCoverage":scores["extractionCoverage"],
        "mappingIntegrity":scores["mappingIntegrity"], "reinsertionValidity":scores["reinsertionValidity"],
        "protectedScriptIntegrity":scores["protectedScriptIntegrity"], "containerIntegrity":scores["containerIntegrity"],
        "risk":scores["risk"]
    });
    result["change"] = json!({"filesChanged":0,"bytesChanged":0,"textBytesChanged":0,"protectedFilesChanged":0,"protectedScriptDamage":0});
    result["stats"] = stats;
    if result["ok"] != true {
        result["error"] = json!({
            "code":error_codes::VERIFY_FAILED,"message":"검증 실패: GDevelop 작업본을 안전하게 재삽입할 수 없습니다",
            "details":warnings
        });
    }
    Ok(if emit_summary {
        human_summary(result, ProtectedMetric::Integrity)
    } else {
        String::new()
    })
}
