use crate::outcome;
use core_policy_rs::types::{error_codes, OperationError};
use core_runtime_rs::operation_runtime::CancellationToken;
use napi::{Env, JsFunction};
use napi_derive::napi;
use rpgmv_rs::{apply, extract, validation, Observer, Progress};
use serde_json::Value;
use std::path::Path;

fn input(text: &str) -> Result<Value, OperationError> {
    core_policy_rs::js_json::parse(text)
        .map_err(|err| OperationError::new(error_codes::REQUEST_INVALID, err.to_string(), None))
}

type Operation = fn(&Value, &CancellationToken, &Observer<'_>) -> Result<Value, OperationError>;

fn run_operation(
    env: Env,
    options: &str,
    callback: Option<JsFunction>,
    operation: Operation,
) -> String {
    let token = CancellationToken::new();
    let observer = |event: Progress<'_>| {
        let Some(callback) = &callback else { return };
        let (kind, payload) = match event {
            Progress::Percent(value) => ("percent", Value::from(value)),
            Progress::Tag(text) => ("tag", Value::from(text)),
            Progress::Warning(text) => ("warning", Value::from(text)),
        };
        let notify = || -> napi::Result<bool> {
            let args = [
                env.create_string(kind)?.into_unknown(),
                env.to_js_value(&payload)?,
            ];
            callback.call(None, &args)?.coerce_to_bool()?.get_value()
        };
        match notify() {
            Ok(true) => token.cancel(None),
            Err(error) => token.cancel(Some(error.to_string())),
            Ok(false) => {}
        }
    };
    outcome(input(options).and_then(|value| operation(&value, &token, &observer)))
}

#[napi(js_name = "rpgExtract")]
pub fn extract_workspace(env: Env, options: String, callback: Option<JsFunction>) -> String {
    run_operation(env, &options, callback, extract::extract_with_context)
}

#[napi(js_name = "rpgApply")]
pub fn apply_workspace(env: Env, options: String, callback: Option<JsFunction>) -> String {
    run_operation(env, &options, callback, apply::apply_with_context)
}

#[napi(js_name = "rpgInspect")]
pub fn inspect(root: String, manifest: String) -> String {
    outcome(
        input(&manifest)
            .and_then(|manifest| validation::inspect_project(Path::new(&root), &manifest)),
    )
}

#[napi(js_name = "rpgAssertPluginSourceMatchesBackup")]
pub fn check_plugin(root: String) -> String {
    outcome(validation::assert_plugin_source_matches_backup(Path::new(&root)).map(Value::from))
}

#[napi(js_name = "rpgParseMessageCsv")]
pub fn parse_message_csv(source: String, strict: bool) -> String {
    outcome(apply::parse_rpg_message_csv(&source, strict).map(Value::Object))
}

#[napi(js_name = "rpgReadDataPath")]
pub fn read_data_path(target: String, data_path: String) -> String {
    outcome(
        input(&target).and_then(|value| apply::read_data_path(&value, &data_path).map(Value::from)),
    )
}
