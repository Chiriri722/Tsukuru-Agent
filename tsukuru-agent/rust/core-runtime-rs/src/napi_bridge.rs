use crate::atomic::{
    atomic_write_files, make_staging_dir, replace_artifact_group, replace_dir, AtomicFileWrite,
};
use crate::electron_profile_probe::{
    build_electron_profile_bootstrap_source, create_isolated_profile, read_job_report,
    validate_launch_package_metadata, BootstrapConfig,
};
use crate::rpg_translation_pack::{
    read_rpg_translation_pack, rpg_pack_estimated_temp_bytes_from_sizes, rpg_pack_input_paths,
    sha256_file_stream, RpgPackFlags,
};
use crate::runtime_diagnostics::{
    append_bounded, calculate_asar_header_sha256, find_electron_executables,
    inspect_electron_fuses, inspect_electron_runtime, inspect_windows_asar_integrity,
    inspect_windows_signature, is_runtime_integrity_blocked, normalize_authenticode_status,
    ElectronFuseInspection, WindowsAsarIntegrityInspection,
};
use crate::workspace_transaction::{assert_replaceable_output, WorkspaceTransaction};
use core_policy_rs::types::OperationError;
use napi::bindgen_prelude::Buffer;
use napi_derive::napi;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn wrap_op<T: serde::Serialize>(res: Result<T, OperationError>) -> String {
    match res {
        Ok(value) => serde_json::to_string(&json!({ "ok": true, "value": value })).unwrap(),
        Err(err) => serde_json::to_string(&json!({ "ok": false, "error": err.to_json() })).unwrap(),
    }
}

fn wrap_str<T: serde::Serialize>(res: Result<T, String>) -> String {
    match res {
        Ok(value) => serde_json::to_string(&json!({ "ok": true, "value": value })).unwrap(),
        Err(msg) => serde_json::to_string(&json!({ "ok": false, "error": msg })).unwrap(),
    }
}

#[napi]
pub fn atomic_write_files_json(writes_json: String) -> String {
    let items: Vec<Value> = match serde_json::from_str(&writes_json) {
        Ok(v) => v,
        Err(e) => return wrap_str::<bool>(Err(format!("invalid atomic writes JSON: {e}"))),
    };
    let mut writes = Vec::with_capacity(items.len());
    for (idx, v) in items.into_iter().enumerate() {
        let Some(file_str) = v.get("file").and_then(Value::as_str) else {
            return wrap_str::<bool>(Err(format!("atomic write item {idx} missing string 'file'")));
        };
        let Some(data_str) = v.get("data").and_then(Value::as_str) else {
            return wrap_str::<bool>(Err(format!("atomic write item {idx} missing string 'data'")));
        };
        writes.push(AtomicFileWrite {
            file: PathBuf::from(file_str),
            data: data_str.as_bytes().to_vec(),
        });
    }
    wrap_str(atomic_write_files(&writes).map(|()| true))
}

#[napi]
pub fn replace_dir_json(staging_dir: String, target_dir: String) -> String {
    wrap_str(replace_dir(Path::new(&staging_dir), Path::new(&target_dir)).map(|()| true))
}

#[napi]
pub fn replace_artifact_group_json(
    staging_root: String,
    target_root: String,
    names_json: String,
) -> String {
    let names: Vec<String> = match serde_json::from_str(&names_json) {
        Ok(v) => v,
        Err(e) => return wrap_str::<bool>(Err(format!("invalid artifact names JSON: {e}"))),
    };
    wrap_str(
        replace_artifact_group(Path::new(&staging_root), Path::new(&target_root), &names)
            .map(|()| true),
    )
}

#[napi]
pub fn make_staging_dir_json(parent_dir: String, prefix: String) -> String {
    wrap_str(
        make_staging_dir(Path::new(&parent_dir), &prefix)
            .map(|p| p.to_string_lossy().into_owned()),
    )
}

#[napi]
pub fn assert_replaceable_output_json(output_path: String, force: bool) -> String {
    wrap_op(assert_replaceable_output(Path::new(&output_path), force).map(|()| true))
}

#[napi]
pub fn workspace_transaction_commit_sample_json(
    output_path: String,
    force: bool,
    file_name: String,
    file_content: String,
) -> String {
    let run = || -> Result<String, OperationError> {
        let mut tx = WorkspaceTransaction::new(Path::new(&output_path), force, None)?;
        std::fs::write(tx.staging_path.join(&file_name), file_content.as_bytes()).map_err(|e| {
            OperationError::new("E_INTERNAL", format!("staging write failed: {e}"), None)
        })?;
        tx.commit(Vec::new())?;
        Ok(tx.output_path.to_string_lossy().into_owned())
    };
    wrap_op(run())
}

