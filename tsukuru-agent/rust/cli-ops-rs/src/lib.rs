//! Native CLI operations for Tsukuru Agent.
pub mod detect;
pub mod entrypoint;
pub mod paths;
mod run;
pub use run::execute;
pub mod apply;
pub mod extract;
pub mod gui;
pub mod pack;
pub mod patch;
pub mod recover;
pub mod verify;
use container_rs::types::ContainerInfo;
use core_policy_rs::translation_lint::{translation_quality_summary, TranslationQualityReport};
use core_policy_rs::types::{error_codes, warning_codes, OperationError};
use core_runtime_rs::rpg_translation_pack::RpgTranslationPack;
use core_runtime_rs::sinks::{Logger, ProgressSink, StderrLogger, StderrProgressSink};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detected {
    pub format: String,
    pub data_dir: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container: Option<ContainerInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translation_pack: Option<RpgTranslationPack>,
}

pub fn internal(message: impl ToString) -> OperationError {
    OperationError::new(error_codes::INTERNAL, message.to_string(), None)
}

pub fn attach_translation_quality(result: &mut Value, quality: &Value) {
    if quality.is_null() {
        return;
    }
    result["translationQuality"] = quality.clone();
    let Ok(report) = serde_json::from_value::<TranslationQualityReport>(quality.clone()) else {
        return;
    };
    if let Some(message) = translation_quality_summary(&report) {
        if let Some(warnings) = result["warnings"].as_array_mut() {
            warnings.push(json!(message));
        }
        if let Some(details) = result
            .get_mut("warningDetails")
            .and_then(Value::as_array_mut)
        {
            details.push(json!({"code":warning_codes::TRANSLATION_REVIEW,"message":message,
              "details":{"language":report.language,"context":report.context,"issueCount":report.issue_count}}));
        }
    }
}

pub fn protected_paths(request: &Value) -> Vec<core_policy_rs::diagnostics::ProtectedPath> {
    let temp = std::env::temp_dir();
    [
        (request["projectPath"].as_str(), "project"),
        (request["outputPath"].as_str(), "output"),
        (
            request["options"]["review"]["reportPath"].as_str(),
            "review",
        ),
        (
            request["options"]["diagnosticReportPath"].as_str(),
            "diagnostics",
        ),
        (temp.to_str(), "temp"),
    ]
    .into_iter()
    .filter_map(|(value, label)| {
        Some(core_policy_rs::diagnostics::ProtectedPath {
            path: value?.to_string(),
            label: label.to_string(),
        })
    })
    .collect()
}

pub fn rpg_progress(request: &Value) -> impl Fn(rpgmv_rs::Progress<'_>) + '_ {
    let sink = StderrProgressSink::default();
    let logger = StderrLogger::new(false, protected_paths(request));
    move |event| match event {
        rpgmv_rs::Progress::Percent(value) => sink.set(value),
        rpgmv_rs::Progress::Tag(tag) => sink.set_tag(tag),
        rpgmv_rs::Progress::Warning(message) => logger.warn(message),
    }
}
