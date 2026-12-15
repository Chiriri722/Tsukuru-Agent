mod job;

use super::{archive, copy_tree, internal, warn, Op, OperationRuntime};
use container_rs::{
    asar::selected_files::SelectedFiles,
    operations::{extract_container, pack_container},
};
use core_policy_rs::{
    path_safety::{relative_path_string, resolve_contained_path_without_links},
    types::{error_codes as code, OperationError},
};
use core_runtime_rs::{
    electron_profile_probe::{
        build_electron_profile_bootstrap_source, create_isolated_profile,
        validate_launch_package_metadata, BootstrapConfig, IsolatedProfile,
    },
    runtime_diagnostics::{inspect_electron_fuses, ElectronRuntimeInspection},
};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;

fn file(root: &Path, relative: &str) -> Result<PathBuf, String> {
    resolve_contained_path_without_links(root, Some(relative))
        .ok()
        .filter(|p| p.is_file())
        .ok_or_else(|| "Launch probe file must be contained without links".into())
}
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::File::create_new(path)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|e| e.to_string())
}
fn prepare(
    archive: &Path,
    root: &Path,
    profile: &IsolatedProfile,
) -> Result<(PathBuf, String), String> {
    let info = archive::inspect(archive).map_err(|e| e.message)?;
    if info.container_type != "electron-asar"
        || !info
            .archive
            .as_ref()
            .is_some_and(|a| a.invalid_entry_count == 0 && a.unsafe_link_count == 0)
    {
        return Err("Launch profile isolation requires a valid link-free Electron ASAR".into());
    }
    let mut selected = SelectedFiles::open(&info)?;
    if selected.size("package.json")? > 64 * 1024 {
        return Err("Launch package metadata exceeds the supported size".into());
    }
    let mut bytes = Vec::new();
    selected.copy_to("package.json", &mut bytes)?;
    let (mut metadata, main) = validate_launch_package_metadata(&bytes)?;
    let staging = root.join("bootstrap-source");
    extract_container(&info, &staging)?;
    let entry = file(&staging, &main)?;
    if !main.to_ascii_lowercase().ends_with(".cjs") {
        for dir in entry
            .ancestors()
            .skip(1)
            .take_while(|p| p.starts_with(&staging))
        {
            let package = dir.join("package.json");
            if package.exists() {
                let v: Value =
                    serde_json::from_slice(&fs::read(package).map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?;
                if v["type"] == "module" {
                    return Err("ESM launch entry is unsupported".into());
                }
                break;
            }
        }
    }
    let token = Uuid::new_v4().to_string();
    let marker = Path::new(&profile.profile).join("bootstrap.json");
    let bootstrap = format!("tsukuru-probe-{token}.cjs");
    let cfg = BootstrapConfig {
        paths: profile.paths.clone(),
        profile: profile.profile.clone(),
        main,
        marker: marker.to_string_lossy().into_owned(),
        token: token.clone(),
    };
    write_new(
        &staging.join(&bootstrap),
        build_electron_profile_bootstrap_source(&cfg).as_bytes(),
    )?;
    metadata["main"] = json!(bootstrap);
    fs::write(
        staging.join("package.json"),
        core_policy_rs::js_json::stringify(&metadata),
    )
    .map_err(|e| e.to_string())?;
    let generated = root.join("instrumented/app.asar");
    pack_container(&info, &staging, &generated)?;
    fs::copy(&generated, archive).map_err(|e| e.to_string())?;
    let unpacked = |p: &Path| {
        let mut name = p.as_os_str().to_owned();
        name.push(".unpacked");
        PathBuf::from(name)
    };
    if let Some(a) = info.archive {
        for rel in a.unpacked_entries {
            fs::copy(
                file(&unpacked(&generated), &rel)?,
                file(&unpacked(archive), &rel)?,
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok((marker, token))
}
fn read_marker(file: &Path, token: &str) -> bool {
    fs::symlink_metadata(file).is_ok_and(|m| {
        m.is_file() && !core_policy_rs::path_safety::is_symlink_or_reparse(&m) && m.len() < 256
    }) && fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|m| m["token"] == token)
}

pub(super) fn run(
    request: &Value,
    diag: &mut ElectronRuntimeInspection,
    staged: &Path,
    archive: &Path,
    rt: &OperationRuntime,
    result: &mut Value,
) -> Op<()> {
    let exe = diag.executable.as_deref().ok_or_else(|| {
        OperationError::new(
            code::LAUNCH_PROBE_FAILED,
            "실행 프로브에 사용할 Electron 실행 파일을 찾지 못했습니다",
            Some(json!(diag)),
        )
    })?;
    let root = tempfile::Builder::new()
        .prefix("tsukuru-agent-launch-")
        .tempdir()
        .map_err(internal)?;
    let payload = root.path().join("payload");
    copy_tree(staged, &payload, &[])?;
    let exe = file(&payload, &relative_path_string(staged, Path::new(exe))).map_err(internal)?;
    let archive = file(&payload, &relative_path_string(staged, archive)).map_err(internal)?;
    let timeout = request["options"]["launchTimeoutMs"]
        .as_u64()
        .unwrap_or(3000);
    let started = Instant::now();
    let mut report = json!({"status":"failed","executable":exe,"timeoutMs":timeout,"elapsedMs":0,"exitCode":null,"signal":null,"timedOut":false,"terminatedByProbe":false,"stdout":"","stderr":"",
        "isolation":{"strategy":"electron-bootstrap-v1","verified":false,"processTreeTerminated":true,"cleanup":"retained"}});
    let mut safe_to_clean = true;
    let execution = (|| -> Result<(), String> {
        if !cfg!(windows) {
            return Err("Profile-isolated launch requires Windows 10 or later".into());
        }
        if rt.token.is_aborted() {
            return Err("Launch probe cancelled before preparation".into());
        }
        let fuses = inspect_electron_fuses(&exe);
        if fuses.status != "detected" || fuses.embedded_asar_integrity_validation != "disabled" {
            return Err("Profile isolation requires a recognized Electron runtime with embedded ASAR integrity disabled; protected/unknown wrappers cannot be probed".into());
        }
        let profile = create_isolated_profile(root.path())?;
        let (marker, token) = prepare(&archive, root.path(), &profile)?;
        if rt.token.is_aborted() {
            return Err("Launch probe cancelled before execution".into());
        }
        job::run(
            &exe,
            root.path(),
            &profile,
            rt,
            &mut report,
            &mut safe_to_clean,
        )?;
        report["isolation"]["verified"] = read_marker(&marker, &token).into();
        if report["isolation"]["verified"] != true || !safe_to_clean {
            report["status"] = "failed".into();
            if !report["error"].is_string() {
                report["error"] =
                    "Launch probe did not confirm profile isolation and process-tree termination"
                        .into();
            }
        }
        Ok(())
    })();
    if let Err(error) = execution {
        report["status"] = "failed".into();
        report["error"] = error.into();
    }
    report["isolation"]["processTreeTerminated"] = safe_to_clean.into();
    let root_path = root.path().to_owned();
    if safe_to_clean {
        match root.close() {
            Ok(()) => report["isolation"]["cleanup"] = "removed".into(),
            Err(e) => {
                report["status"] = "failed".into();
                report["error"] = format!("Launch probe cleanup failed: {e}").into();
            }
        }
    } else {
        let _retained = root.keep();
    }
    if report["isolation"]["cleanup"] != "removed" {
        warn(
            result,
            format!(
                "실행 프로브의 종료 또는 정리를 확인하지 못해 임시 경로를 보존했습니다: {}",
                root_path.display()
            ),
        );
    }
    report["elapsedMs"] = json!(started.elapsed().as_millis() as u64);
    if matches!(report["status"].as_str(), Some("failed" | "exited-error")) {
        return Err(OperationError::new(
            code::LAUNCH_PROBE_FAILED,
            "재포장 게임의 실행 프로브가 실패했습니다",
            Some(report),
        ));
    }
    diag.launch_probe = Some(report);
    Ok(())
}
