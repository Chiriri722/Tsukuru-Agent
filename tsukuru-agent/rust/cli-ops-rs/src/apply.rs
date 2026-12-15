mod archive;
mod asar;
mod compact;
pub mod engines;
pub mod loose;
mod nw;
mod probe;
#[cfg(test)]
mod tests;

use crate::{internal, paths::paths_overlap, Detected};
use container_rs::{
    file_system_policy::{copy_tree_filtered, CopyTreeOptions},
    provenance::read_container_provenance,
};
use core_policy_rs::{
    path_safety::resolve_lexical,
    types::{error_codes as code, OperationError},
};
use core_runtime_rs::{
    operation_runtime::OperationRuntime, workspace_transaction::WorkspaceTransaction,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

type Op<T> = Result<T, OperationError>;

pub(super) fn copy_tree(source: &Path, target: &Path, excluded: &[PathBuf]) -> Op<()> {
    copy_tree_filtered(source, target, CopyTreeOptions::default(), excluded, true).map_err(
        |cause| {
            OperationError::new(
                code::VERIFY_FAILED,
                "게임 복사본을 만들 수 없습니다",
                Some(json!({"cause":format!("Error: {cause}")})),
            )
        },
    )
}

fn working(request: &Value) -> Op<PathBuf> {
    request["projectPath"]
        .as_str()
        .map(|s| resolve_lexical(Path::new(s)))
        .ok_or_else(|| internal("missing projectPath"))
}

fn output_path(request: &Value, source: &Path, working: &Path) -> Op<PathBuf> {
    let output = match request["outputPath"].as_str() {
        Some(path) => resolve_lexical(Path::new(path)),
        None => {
            let name = source
                .file_name()
                .ok_or_else(|| internal("missing source name"))?
                .to_string_lossy();
            source.with_file_name(format!("{name}_Completed"))
        }
    };
    if paths_overlap(source, &output) || paths_overlap(working, &output) {
        return Err(OperationError::new(
            code::OUTPUT_CONFLICT,
            "컨테이너 출력은 원본과 작업본 양쪽 경로 바깥이어야 합니다",
            Some(json!({"outputPath":output})),
        ));
    }
    if output.exists() && request["options"]["force"] != true {
        return Err(OperationError::new(
            code::OUTPUT_CONFLICT,
            "출력 경로가 이미 존재합니다",
            Some(json!({"outputPath":output})),
        ));
    }
    Ok(output)
}

fn transaction(
    request: &Value,
    output: &Path,
    runtime: &OperationRuntime,
) -> Op<WorkspaceTransaction> {
    WorkspaceTransaction::new(
        output,
        request["options"]["force"] == true,
        Some(runtime.token.clone()),
    )
}

fn warn(result: &mut Value, message: impl Into<String>) {
    if !result["warnings"].is_array() {
        result["warnings"] = json!([]);
    }
    if let Some(list) = result["warnings"].as_array_mut() {
        list.push(Value::String(message.into()));
    }
}

fn with_temp<T>(
    prefix: &str,
    label: &str,
    result: &mut Value,
    action: impl FnOnce(&Path, &mut Value) -> Op<T>,
) -> Op<T> {
    let dir = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .map_err(internal)?;
    let value = action(dir.path(), result);
    if let Err(e) = dir.close() {
        warn(
            result,
            format!(
                "{label} 정리에 실패했습니다({}); 복구 가능한 임시 파일이 남을 수 있습니다",
                e.raw_os_error()
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "UNKNOWN".into())
            ),
        );
    }
    value
}

pub fn handle(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> Op<()> {
    if let Some(pack) = &detected.translation_pack {
        return compact::apply(request, detected, result, runtime, pack);
    }
    let format = &detected.format;
    if format == "unknown" {
        return Err(OperationError::new(
            code::FORMAT_UNKNOWN,
            format!("지원되는 엔진 프로파일을 찾을 수 없습니다: {format}"),
            None,
        ));
    }
    if !matches!(
        format.as_str(),
        "rpgmv" | "rpgmz" | "gdevelop" | "tyrano" | "wolf"
    ) {
        return Err(OperationError::new(
            code::NOT_IMPLEMENTED,
            format!("현재 엔진 프로파일은 진단만 지원합니다: {format}"),
            Some(json!({"format":format})),
        ));
    }
    let options = &request["options"];
    if let Some(prov) = read_container_provenance(&working(request)?)? {
        if options["translationDirectory"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
            && !matches!(prov.engine.engine_type.as_str(), "rpgmv" | "rpgmz")
        {
            return Err(OperationError::new(
                code::NOT_IMPLEMENTED,
                "translationDirectory 자동 조립은 RPG MV/MZ만 지원합니다",
                None,
            ));
        }
        if prov.container_type == "nwjs-package" {
            if options["launchProbe"] == true {
                return Err(OperationError::new(
                    code::NOT_IMPLEMENTED,
                    "launchProbe 프로필 격리는 Electron ASAR 작업본에서만 지원합니다",
                    Some(json!({"container":prov.container_type})),
                ));
            }
            return nw::apply(request, detected, result, runtime, &prov);
        }
        return asar::apply(
            request,
            detected,
            result,
            runtime,
            asar::Workspace::Working(&prov),
            &crate::rpg_progress(request),
        );
    }
    let container = detected
        .container
        .as_ref()
        .map_or("directory", |c| c.container_type.as_str());
    if container == "electron-asar" {
        return Err(OperationError::new(
            code::NOT_IMPLEMENTED,
            "원본 ASAR 직접 적용은 아직 지원하지 않습니다. 먼저 별도 작업 디렉터리로 추출하세요",
            Some(json!({"format":format})),
        ));
    }
    if options["launchProbe"] == true {
        return Err(OperationError::new(
            code::NOT_IMPLEMENTED,
            "launchProbe는 Electron ASAR 컨테이너 작업본 apply에서만 지원합니다",
            Some(json!({"format":format,"container":container})),
        ));
    }
    loose::handle(request, detected, result, runtime)?;
    result["ok"] = true.into();
    Ok(())
}
