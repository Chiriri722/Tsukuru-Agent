use crate::{
    apply, detect, entrypoint::error_result, extract, internal, patch, protected_paths, recover,
    verify, Detected,
};
use container_rs::inspect::inspect_container;
use core_policy_rs::{
    contracts::result_contract::finalize_agent_result,
    diagnostics::{
        assert_diagnostic_report_target, write_diagnostic_report, DiagnosticReportOptions,
    },
    path_safety::{relative_path_string, resolve_lexical},
    resource_policy::{
        inspect_resource_preflight_with_check, ResourceLimits, ResourcePreflightOptions,
        ResourcePreflightReport,
    },
    schema::{empty_result, validate_request, validate_resolved_request},
    types::{error_codes as code, OperationError, ProgressEvent},
};
use core_runtime_rs::{
    operation_runtime::OperationRuntime,
    sinks::{ProgressSink, StderrProgressSink},
};
use serde_json::{json, Value};
use std::{path::Path, sync::atomic::AtomicBool};

type Op<T> = Result<T, OperationError>;

fn attach_diagnostics(detected: &Detected, result: &mut Value) {
    let Some(container) = &detected.container else {
        return;
    };
    let engine = &container.engine;
    let path = container.archive_path.as_ref().map(|p| {
        relative_path_string(Path::new(&container.root_path), Path::new(p)).replace('\\', "/")
    });
    let mut info = json!({"type":container.container_type,"path":path,"root":engine.root,"confidence":engine.confidence});
    if let Some(archive) = &container.archive {
        info["integrity"] = json!(archive.integrity);
    }
    info["invalidEntryCount"] = json!(container
        .archive
        .as_ref()
        .map_or(0, |a| a.invalid_entry_count));
    result["container"] = info;
    result["engine"] = json!({"type":detected.format,"wrapper":engine.wrapper,"features":engine.features,"confidence":engine.confidence});
}

fn stage<T>(runtime: &OperationRuntime, name: &str, action: impl FnOnce() -> Op<T>) -> Op<T> {
    let progress = StderrProgressSink::default();
    let mut event = ProgressEvent {
        stage: name.to_owned(),
        completed: 0,
        total: 1,
        unit: "stage".into(),
        operation_id: runtime.operation_id.clone(),
    };
    progress.set_tag(name);
    progress.report(&event);
    let outcome = runtime.run_stage(name, action);
    event.completed = 1;
    progress.report(&event);
    outcome
}

fn preflight(
    request: &Value,
    detected: &Detected,
    runtime: &OperationRuntime,
    limits: &ResourceLimits,
) -> Op<ResourcePreflightReport> {
    let mut options = ResourcePreflightOptions::default();
    let operation = request["operation"].as_str().unwrap_or_default();
    if detected.translation_pack.is_some() && operation == "apply" {
        if let Some(source) = request["options"]["containerSourcePath"].as_str() {
            let container =
                inspect_container(Path::new(source), &Default::default()).map_err(internal)?;
            options
                .additional_input_paths
                .push(container.root_path.into());
        }
    }
    if operation == "extract" && request["options"]["translationPack"] == true {
        if let Some(container) = &detected.container {
            options.estimated_temp_bytes = Some(extract::estimated_temp_bytes(request, container)?);
        }
    }
    inspect_resource_preflight_with_check(
        Path::new(request["projectPath"].as_str().unwrap_or_default()),
        operation,
        limits,
        &options,
        || runtime.throw_if_aborted(Some("preflight")),
    )
}

