use crate::{internal, Detected};
use core_policy_rs::types::{error_codes, OperationError};
use core_runtime_rs::operation_runtime::OperationRuntime;
use serde_json::{json, Value};
use std::path::Path;
use tyrano_validation_rs::shared::{
    calculate_verification_score,
    presentation::{human_summary, ProtectedMetric},
};

mod asar;
mod manifest;
#[cfg(test)]
mod tests;
mod tyrano;

type Result<T> = std::result::Result<T, OperationError>;

fn empty_change() -> Value {
    json!({"filesChanged":0,"bytesChanged":0,"textBytesChanged":0,
        "protectedFilesChanged":0,"protectedScriptDamage":0})
}

fn score(result: &mut Value, input: Value) -> Result<bool> {
    let scores = calculate_verification_score(&input).map_err(internal)?;
    result["scores"] = json!({
        "total":scores["total"], "extractionCoverage":scores["extractionCoverage"],
        "mappingIntegrity":scores["mappingIntegrity"],"reinsertionValidity":scores["reinsertionValidity"],
        "protectedScriptIntegrity":scores["protectedScriptIntegrity"],"containerIntegrity":scores["containerIntegrity"],
        "risk":scores["risk"]
    });
    Ok(scores["ok"] == true)
}

fn mapping_integrity(validation: &Value) -> u64 {
    let entries = validation["entriesChecked"].as_u64().unwrap_or(0);
    if entries == 0 {
        return 0;
    }
    let valid = validation["validEntries"].as_u64().unwrap_or(0);
    (valid as f64 / entries as f64 * 100.).round() as u64
}

fn review_requested(request: &Value) -> bool {
    request["schemaVersion"] == 2 && !request["options"]["review"].is_null()
}

pub fn assert_review_target(request: &Value, data_dir: &Path) -> Result<()> {
    if review_requested(request) {
        rpgmv_rs::review::report_target(data_dir, request)?;
    }
    Ok(())
}

pub fn handle(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> Result<()> {
    let emit = request["options"]["humanSummary"] == true;
    let format = detected.format.as_str();
    if !matches!(
        format,
        "rpgmv" | "rpgmz" | "wolf" | "tyrano" | "gdevelop" | "nwjs"
    ) {
        return Err(OperationError::new(
            error_codes::FORMAT_UNKNOWN,
            format!("지원되는 엔진 프로파일을 찾을 수 없습니다: {format}"),
            None,
        ));
    }
    let metric = if let Some(c) = detected
        .container
        .as_ref()
        .filter(|c| c.container_type == "electron-asar")
    {
        if review_requested(request) {
            return Err(OperationError::new(
                error_codes::REQUEST_INVALID,
                "review는 먼저 추출한 RPG 작업본에서 실행해야 합니다",
                None,
            ));
        }
        asar::verify(c, result)?;
        ProtectedMetric::Damage { assessed: false }
    } else {
        match format {
            "gdevelop" => {
                let info = json!({"dataDir":detected.data_dir,"container":detected.container});
                let summary = gdevelop_rs::verify::verify_gdevelop(&info, result, emit)?;
                if !summary.is_empty() {
                    eprint!("{summary}");
                }
                return Ok(());
            }
            "tyrano" => {
                tyrano::verify(detected, result)?;
                ProtectedMetric::Integrity
            }
            _ => ProtectedMetric::Damage {
                assessed: manifest::verify(request, detected, result, runtime)?,
            },
        }
    };
    if emit {
        eprint!("{}", human_summary(result, metric));
    }
    Ok(())
}
