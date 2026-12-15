use super::{empty_change, mapping_integrity, review_requested, score, Result};
use crate::{internal, paths::extraction_workspace_path, Detected};
use core_policy_rs::{
    contracts::read_extract_manifest,
    manifest::MANIFEST_FILE,
    path_safety::{normalize_lexical, resolve_lexical},
    translation_lint::{
        add_translation_issue, inspect_translations, translation_quality_summary, TranslationIssue,
    },
    types::{error_codes, OperationError},
};
use core_runtime_rs::operation_runtime::OperationRuntime;
use rpgmv_rs::{apply, recovery::resolve_extract_artifact_path, review};
use serde_json::{json, Value};
use std::{collections::HashSet, path::Path};
use tyrano_validation_rs::shared::{
    diff_file_maps, presentation::issue_message, snapshot_directory,
};

fn inspect_artifacts(
    detected: &Detected,
    rpg: bool,
    issues: &mut Vec<String>,
) -> Result<Option<Value>> {
    let extract = normalize_lexical(&extraction_workspace_path(detected));
    if !extract.exists() {
        issues.push(format!(
            "추출 산출물 디렉터리가 없습니다: {}",
            extract.display()
        ));
        return Ok(None);
    }
    let path = resolve_extract_artifact_path(&extract, MANIFEST_FILE)?;
    let manifest = if path.exists() {
        let manifest = read_extract_manifest(&path)?;
        let format = manifest["format"].as_str().unwrap_or("undefined");
        let patch_format = if rpg {
            Some("rpgmv")
        } else if detected.format == "wolf" {
            Some("wolf")
        } else {
            None
        };
        if Some(format) != patch_format {
            issues.push(format!(
                "manifest 포맷({format})과 실제 포맷({})이 다릅니다",
                detected.format
            ));
        }
        let entries = manifest["entries"]
            .as_array()
            .expect("validated manifest has entries");
        if entries.is_empty() {
            issues.push("manifest entries가 비어 있습니다".into());
        }
        let mut seen = HashSet::new();
        for entry in entries {
            let file = entry["extractFile"]
                .as_str()
                .expect("validated extractFile is a string");
            if seen.insert(file) && !resolve_extract_artifact_path(&extract, file)?.exists() {
                issues.push(format!("추출 텍스트 파일이 없습니다: {file}"));
            }
        }
        Some(manifest)
    } else {
        issues.push(
            "manifest.json이 없습니다(구버전 추출 산출물이면 patch를 사용할 수 없습니다)".into(),
        );
        None
    };
    let mapping_base = if rpg { &detected.data_dir } else { &extract };
    if !mapping_base.join(".extracteddata").exists() {
        issues.push(".extracteddata 파일이 없습니다(apply에 필요합니다)".into());
    }
    Ok(manifest)
}

fn compare_output(request: &Value, issues: &mut Vec<String>) -> (Value, bool) {
    let Some(output) = request["outputPath"].as_str().filter(|s| !s.is_empty()) else {
        return (empty_change(), false);
    };
    let source = resolve_lexical(Path::new(request["projectPath"].as_str().unwrap_or("")));
    let target = resolve_lexical(Path::new(output));
    if source.as_os_str() == target.as_os_str() {
        issues.push("원본 경로와 출력 경로는 같을 수 없습니다".into());
    } else if !target.is_dir() {
        issues.push(format!("비교할 출력 디렉터리가 없습니다: {output}"));
    } else {
        let maps = snapshot_directory(&source, 20_000).and_then(|a| {
            snapshot_directory(&target, 20_000).map(|b| diff_file_maps(&a, &b, &HashSet::new()))
        });
        match maps {
            Ok(d) => {
                if d.protected_script_damage > 0 {
                    issues.push("보호 스크립트가 변형되었습니다".into());
                }
                return (
                    json!({"filesChanged":d.files_changed,"bytesChanged":d.bytes_changed,
                    "textBytesChanged":d.text_bytes_changed,"protectedFilesChanged":d.protected_files_changed,
                    "protectedScriptDamage":d.protected_script_damage}),
                    true,
                );
            }
            Err(message) => issues.push(format!("출력 비교에 실패했습니다: Error: {message}")),
        }
    }
    (empty_change(), false)
}

type ReviewPlan = (apply::ApplyPlan, Vec<apply::Translation>);

fn check_translations(
    root: &Path,
    result: &mut Value,
    issues: &mut Vec<String>,
    quality_warnings: &mut Vec<String>,
) -> Option<ReviewPlan> {
    let planned = apply::load_plan(root).and_then(|plan| {
        let (translations, quality) = apply::plan_translations(&plan, false, false, None)?;
        Ok((plan, translations, quality))
    });
    match planned {
        Ok((plan, translations, quality)) => {
            if quality.mechanical == "fail" {
                issues.push("번역 무결성 검사에 실패했습니다".into());
            }
            quality_warnings.extend(translation_quality_summary(&quality));
            result["translationQuality"] = json!(quality);
            Some((plan, translations))
        }
        Err(error) => {
            let mut quality = inspect_translations(&[]);
            add_translation_issue(
                &mut quality,
                TranslationIssue {
                    code: "RPG_TRANSLATION_SOURCE_UNAVAILABLE".into(),
                    severity: "error".into(),
                    file: "Backup".into(),
                    entry_id: None,
                    reason: Some(error.code),
                },
            );
            quality.mechanical = "not-run".into();
            result["translationQuality"] = json!(quality);
            issues.push("번역 검사에 필요한 원문 또는 매핑을 확인할 수 없습니다".into());
            None
        }
    }
}

