use crate::service::verify_workspace;
use core_policy_rs::{
    path_safety::resolve_contained_path_without_links,
    types::{error_codes, OperationError},
};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};
use tyrano_validation_rs::shared::calculate_verification_score;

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

fn display<'a>(value: &'a Value, default: &'a str) -> Cow<'a, str> {
    match value {
        Value::Null => Cow::Borrowed(default),
        Value::String(text) => Cow::Borrowed(text),
        _ => Cow::Owned(value.to_string()),
    }
}

fn issue_message(issue: &Value) -> String {
    let mut position = String::new();
    if let Some(line) = issue["line"].as_u64().filter(|n| *n != 0) {
        position = format!(":{line}");
        if let Some(column) = issue["column"].as_u64().filter(|n| *n != 0) {
            position.push_str(&format!(":{column}"));
        }
    }
    format!(
        "[{}] {}{position}: {}",
        display(&issue["code"], "undefined"),
        display(&issue["file"], "(project)"),
        display(&issue["message"], "undefined")
    )
}

fn human_summary(result: &Value) -> String {
    let engine = &result["engine"];
    let scores = &result["scores"];
    if engine.is_null() || scores.is_null() {
        return String::new();
    }
    let mut lines = vec![
        format!(
            "[Tsukuru Agent] container={} engine={} wrapper={}",
            display(&result["container"]["type"], "unknown"),
            display(&engine["type"], "undefined"),
            display(&engine["wrapper"], "none")
        ),
        format!(
            "[Tsukuru Agent] score={}/100 risk={}",
            scores["total"],
            display(&scores["risk"], "undefined")
        ),
        format!(
            "[Tsukuru Agent] extraction={}% reinsert={}% protected-script-integrity={}%",
            scores["extractionCoverage"],
            scores["reinsertionValidity"],
            scores["protectedScriptIntegrity"]
        ),
    ];
    let runtime = &result["runtime"];
    if !runtime.is_null() {
        lines.push(format!(
            "[Tsukuru Agent] runtime-risk={} fuse={} asar-integrity={} signature={}",
            display(&runtime["risk"], "unassessed"),
            display(
                &runtime["fuses"]["embeddedAsarIntegrityValidation"],
                "unknown"
            ),
            display(&runtime["asarIntegrity"]["status"], "unassessed"),
            display(&runtime["signature"]["status"], "unassessed")
        ));
    }
    let report = &result["validation"];
    lines.push(format!("[Tsukuru Agent] validation=gdevelop files={} entries={} invalid={} token-errors={} encoding-warnings={}",
        report["filesChecked"], report["entriesChecked"], report["invalidEntries"], report["tokenErrors"], report["encodingWarnings"]));
    lines.push(String::new());
    lines.join("\n")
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
        human_summary(result)
    } else {
        String::new()
    })
}
