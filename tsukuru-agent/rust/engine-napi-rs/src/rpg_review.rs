use crate::outcome;
use core_policy_rs::{
    js_json,
    types::{error_codes, OperationError},
};
use napi_derive::napi;
use rpgmv_rs::{recovery, review};
use serde_json::Value;
use std::path::Path;

fn input(source: &str) -> Result<Value, OperationError> {
    js_json::parse(source)
        .map_err(|err| OperationError::new(error_codes::REQUEST_INVALID, err.to_string(), None))
}

#[napi(js_name = "rpgReview")]
pub fn build_review(
    plan: String,
    manifest: String,
    translations: String,
    options: String,
) -> String {
    outcome((|| {
        review::build(
            &input(&plan)?,
            &input(&manifest)?,
            &input(&translations)?,
            &input(&options)?,
        )
    })())
}

#[napi(js_name = "rpgReviewWorkspace")]
pub fn review_workspace(data_dir: String, options: String) -> String {
    outcome(input(&options).and_then(|opts| review::workspace(Path::new(&data_dir), &opts)))
}

#[napi(js_name = "rpgRecover")]
pub fn recover_manifest(data_dir: String, main: String, options: String) -> String {
    outcome((|| {
        recovery::recover(Path::new(&data_dir), &input(&main)?, &input(&options)?)
    })())
}

#[napi(js_name = "rpgPublishReview")]
pub fn publish_review(data_dir: String, request: String, validation: String) -> String {
    outcome((|| {
        review::publish(
            Path::new(&data_dir),
            &input(&request)?,
            &input(&validation)?,
        )
    })())
}

#[napi(js_name = "rpgRecoverWorkspace")]
pub fn recover_workspace(data_dir: String, options: String) -> String {
    outcome(
        input(&options).and_then(|opts| recovery::recover_workspace(Path::new(&data_dir), &opts)),
    )
}