fn publish_review(
    request: &Value,
    root: &Path,
    result: &mut Value,
    manifest: Option<&Value>,
    plan: Option<&ReviewPlan>,
    runtime: &OperationRuntime,
) -> Result<()> {
    if !review_requested(request) {
        return Ok(());
    }
    review::report_target(root, request)?;
    let Some((manifest, (plan, translations))) = manifest
        .zip(plan)
        .filter(|_| result["validation"]["invalidEntries"] == 0)
    else {
        return Err(OperationError::new(
            error_codes::MAPPING_CORRUPT,
            "review에 필요한 원문/manifest 매핑이 유효하지 않습니다",
            None,
        ));
    };
    let report = review::from_plan(plan, manifest, translations, &request["options"]["review"])?;
    let out = review::publish_report(root, request, &report, || {
        runtime.throw_if_aborted(Some("before-review-publication"))
    })?;
    result["artifacts"]
        .as_array_mut()
        .expect("CLI artifact list")
        .push(out["artifact"].clone());
    result["stats"]["review"] = out["review"].clone();
    runtime.throw_if_aborted(Some("after-review-publication"))
}

pub(super) fn verify(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> Result<bool> {
    let rpg = matches!(detected.format.as_str(), "rpgmv" | "rpgmz");
    let mut issues = vec![];
    let manifest = inspect_artifacts(detected, rpg, &mut issues)?;
    let entries = manifest
        .as_ref()
        .and_then(|m| m["entries"].as_array())
        .map_or(0, Vec::len);
    let ready_extract = issues.is_empty() && entries > 0;
    let mut blocking = issues.clone();
    let mut critical = vec![];
    let root = &detected.data_dir;
    if let Some(m) = &manifest {
        let report = if rpg {
            Some(rpgmv_rs::validation::inspect_project(root, m)?)
        } else if detected.format == "wolf" {
            Some(wolf_rs::apply::inspect_wolf_binary_mappings(root, m).map_err(internal)?)
        } else {
            None
        };
        if let Some(v) = report {
            for issue in v["issues"].as_array().into_iter().flatten() {
                let message = issue_message(issue);
                if issue["severity"] != "warning" {
                    blocking.push(message.clone());
                }
                if issue["severity"] == "critical" {
                    critical.push(issue["code"].clone());
                }
                issues.push(message);
            }
            result["validation"] = v;
        }
    }
    let start = issues.len();
    let mut summaries = vec![];
    let review_plan = if rpg && manifest.is_some() {
        check_translations(root, result, &mut issues, &mut summaries)
    } else {
        None
    };
    let (change, compared) = compare_output(request, &mut issues);
    blocking.extend_from_slice(&issues[start..]);
    let report = &result["validation"];
    let integrity = if report.is_null() {
        u64::from(ready_extract) * 100
    } else {
        mapping_integrity(report)
    };
    let ready = blocking.is_empty() && ready_extract && (report.is_null() || report["ok"] == true);
    let damage = change["protectedScriptDamage"].as_u64().unwrap_or(0);
    if damage > 0 {
        critical.insert(0, "protected-script-changed".into());
    }
    let reinsertion = if !ready {
        0
    } else if compared && request["options"]["verifyDepth"] == "deep" {
        80
    } else {
        50
    };
    let container = if detected
        .container
        .as_ref()
        .and_then(|c| c.archive.as_ref())
        .is_some_and(|a| a.integrity == "unreadable")
    {
        50
    } else {
        100
    };
    let passed = score(
        result,
        json!({"extractionCoverage":u64::from(ready_extract)*100,"mappingIntegrity":integrity,
        "reinsertionValidity":reinsertion,"protectedScriptIntegrity":if !compared {50} else if damage==0 {100} else {0},
        "containerIntegrity":container,"critical":critical}),
    )?;
    result["ok"] = (blocking.is_empty() && passed).into();
    issues.extend(summaries);
    result["warnings"] = json!(issues);
    result["change"] = change;
    let mut stats = json!({"entries":entries,"score":result["scores"]["total"]});
    let report = &result["validation"];
    if !report.is_null() {
        stats["files"] = report["filesChecked"].clone();
        for k in ["invalidEntries", "tokenErrors", "encodingWarnings"] {
            stats[k] = report[k].clone();
        }
    }
    result["stats"] = stats;
    if result["ok"] == false {
        result["error"] = json!({"code":error_codes::VERIFY_FAILED,
            "message":format!("검증 실패: {}건",blocking.len()),"details":blocking});
    }
    publish_review(
        request,
        root,
        result,
        manifest.as_ref(),
        review_plan.as_ref(),
        runtime,
    )?;
    Ok(compared)
}
