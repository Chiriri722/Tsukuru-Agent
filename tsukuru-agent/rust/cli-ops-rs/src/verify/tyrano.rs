use super::{empty_change, mapping_integrity, score, Result};
use crate::{paths::tyrano_project_root, Detected};
use core_policy_rs::{
    path_safety::resolve_contained_path_without_links,
    types::{error_codes, OperationError},
};
use serde_json::{json, Value};
use std::{fs, path::Path};
use tyrano_validation_rs::{
    inspect_project, shared::presentation::issue_message, verify_workspace,
};

const MANIFEST: &str = "data/_Extract/manifest.json";

fn failed_workspace(root: &Path, err: OperationError) -> Result<Value> {
    let mut report = inspect_project(root)?;
    let entries = resolve_contained_path_without_links(root, Some(MANIFEST))
        .ok()
        .and_then(|path| fs::read(path).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["entries"].as_array().map(Vec::len))
        .unwrap_or(0);
    let code = match err.code.as_str() {
        error_codes::SOURCE_CHANGED => "TYRANO_SOURCE_CHANGED",
        error_codes::PATCH_HASH_MISMATCH => "TYRANO_EXTRACT_HASH_MISMATCH",
        error_codes::ENCODING_UNREPRESENTABLE => "TYRANO_ENCODING_UNREPRESENTABLE",
        error_codes::MAPPING_CORRUPT => "TYRANO_MAPPING_CORRUPT",
        _ => "TYRANO_REINSERTION_FAILED",
    };
    report["ok"] = false.into();
    report["entriesChecked"] = entries.into();
    report["invalidEntries"] = u64::from(entries > 0).into();
    report["validEntries"] = entries.saturating_sub(1).into();
    report["tokenErrors"] = (report["tokenErrors"].as_u64().unwrap_or(0) + 1).into();
    let file = err.details.as_ref().and_then(|d| d["sourceFile"].as_str());
    report["issues"]
        .as_array_mut()
        .expect("Tyrano structural issues are an array")
        .push(json!({"code":code,"severity":"critical","file":file,"message":err.message}));
    Ok(report)
}

pub(super) fn verify(detected: &Detected, result: &mut Value) -> Result<()> {
    let root = tyrano_project_root(detected);
    let workspace = root.join(MANIFEST).exists();
    let report = if workspace {
        verify_workspace(&root).or_else(|err| failed_workspace(&root, err))?
    } else {
        inspect_project(&root)?
    };
    let ok = report["ok"] == true;
    let mut warnings = Vec::new();
    if !workspace {
        warnings.push("Tyrano 원본 구조 검사는 완료했지만 data/_Extract 작업본이 없습니다. 먼저 extract를 실행하세요".to_owned());
    }
    warnings.extend(
        report["issues"]
            .as_array()
            .into_iter()
            .flatten()
            .map(issue_message),
    );
    let integrity = if workspace {
        u64::from(report["entriesChecked"].as_u64().unwrap_or(0) > 0) * 100
    } else {
        mapping_integrity(&report)
    };
    let critical = if ok {
        vec![]
    } else if workspace {
        vec!["tyrano-workspace-invalid"]
    } else {
        vec!["tyrano-structure-invalid"]
    };
    result["validation"] = report;
    let passed = score(
        result,
        json!({
            "extractionCoverage":if workspace {100} else {0}, "mappingIntegrity":integrity,
            "reinsertionValidity":if workspace && ok {100} else {0},"protectedScriptIntegrity":if ok {100} else {0},
            "containerIntegrity":100,"critical":critical
        }),
    )?;
    result["ok"] = (workspace && ok && passed).into();
    if result["ok"] == false {
        let message = if workspace {
            "검증 실패: Tyrano 작업본을 안전하게 재삽입할 수 없습니다".into()
        } else if ok {
            "검증 제한: Tyrano 추출 작업본이 없습니다".into()
        } else {
            format!(
                "검증 실패: Tyrano 구조 오류 {}건",
                result["validation"]["tokenErrors"]
            )
        };
        result["error"] =
            json!({"code":error_codes::VERIFY_FAILED,"message":message,"details":warnings});
    }
    let report = &result["validation"];
    result["stats"] = json!({"entries":report["entriesChecked"], "files":report["filesChecked"],
        "invalidEntries":report["invalidEntries"], "tokenErrors":report["tokenErrors"],
        "encodingWarnings":report["encodingWarnings"],"score":result["scores"]["total"]});
    result["warnings"] = json!(warnings);
    result["change"] = empty_change();
    Ok(())
}
