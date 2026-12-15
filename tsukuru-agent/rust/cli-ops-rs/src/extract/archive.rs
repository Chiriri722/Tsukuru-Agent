use super::{enabled, extract_rpg, gdevelop_stats, rpg_stats, warn};
use crate::{paths::resolve_container_output_path, Detected};
use container_rs::{
    operations::{copy_external_resources, extract_container},
    provenance::{
        create_container_provenance, write_container_provenance, CONTAINER_PROVENANCE_FILE,
    },
    types::ContainerInfo,
};
use core_policy_rs::types::{error_codes as err, OperationError};
use core_runtime_rs::{
    operation_runtime::OperationRuntime, workspace_transaction::WorkspaceTransaction,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn check_nw(request: &Value, info: &ContainerInfo) -> Result<(), OperationError> {
    let has = |feature: &str| info.engine.features.iter().any(|s| s == feature);
    if has("nwjs-directory-form") && !enabled(request, "experimentalNwDirectory") {
        return Err(OperationError::new(
            err::EXPERIMENTAL_FEATURE_DISABLED,
            "directory-form package.nw 추출은 options.experimentalNwDirectory=true가 필요합니다",
            None,
        ));
    }
    if has("nwjs-appended-zip") {
        if !enabled(request, "experimentalNwAppendedZip") {
            return Err(OperationError::new(
                err::EXPERIMENTAL_FEATURE_DISABLED,
                "appended ZIP NW.js 추출은 options.experimentalNwAppendedZip=true가 필요합니다",
                None,
            ));
        }
        let appended = info.archive.as_ref().and_then(|a| a.appended_zip.as_ref());
        if !appended.is_some_and(|a| a.safe_to_repack) {
            let message = appended
                .and_then(|a| a.reason.as_deref())
                .unwrap_or("appended ZIP NW.js 실행 파일은 안전하게 변경할 수 없습니다");
            return Err(OperationError::new(
                err::EXPERIMENTAL_FEATURE_UNSAFE,
                message,
                None,
            ));
        }
    }
    Ok(())
}

fn engine_root(info: &ContainerInfo, workspace: &Path) -> PathBuf {
    info.engine
        .root
        .split('/')
        .filter(|s| !s.is_empty())
        .fold(workspace.to_owned(), |path, part| path.join(part))
}

pub(super) fn extract(
    request: &Value,
    detected: &Detected,
    info: &ContainerInfo,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> Result<(), OperationError> {
    let asar = info.container_type == "electron-asar";
    let gdevelop = detected.format == "gdevelop";
    if !asar && !gdevelop
        || asar && !matches!(detected.format.as_str(), "gdevelop" | "rpgmv" | "rpgmz")
    {
        let message = if asar {
            "현재 ASAR 엔진 프로파일은 진단만 지원합니다"
        } else {
            "현재 package.nw 엔진 프로파일은 GDevelop만 추출할 수 있습니다"
        };
        return Err(OperationError::new(
            err::NOT_IMPLEMENTED,
            message,
            Some(json!({"format":detected.format})),
        ));
    }
    if !asar {
        check_nw(request, info)?;
    }
    let output = resolve_container_output_path(request, Path::new(&info.root_path))?;
    let force = enabled(request, "force");
    let mut transaction = WorkspaceTransaction::new(&output, force, Some(runtime.token.clone()))?;
    let stage = &transaction.staging_path;
    extract_container(info, stage).map_err(crate::internal)?;
    let provenance = create_container_provenance(info, stage)?;
    if let Some(count) = info
        .archive
        .as_ref()
        .map(|a| a.invalid_entry_count)
        .filter(|&n| asar && n > 0)
    {
        warn(result,format!("비정상 ASAR metadata {count}개는 작업본에서 제외되며 재패키징에는 별도 실험 opt-in이 필요합니다"));
    }
    let root = engine_root(info, stage);
    let output_root = engine_root(info, &output);
    let mut artifacts = vec![output.clone()];
    let stats = if gdevelop {
        let report = gdevelop_rs::service::extract(
            &root,
            force,
            enabled(request, "experimentalGdevelopCodeStrings"),
        )?;
        artifacts.push(output_root.join("_Extract"));
        gdevelop_stats(&report)
    } else {
        let data = root.join("data");
        if !data.exists() {
            return Err(OperationError::new(
                err::FORMAT_UNKNOWN,
                "ASAR 안에서 MZ data 폴더를 찾지 못했습니다",
                Some(json!({"dataDir":data})),
            ));
        }
        let report = extract_rpg(request, &data, runtime)?;
        artifacts
            .extend(["Extract", ".extracteddata"].map(|name| output_root.join("data").join(name)));
        rpg_stats(&report, true)
    };
    if asar {
        copy_external_resources(info, stage).map_err(crate::internal)?;
    }
    write_container_provenance(stage, &provenance)?;
    let commit_stage = if !asar {
        "extract-nw-commit"
    } else if gdevelop {
        "extract-asar-gdevelop-commit"
    } else {
        "extract-asar-commit"
    };
    runtime.throw_if_aborted(Some(commit_stage))?;
    transaction.commit(vec![])?;
    artifacts.push(output.join(CONTAINER_PROVENANCE_FILE));
    result["artifacts"] = json!(artifacts);
    result["stats"] = stats;
    Ok(())
}
