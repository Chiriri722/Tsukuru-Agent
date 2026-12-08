use crate::outcome;
use napi_derive::napi;
use std::path::Path;
use tyrano_validation_rs::{apply_to_copy, extract, inspect_project, verify_workspace};

#[napi]
pub fn tyrano_inspect(project_root: String) -> String {
    outcome(inspect_project(Path::new(&project_root)))
}

#[napi]
pub fn tyrano_extract(project_root: String, force: bool) -> String {
    outcome(extract(Path::new(&project_root), force))
}

#[napi]
pub fn tyrano_apply(project_root: String, output_root: String, force: bool) -> String {
    outcome(apply_to_copy(
        Path::new(&project_root),
        Path::new(&output_root),
        force,
    ))
}

#[napi]
pub fn tyrano_verify(project_root: String) -> String {
    outcome(verify_workspace(Path::new(&project_root)))
}
