use crate::archive_policy::{
    archive_entry_collision_key, assert_safe_archive_entries, is_unsafe_archive_entry,
    normalize_archive_entry,
};
use crate::engine_detection::{detect_container_engine, find_nested_engine_root};
use crate::inspect::inspect_container;
use crate::nwjs_appended_zip::inspect_nw_appended_zip;
use crate::operations::{
    copy_external_resources, extract_container, pack_container, verify_container_output,
};
use crate::provenance::{
    create_container_provenance, read_container_provenance, write_container_provenance,
    ContainerProvenance,
};
use crate::types::{ContainerInfo, ContainerLimits};
use core_policy_rs::types::OperationError;
use napi_derive::napi;
use serde_json::json;
use std::path::Path;

fn wrap_str<T: serde::Serialize>(res: Result<T, String>) -> String {
    match res {
        Ok(value) => serde_json::to_string(&json!({ "ok": true, "value": value })).unwrap(),
        Err(msg) => serde_json::to_string(&json!({ "ok": false, "error": msg })).unwrap(),
    }
}

fn wrap_op<T: serde::Serialize>(res: Result<T, OperationError>) -> String {
    match res {
        Ok(value) => serde_json::to_string(&json!({ "ok": true, "value": value })).unwrap(),
        Err(err) => serde_json::to_string(&json!({ "ok": false, "error": err.to_json() })).unwrap(),
    }
}

#[napi]
pub fn normalize_archive_entry_napi(value: String) -> String {
    normalize_archive_entry(&value)
}

#[napi]
pub fn archive_entry_collision_key_napi(value: String) -> String {
    archive_entry_collision_key(&value)
}

#[napi]
pub fn is_unsafe_archive_entry_napi(value: String) -> bool {
    is_unsafe_archive_entry(&value)
}

#[napi]
pub fn assert_safe_archive_entries_json(entries_json: String) -> String {
    let entries: Vec<String> = match serde_json::from_str(&entries_json) {
        Ok(v) => v,
        Err(e) => return wrap_str::<bool>(Err(e.to_string())),
    };
    wrap_str(assert_safe_archive_entries(&entries).map(|()| true))
}

#[napi]
pub fn find_nested_engine_root_json(entries_json: String) -> String {
    let entries: Vec<String> = serde_json::from_str(&entries_json).unwrap_or_default();
    find_nested_engine_root(&entries)
}

#[napi]
pub fn detect_container_engine_json(entries_json: String, root: String) -> String {
    let entries: Vec<String> = serde_json::from_str(&entries_json).unwrap_or_default();
    serde_json::to_string(&detect_container_engine(&entries, &root)).unwrap()
}

#[napi]
pub fn inspect_nw_appended_zip_json(file_path: String) -> String {
    serde_json::to_string(&inspect_nw_appended_zip(Path::new(&file_path))).unwrap()
}

#[napi]
pub fn inspect_container_json(project_path: String, limits_json: Option<String>) -> String {
    let limits: ContainerLimits = match limits_json {
        Some(raw) if !raw.trim().is_empty() => match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => return wrap_str::<ContainerInfo>(Err(e.to_string())),
        },
        _ => ContainerLimits::default(),
    };
    wrap_str(inspect_container(Path::new(&project_path), &limits))
}

#[napi]
pub fn extract_container_json(info_json: String, staging_dir: String) -> String {
    let info: ContainerInfo = match serde_json::from_str(&info_json) {
        Ok(v) => v,
        Err(e) => return wrap_str::<bool>(Err(e.to_string())),
    };
    wrap_str(extract_container(&info, Path::new(&staging_dir)).map(|()| true))
}

#[napi]
pub fn pack_container_json(info_json: String, staging_dir: String, output_path: String) -> String {
    let info: ContainerInfo = match serde_json::from_str(&info_json) {
        Ok(v) => v,
        Err(e) => return wrap_str::<bool>(Err(e.to_string())),
    };
    wrap_str(pack_container(&info, Path::new(&staging_dir), Path::new(&output_path)).map(|()| true))
}

#[napi]
pub fn copy_external_resources_json(info_json: String, output_root: String) -> String {
    let info: ContainerInfo = match serde_json::from_str(&info_json) {
        Ok(v) => v,
        Err(e) => return wrap_str::<bool>(Err(e.to_string())),
    };
    wrap_str(copy_external_resources(&info, Path::new(&output_root)).map(|()| true))
}

#[napi]
pub fn verify_container_output_json(
    output_path: String,
    required_entries_json: Option<String>,
) -> String {
    let required: Vec<String> = match required_entries_json {
        Some(raw) if !raw.trim().is_empty() => match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => return wrap_str::<ContainerInfo>(Err(e.to_string())),
        },
        _ => Vec::new(),
    };
    wrap_str(verify_container_output(Path::new(&output_path), &required))
}

#[napi]
pub fn create_container_provenance_json(info_json: String, extracted_root: String) -> String {
    let info: ContainerInfo = match serde_json::from_str(&info_json) {
        Ok(v) => v,
        Err(e) => {
            return wrap_op::<ContainerProvenance>(Err(OperationError::new(
                "E_CONTAINER_PROVENANCE_INVALID",
                e.to_string(),
                None,
            )));
        }
    };
    wrap_op(create_container_provenance(&info, Path::new(&extracted_root)))
}

#[napi]
pub fn write_container_provenance_json(root: String, provenance_json: String) -> String {
    let provenance: ContainerProvenance = match serde_json::from_str(&provenance_json) {
        Ok(v) => v,
        Err(e) => {
            return wrap_op::<String>(Err(OperationError::new(
                "E_CONTAINER_PROVENANCE_INVALID",
                e.to_string(),
                None,
            )));
        }
    };
    wrap_op(write_container_provenance(Path::new(&root), &provenance))
}

#[napi]
pub fn read_container_provenance_json(root: String) -> String {
    wrap_op(read_container_provenance(Path::new(&root)))
}