fn dispatch(request: &Value, runtime: &OperationRuntime, result: &mut Value) -> Op<()> {
    let operation = request["operation"].as_str().unwrap_or_default();
    let options = &request["options"];
    let limits = options
        .get("resourceLimits")
        .map(|raw| serde_json::from_value::<ResourceLimits>(raw.clone()))
        .transpose()
        .map_err(internal)?
        .unwrap_or_default();
    let detected = stage(runtime, "detection", || {
        runtime.throw_if_aborted(Some("before-detection"))?;
        if let Some(path) = options["diagnosticReportPath"].as_str() {
            assert_diagnostic_report_target(
                Path::new(path),
                request["projectPath"].as_str().map(Path::new),
            )?;
        }
        let detected = detect::resolve(request, &limits)?;
        validate_resolved_request(request, &detected.format)?;
        if detected.translation_pack.is_some() && operation == "recover" {
            return Err(OperationError::new(
                code::NOT_IMPLEMENTED,
                "번역 작업팩의 원문/매핑 복구는 원본 게임에서 다시 추출하세요",
                None,
            ));
        }
        verify::assert_review_target(request, &detected.data_dir)?;
        result["format"] = json!(detected.format);
        attach_diagnostics(&detected, result);
        Ok(detected)
    })?;
    let resources = stage(runtime, "preflight", || {
        preflight(request, &detected, runtime, &limits)
    })?;
    let outcome = stage(runtime, operation, || {
        runtime.throw_if_aborted(Some("before-dispatch"))?;
        let handler = match operation {
            "verify" => verify::handle,
            "extract" => extract::handle,
            "apply" => apply::handle,
            "patch" => patch::handle,
            "recover" => recover::handle,
            _ => {
                return Err(OperationError::new(
                    code::REQUEST_INVALID,
                    format!("등록되지 않은 작업입니다: {operation}"),
                    None,
                ))
            }
        };
        handler(request, &detected, result, runtime)?;
        runtime.throw_if_aborted(Some("after-dispatch"))
    });
    result["stats"]["resources"] = json!(resources);
    outcome
}

fn remove_artifact(result: &mut Value, path: &Path) -> bool {
    let Some(items) = result["artifacts"].as_array_mut() else {
        return false;
    };
    let before = items.len();
    items.retain(|v| v.as_str().map(Path::new) != Some(path));
    before != items.len()
}

fn diagnostics(request: &Value, result: &mut Value, review: Option<&Path>) {
    let Some(path) = request["options"]["diagnosticReportPath"].as_str() else {
        return;
    };
    let target = resolve_lexical(Path::new(path));
    if review.is_some_and(|p| relative_path_string(&target, p).is_empty()) {
        return;
    }
    let options = DiagnosticReportOptions {
        forbidden_root: request["projectPath"].as_str().map(Into::into),
        protected_roots: protected_paths(request),
    };
    let mut public_request = request.clone();
    if public_request["options"].get("review").is_some() {
        public_request["options"]["review"] = json!("<omitted-private-review-configuration>");
    }
    if let Some(items) = result["artifacts"].as_array_mut() {
        items.push(json!(target))
    }
    let report = json!({"schemaVersion":1,"createdAt":chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis,true),"request":public_request,"result":result});
    if let Err(error) = write_diagnostic_report(&target, &report, &options) {
        remove_artifact(result, &target);
        if let Some(warnings) = result["warnings"].as_array_mut() {
            warnings.push(json!(format!(
                "진단 보고서를 작성하지 못했습니다: {}",
                error.message
            )));
        }
    }
}

fn failed(result: &mut Value, error: OperationError) {
    result["ok"] = json!(false);
    result["error"] = error.to_json();
}

pub fn execute(raw: &Value, interrupt: &'static AtomicBool) -> Value {
    let version = if raw["schemaVersion"] == 2 { 2 } else { 1 };
    let mut result = empty_result(version);
    let request = match validate_request(raw) {
        Ok(request) => request,
        Err(error) => {
            failed(&mut result, error);
            return finalize_agent_result(result, version).unwrap_or_else(error_result);
        }
    };
    let review = request["options"]["review"]["reportPath"]
        .as_str()
        .map(|path| resolve_lexical(Path::new(path)));
    let timeout = request["options"]["operationTimeoutMs"].as_i64();
    match OperationRuntime::with_interrupt(timeout, Some(interrupt)) {
        Ok(runtime) => {
            if let Err(error) = dispatch(&request, &runtime, &mut result) {
                if let Some(path) = review.as_ref().filter(|p| remove_artifact(&mut result, p)) {
                    let _ = std::fs::remove_file(path);
                    if let Some(stats) = result["stats"].as_object_mut() {
                        stats.shift_remove("review");
                    }
                }
                failed(&mut result, error);
            }
            if version == 2 {
                match runtime.telemetry() {
                    Ok(info) => result["stats"]["performance"] = json!(info),
                    Err(error) => failed(&mut result, error),
                }
            }
            runtime.dispose();
        }
        Err(error) => failed(&mut result, error),
    }
    diagnostics(&request, &mut result, review.as_deref());
    finalize_agent_result(result, version).unwrap_or_else(error_result)
}
