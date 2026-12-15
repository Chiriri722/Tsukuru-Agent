use super::{empty_change, score, Result};
use container_rs::types::ContainerInfo;
use core_policy_rs::{path_safety::relative_path_string, types::error_codes};
use core_runtime_rs::runtime_diagnostics::inspect_electron_runtime;
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn verify(container: &ContainerInfo, result: &mut Value) -> Result<()> {
    let archive = container.archive.as_ref();
    let mut integrity = match archive {
        Some(a) if a.file_count > 0 && a.integrity != "unreadable" => {
            if a.invalid_entry_count > 0 {
                70
            } else {
                100
            }
        }
        _ => 50,
    };
    let mut critical = vec![];
    if container.engine.engine_type == "unknown" {
        critical.push("engine-unknown");
    }
    let mut warnings = vec![String::from(
        "ASAR 컨테이너는 식별되었지만 추출 산출물은 아직 없습니다",
    )];
    if let Some(path) = container.archive_path.as_deref().filter(|p| !p.is_empty()) {
        let root = Path::new(&container.root_path);
        let archive_path = Path::new(path);
        let runtime = inspect_electron_runtime(
            root,
            archive_path,
            &relative_path_string(root, archive_path),
        );
        if runtime.blocked {
            integrity = 0;
            critical.push("electron-asar-integrity-mismatch");
        }
        if runtime
            .signature
            .as_ref()
            .is_some_and(|s| s.status == "hash-mismatch")
        {
            integrity = integrity.min(40);
            critical.push("authenticode-hash-mismatch");
        }
        warnings.extend(runtime.warnings.iter().cloned());
        result["runtime"] = json!(runtime);
    }
    score(
        result,
        json!({"extractionCoverage":0,"mappingIntegrity":0,"reinsertionValidity":0,
        "protectedScriptIntegrity":50,"containerIntegrity":integrity,"critical":critical}),
    )?;
    result["change"] = empty_change();
    result["stats"] =
        json!({"entries":archive.map_or(0,|a| a.file_count), "score":result["scores"]["total"]});
    result["ok"] = false.into();
    result["error"] = json!({"code":error_codes::VERIFY_FAILED,
        "message":"검증 실패: ASAR 추출 산출물이 없습니다","details":warnings});
    result["warnings"] = json!(warnings);
    Ok(())
}
