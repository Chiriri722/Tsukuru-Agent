mod archive;

use crate::{
    pack,
    paths::{gdevelop_project_root, resolve_container_output_path, tyrano_project_root},
    Detected,
};
use container_rs::{
    file_system_policy::{copy_tree_without_links, CopyTreeOptions},
    types::ContainerInfo,
};
use core_policy_rs::types::{error_codes as err, OperationError};
use core_runtime_rs::{
    operation_runtime::OperationRuntime,
    rpg_translation_pack::{RpgPackFlags, RPG_PACK_ARTIFACTS, RPG_PACK_FILE},
    sinks::{Logger, ProgressSink, StderrLogger, StderrProgressSink},
    workspace_transaction::WorkspaceTransaction,
};
use serde_json::{json, Value};
use std::{fs, path::Path};

fn enabled(request: &Value, key: &str) -> bool {
    request["options"][key] == true
}

pub fn rpg_pack_flags(request: &Value) -> RpgPackFlags {
    let full = request["profile"] == "full";
    let advanced = request["profile"] == "advanced";
    let extra = |key| Some(full || advanced && enabled(request, key));
    RpgPackFlags {
        ext_plugin: extra("ext_plugin"),
        ext_src: extra("ext_src"),
        ext_javascript: extra("ext_javascript"),
        ext_note: extra("ext_note"),
        ex_json: extra("exJson"),
        autoline: Some(advanced && enabled(request, "autoline")),
    }
}

pub fn estimated_temp_bytes(
    request: &Value,
    container: &ContainerInfo,
) -> Result<u64, OperationError> {
    pack::estimated_temp_bytes(container, &rpg_pack_flags(request))
}

fn extract_rpg(
    request: &Value,
    data: &Path,
    runtime: &OperationRuntime,
) -> Result<Value, OperationError> {
    let mut options = serde_json::to_value(rpg_pack_flags(request)).map_err(crate::internal)?;
    options["dir"] = json!(data);
    options["force"] = json!(enabled(request, "force"));
    if request["profile"] == "advanced" {
        options["decryptImg"] = json!(enabled(request, "decryptImg"));
        options["decryptAudio"] = json!(enabled(request, "decryptAudio"));
    }
    rpgmv_rs::extract::extract_with_context(&options, &runtime.token, &crate::rpg_progress(request))
}

fn rpg_stats(report: &Value, timing: bool) -> Value {
    let mut stats = json!({
        "files":report["extractedFiles"].as_array().map_or(0,Vec::len),
        "entries":report["manifestEntries"].as_u64().unwrap_or(0),
        "textBytes":report["textBytes"],
    });
    if timing {
        stats["elapsedMs"] = json!(report["elapsedMs"].as_f64().unwrap_or_default().round() as u64);
    }
    stats
}

fn gdevelop_stats(report: &Value) -> Value {
    json!({"files":report["extractedFiles"],"entries":report["extractedEntries"],
        "codeEntries":report["codeEntries"],"ambiguousCodeStrings":report["ambiguousCodeStrings"]})
}

fn warn(result: &mut Value, message: impl Into<String>) {
    if let Some(warnings) = result["warnings"].as_array_mut() {
        warnings.push(Value::String(message.into()));
    }
}

