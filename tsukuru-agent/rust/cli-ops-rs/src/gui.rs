//! Private Electron worker protocol. The public CLI never dispatches here.
#[cfg(test)]
mod tests;
mod version;

use core_policy_rs::{
    diagnostics::ProtectedPath,
    path_safety::find_linked_path_component,
    types::{error_codes, OperationError, ProgressEvent},
};
use core_runtime_rs::{
    operation_runtime::OperationRuntime,
    sinks::{Logger, ProgressSink, StderrLogger, StderrProgressSink},
};
use serde_json::{json, Value};
use std::{path::Path, sync::atomic::AtomicBool};

type Result<T> = std::result::Result<T, OperationError>;

fn invalid(message: &str) -> OperationError {
    OperationError::new(error_codes::REQUEST_INVALID, message, None)
}

fn folder<'a>(payload: &'a Value, key: &str) -> Result<&'a Path> {
    let path = payload[key]
        .as_str()
        .map(Path::new)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| invalid("GUI 작업에는 절대 경로가 필요합니다"))?;
    if find_linked_path_component(path)
        .map_err(crate::internal)?
        .is_some()
    {
        return Err(OperationError::new(
            error_codes::MAPPING_CORRUPT,
            "GUI 작업 경로에 심볼릭 링크/정션이 있습니다",
            None,
        ));
    }
    Ok(path)
}

fn rpg(
    request: &Value,
    extract: bool,
    runtime: &OperationRuntime,
    progress: &dyn ProgressSink,
    logger: &dyn Logger,
) -> Result<Value> {
    let mut options = request["payload"].clone();
    folder(&options, "dir")?;
    if options.get("outputDir").is_some() {
        return Err(invalid("GUI 작업에서는 출력 폴더를 재지정할 수 없습니다"));
    }
    options["settings"] = request["settings"].clone();
    let observer = |event: rpgmv_rs::Progress<'_>| match event {
        rpgmv_rs::Progress::Percent(value) => progress.set(value),
        rpgmv_rs::Progress::Tag(tag) => progress.set_tag(tag),
        rpgmv_rs::Progress::Warning(message) => logger.warn(message),
    };
    if extract {
        rpgmv_rs::extract::extract_with_context(&options, &runtime.token, &observer)
    } else {
        rpgmv_rs::apply::apply_with_context(&options, &runtime.token, &observer)
    }
}

fn wolf(
    request: &Value,
    extract: bool,
    runtime: &OperationRuntime,
    progress: &dyn ProgressSink,
    logger: &dyn Logger,
) -> Result<Value> {
    let payload = &request["payload"];
    let dir = folder(payload, "folder")?;
    let options: wolf_rs::extract::Options = serde_json::from_value(payload["config"].clone())
        .map_err(|_| invalid("Wolf 작업 설정이 올바르지 않습니다"))?;
    if extract {
        return wolf_rs::extract::extract_with_archive_handling(
            dir,
            &options,
            Some(runtime.token.clone()),
            wolf_rs::extract::ArchiveHandling::Electron {
                decrypted: request["wolfDecryptSucceeded"] == true,
            },
            |message| logger.warn(message),
            |percent| progress.set(percent),
        );
    }
    if !dir.is_dir() {
        return Err(OperationError::new(
            error_codes::PATH_NOT_FOUND,
            "지정된 디렉토리가 없습니다",
            Some(json!({"dir":dir})),
        ));
    }
    if dir.file_stem().is_none_or(|name| name != "data") && !options.force {
        return Err(OperationError::new(
            error_codes::FORMAT_MISMATCH,
            "data 폼더가 아닙니다",
            Some(json!({"dir":dir})),
        ));
    }
    let result = wolf_rs::apply::apply_legacy_gui(dir, &runtime.token, &|pct| progress.set(pct))?;
    for skipped in result.skipped {
        logger.warn(&format!(
            "wolf apply skipped: {} - {}",
            skipped.source_file, skipped.reason
        ));
    }
    Ok(json!({"folder":dir,"extractedEntries":0,"appliedEntries":result.applied}))
}

pub fn execute(request: &Value, interrupt: &'static AtomicBool) -> Result<Value> {
    let operation = request["operation"].as_str().unwrap_or_default();
    let payload = &request["payload"];
    if operation == "workspace" {
        if !matches!(
            payload["operation"].as_str(),
            Some("extract" | "patch" | "verify" | "apply")
        ) {
            return Err(invalid("지원하지 않는 작업 폴더 명령입니다"));
        }
        return Ok(crate::execute(payload, interrupt));
    }
    let runtime = OperationRuntime::with_interrupt(None, Some(interrupt))?;
    runtime.throw_if_aborted(Some("gui-start"))?;
    let progress = StderrProgressSink::default();
    let mut paths = crate::protected_paths(&json!({
        "projectPath":payload.get("dir").or_else(|| payload.get("folder")),
    }));
    if let Some(path) = request["oPath"].as_str().filter(|s| !s.is_empty()) {
        paths.push(ProtectedPath {
            path: path.into(),
            label: "runtime".into(),
        });
    }
    let logger = StderrLogger::new(false, paths);
    let mut event = ProgressEvent {
        stage: operation.into(),
        completed: 0,
        total: 1,
        unit: "stage".into(),
        operation_id: runtime.operation_id.clone(),
    };
    progress.report(&event);
    let result = match operation {
        "rpg-extract" | "rpg-apply" => rpg(
            request,
            operation == "rpg-extract",
            &runtime,
            &progress,
            &logger,
        ),
        "wolf-extract" | "wolf-apply" => wolf(
            request,
            operation == "wolf-extract",
            &runtime,
            &progress,
            &logger,
        ),
        "version-port" => version::execute(payload, &runtime, &progress),
        _ => Err(invalid("지원하지 않는 GUI 작업입니다")),
    }?;
    progress.set(100.0);
    event.completed = 1;
    progress.report(&event);
    Ok(result)
}
