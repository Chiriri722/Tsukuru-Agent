use crate::Detected;
use core_policy_rs::types::{error_codes, OperationError};
use core_runtime_rs::operation_runtime::OperationRuntime;
use rpgmv_rs::{formats::read_mapping_file, recovery};
use serde_json::{json, Value};

pub fn handle(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    _runtime: &OperationRuntime,
) -> Result<(), OperationError> {
    if !matches!(detected.format.as_str(), "rpgmv" | "rpgmz")
        || detected
            .container
            .as_ref()
            .is_some_and(|c| c.container_type != "directory")
    {
        return Err(OperationError::new(
            error_codes::NOT_IMPLEMENTED,
            "manifest 복구는 느슨한 RPG MV/MZ 추출 팩만 지원합니다",
            Some(json!({"format":detected.format})),
        ));
    }
    let root = &detected.data_dir;
    let extracted = read_mapping_file(&root.join(".extracteddata")).map_err(|err| {
        OperationError::new(
            error_codes::MAPPING_CORRUPT,
            ".extracteddata를 읽을 수 없습니다",
            Some(json!({"message":err.message})),
        )
    })?;
    let options = &request["options"];
    let out = recovery::recover(root, &extracted["main"], options)?;
    let dry_run = out["dryRun"] == true;
    let mut artifacts = vec![];
    if !dry_run {
        artifacts.push(out["manifestPath"].clone());
        artifacts.extend(out.get("backupPath").cloned());
    }
    let mut stats = json!({
        "entries":out["entries"], "files":out["files"], "hashesUpdated":out["hashesUpdated"]
    });
    if dry_run || options["conflictPolicy"].is_string() {
        for key in [
            "dryRun",
            "conflictPolicy",
            "wouldReplaceExisting",
            "wouldConflict",
        ] {
            stats[key] = out[key].clone();
        }
        stats["plannedManifestPath"] = out["manifestPath"].clone();
        if let Some(backup) = out.get("plannedBackupPath") {
            stats["plannedBackupPath"] = backup.clone();
        }
    }
    result["ok"] = true.into();
    result["artifacts"] = Value::Array(artifacts);
    result["stats"] = stats;
    Ok(())
}