fn extract_translation_pack(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> Result<(), OperationError> {
    if request["schemaVersion"] != 2
        || request["outputPath"].as_str().is_none_or(str::is_empty)
        || enabled(request, "decryptImg")
        || enabled(request, "decryptAudio")
    {
        return Err(OperationError::new(err::REQUEST_INVALID, "번역 작업팩은 v2의 별도 outputPath가 필요하며 이미지/음원 추출과 함께 사용할 수 없습니다", None));
    }
    let info = detected
        .container
        .as_ref()
        .filter(|_| detected.translation_pack.is_none())
        .ok_or_else(|| {
            OperationError::new(
                err::FORMAT_MISMATCH,
                "번역 작업팩은 원본 게임에서 추출하세요",
                None,
            )
        })?;
    let flags = rpg_pack_flags(request);
    let output = resolve_container_output_path(request, Path::new(&info.root_path))?;
    let mut transaction = WorkspaceTransaction::new(
        &output,
        enabled(request, "force"),
        Some(runtime.token.clone()),
    )?;
    let stage = tempfile::Builder::new()
        .prefix("tsukuru-rpg-input-")
        .tempdir()
        .map_err(crate::internal)?;
    let outcome = (|| {
        let (data, pack, report) = pack::prepare_rpg_translation_pack(
            info,
            &flags,
            stage.path(),
            runtime,
            &crate::rpg_progress(request),
        )?;
        let staging = &transaction.staging_path;
        for artifact in RPG_PACK_ARTIFACTS {
            copy_tree_without_links(
                &data.join(artifact),
                &staging.join(artifact),
                CopyTreeOptions::default(),
            )
            .map_err(crate::internal)?;
        }
        fs::write(
            staging.join(RPG_PACK_FILE),
            serde_json::to_vec_pretty(&pack).map_err(crate::internal)?,
        )
        .map_err(crate::internal)?;
        runtime.throw_if_aborted(Some("compact-extract-commit"))?;
        transaction.commit(vec![])?;
        let mut artifacts = vec![output.clone()];
        artifacts.extend(RPG_PACK_ARTIFACTS.iter().map(|name| output.join(name)));
        artifacts.push(output.join(RPG_PACK_FILE));
        result["artifacts"] = json!(artifacts);
        result["stats"] = rpg_stats(&report, false);
        warn(result,"번역 작업팩에는 이미지·음원·Live2D 모델·플러그인 구현 JS가 포함되지 않습니다. 재적용 시 원본 게임을 지정하세요");
        if [
            flags.ext_plugin,
            flags.ext_src,
            flags.ext_javascript,
            flags.ex_json,
        ]
        .contains(&Some(true))
        {
            warn(result,"확장 추출에는 모델명·모션명·파일명·명령어 등 비번역 설정이 섞입니다. 자동 일괄 번역하지 말고 검토하세요. 플러그인 구현 내부의 UI 문자열은 추출하지 않습니다");
        }
        Ok(())
    })();
    if stage.close().is_err() {
        warn(result, "번역 작업팩 임시 입력 정리에 실패했습니다");
    }
    outcome
}

fn extract_loose(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> Result<(), OperationError> {
    let force = enabled(request, "force");
    match detected.format.as_str() {
        "rpgmv" | "rpgmz" => {
            let data = &detected.data_dir;
            let report = extract_rpg(request, data, runtime)?;
            let mut artifacts = vec![
                json!(data.join("Extract")),
                json!(data.join("Backup")),
                json!(data.join(".extracteddata")),
            ];
            if let Some(path) = report["manifestPath"].as_str().filter(|s| !s.is_empty()) {
                artifacts.push(json!(path));
            }
            result["artifacts"] = Value::Array(artifacts);
            result["stats"] = rpg_stats(&report, true);
        }
        "wolf" => {
            let full = request["profile"] == "full";
            let advanced = request["profile"] == "advanced";
            let config = wolf_rs::extract::Options {
                force: true,
                ext_buran: full || advanced && enabled(request, "extBuran"),
                ext_all: full || advanced && enabled(request, "extAll"),
                ext_pattern: advanced && enabled(request, "extPattern"),
            };
            let logger = StderrLogger::new(false, crate::protected_paths(request));
            let progress = StderrProgressSink::default();
            let report = wolf_rs::extract::extract_with_progress(
                &detected.data_dir,
                &config,
                Some(runtime.token.clone()),
                |msg| logger.warn(msg),
                |percent| progress.set(percent),
            )?;
            result["artifacts"] = json!([&report["extractDir"], &report["manifestPath"]]
                .into_iter()
                .filter_map(Value::as_str)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>());
            result["stats"] = json!({"entries":report["extractedEntries"]});
        }
        "tyrano" => {
            runtime.throw_if_aborted(Some("extract-tyrano"))?;
            let report = tyrano_validation_rs::extract(&tyrano_project_root(detected), force)?;
            result["artifacts"] = json!([report["extractDir"], report["manifestPath"]]);
            result["stats"] =
                json!({"files":report["extractedFiles"],"entries":report["extractedEntries"]});
        }
        "gdevelop" => {
            runtime.throw_if_aborted(Some("extract-gdevelop"))?;
            let report = gdevelop_rs::service::extract(
                &gdevelop_project_root(detected),
                force,
                enabled(request, "experimentalGdevelopCodeStrings"),
            )?;
            result["artifacts"] = json!([report["extractDir"], report["manifestPath"]]);
            result["stats"] = gdevelop_stats(&report);
        }
        _ => return Err(unsupported(detected)),
    }
    Ok(())
}

fn unsupported(detected: &Detected) -> OperationError {
    OperationError::new(
        err::NOT_IMPLEMENTED,
        format!(
            "현재 엔진 프로파일은 진단만 지원합니다: {}",
            detected.format
        ),
        Some(json!({"format":detected.format})),
    )
}

pub fn handle(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> Result<(), OperationError> {
    if enabled(request, "translationPack") {
        extract_translation_pack(request, detected, result, runtime)?;
    } else {
        match detected.format.as_str() {
            "rpgmv" | "rpgmz" | "wolf" | "tyrano" | "gdevelop" => (),
            "nwjs" => return Err(unsupported(detected)),
            format => {
                return Err(OperationError::new(
                    err::FORMAT_UNKNOWN,
                    format!("지원되는 엔진 프로파일을 찾을 수 없습니다: {format}"),
                    None,
                ))
            }
        }
        if let Some(info) = detected.container.as_ref().filter(|info| {
            matches!(
                info.container_type.as_str(),
                "electron-asar" | "nwjs-package"
            )
        }) {
            archive::extract(request, detected, info, result, runtime)?;
        } else {
            extract_loose(request, detected, result, runtime)?;
        }
    }
    result["ok"] = Value::Bool(true);
    Ok(())
}