#[napi]
pub fn find_electron_executables_json(root_path: String) -> String {
    serde_json::to_string(&find_electron_executables(Path::new(&root_path))).unwrap()
}

#[napi]
pub fn calculate_asar_header_sha256_json(archive_path: String) -> String {
    wrap_str(calculate_asar_header_sha256(Path::new(&archive_path)))
}

#[napi]
pub fn inspect_electron_fuses_json(executable_path: String) -> String {
    serde_json::to_string(&inspect_electron_fuses(Path::new(&executable_path))).unwrap()
}

#[napi]
pub fn inspect_windows_asar_integrity_json(
    executable_path: String,
    archive_path: String,
    archive_relative_path: String,
) -> String {
    serde_json::to_string(&inspect_windows_asar_integrity(
        Path::new(&executable_path),
        Path::new(&archive_path),
        &archive_relative_path,
    ))
    .unwrap()
}

#[napi]
pub fn normalize_authenticode_status_napi(status: String) -> String {
    normalize_authenticode_status(&status).to_string()
}

#[napi]
pub fn inspect_windows_signature_json(executable_path: String) -> String {
    serde_json::to_string(&inspect_windows_signature(Path::new(&executable_path))).unwrap()
}

#[napi]
pub fn inspect_electron_runtime_json(
    root_path: String,
    archive_path: String,
    archive_relative_path: String,
) -> String {
    serde_json::to_string(&inspect_electron_runtime(
        Path::new(&root_path),
        Path::new(&archive_path),
        &archive_relative_path,
    ))
    .unwrap()
}

#[napi]
pub fn is_runtime_integrity_blocked_napi(
    fuses_json: Option<String>,
    integrity_json: Option<String>,
) -> bool {
    let fuses: Option<ElectronFuseInspection> = fuses_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    let integrity: Option<WindowsAsarIntegrityInspection> = integrity_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    is_runtime_integrity_blocked(fuses.as_ref(), integrity.as_ref())
}

#[napi]
pub fn append_bounded_napi(current: String, chunk: Buffer, max_bytes: u32) -> String {
    append_bounded(&current, chunk.as_ref(), max_bytes as usize)
}

#[napi]
pub fn build_electron_profile_bootstrap_source_json(config_json: String) -> String {
    let config: BootstrapConfig = match serde_json::from_str(&config_json) {
        Ok(c) => c,
        Err(e) => return wrap_str::<String>(Err(e.to_string())),
    };
    wrap_str(Ok(build_electron_profile_bootstrap_source(&config)))
}

#[napi]
pub fn validate_launch_package_metadata_json(package_bytes: Buffer) -> String {
    wrap_str(
        validate_launch_package_metadata(package_bytes.as_ref())
            .map(|(meta, main)| json!({ "metadata": meta, "main": main })),
    )
}

#[napi]
pub fn create_isolated_profile_json(root: String) -> String {
    wrap_str(create_isolated_profile(Path::new(&root)))
}

#[napi]
pub fn read_job_report_json(report_path: String) -> String {
    wrap_str(read_job_report(Path::new(&report_path)))
}

#[napi]
pub fn sha256_file_stream_json(file_path: String) -> String {
    wrap_str(sha256_file_stream(Path::new(&file_path)))
}

#[napi]
pub fn read_rpg_translation_pack_json(root: String) -> String {
    wrap_op(read_rpg_translation_pack(Path::new(&root)))
}

#[napi]
pub fn rpg_pack_input_paths_json(
    container_type: String,
    engine_type: String,
    engine_root: String,
    entries_json: String,
    flags_json: String,
) -> String {
    let entries: Vec<String> = match serde_json::from_str(&entries_json) {
        Ok(v) => v,
        Err(e) => {
            return wrap_op::<Vec<String>>(Err(OperationError::new(
                "E_REQUEST_INVALID",
                format!("invalid entries JSON: {e}"),
                None,
            )));
        }
    };
    let flags: RpgPackFlags = match serde_json::from_str(&flags_json) {
        Ok(v) => v,
        Err(e) => {
            return wrap_op::<Vec<String>>(Err(OperationError::new(
                "E_REQUEST_INVALID",
                format!("invalid flags JSON: {e}"),
                None,
            )));
        }
    };
    wrap_op(rpg_pack_input_paths(
        &container_type,
        &engine_type,
        &engine_root,
        &entries,
        &flags,
    ))
}

#[napi]
pub fn rpg_pack_estimated_temp_bytes_napi(sizes: Vec<f64>) -> f64 {
    let u64s: Vec<u64> = sizes.into_iter().map(|v| v.max(0.0) as u64).collect();
    rpg_pack_estimated_temp_bytes_from_sizes(&u64s) as f64
}
