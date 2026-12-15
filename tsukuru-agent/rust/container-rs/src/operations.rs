use crate::archive_policy::{assert_outside_path, normalize_archive_entry};
use crate::asar::{
    assert_asar_extractable, copy_asar_external_resources, extract_asar, pack_asar,
};
use crate::directory::{assert_directory_extractable, extract_directory, pack_directory};
use crate::file_system_policy::{assert_no_symbolic_links, is_directory, prepare_empty_directory};
use crate::inspect::inspect_container;
use crate::nwjs::{assert_nw_extractable, extract_nw_filtered, pack_nw};
use crate::types::{ContainerInfo, ContainerLimits};
use core_policy_rs::path_safety::{find_linked_path_component, resolve_lexical};
use core_runtime_rs::atomic::remove_path_best_effort;
use std::fs;
use std::path::{Path, PathBuf};

fn assert_no_linked_path_components(candidate: &Path, label: &str) -> Result<(), String> {
    if let Some(linked) = find_linked_path_component(candidate).map_err(|e| e.to_string())? {
        return Err(format!(
            "{label} 경로에 심볼릭 링크/정션이 있습니다: {}",
            linked.display()
        ));
    }
    Ok(())
}

fn container_output_artifacts(info: &ContainerInfo, output: &Path) -> Vec<PathBuf> {
    if info.container_type == "electron-asar" {
        let mut unpacked = output.as_os_str().to_os_string();
        unpacked.push(".unpacked");
        vec![output.to_path_buf(), PathBuf::from(unpacked)]
    } else {
        vec![output.to_path_buf()]
    }
}

pub fn extract_container(info: &ContainerInfo, staging_dir: &Path) -> Result<(), String> {
    extract_with_nw_filter(info, staging_dir, &|_| true)
}

pub fn extract_with_nw_filter(
    info: &ContainerInfo,
    staging_dir: &Path,
    include: &dyn Fn(&str) -> bool,
) -> Result<(), String> {
    assert_outside_path(Path::new(&info.root_path), staging_dir, "staging")?;
    assert_no_linked_path_components(staging_dir, "staging")?;
    match info.container_type.as_str() {
        "electron-asar" => assert_asar_extractable(info)?,
        "nwjs-package" => assert_nw_extractable(info)?,
        "directory" => assert_directory_extractable(info)?,
        other => return Err(format!("지원하지 않는 컨테이너입니다: {other}")),
    }
    prepare_empty_directory(staging_dir)?;
    let res = match info.container_type.as_str() {
        "electron-asar" => extract_asar(info, staging_dir),
        "nwjs-package" => extract_nw_filtered(info, staging_dir, include),
        "directory" => extract_directory(info, staging_dir),
        other => Err(format!("지원하지 않는 컨테이너입니다: {other}")),
    };
    if let Err(err) = res {
        let _ = remove_path_best_effort(staging_dir, true);
        return Err(err);
    }
    Ok(())
}

pub fn pack_container(
    info: &ContainerInfo,
    staging_dir: &Path,
    output_path: &Path,
) -> Result<(), String> {
    if !is_directory(staging_dir) {
        return Err(format!(
            "staging 디렉터리가 없습니다: {}",
            staging_dir.display()
        ));
    }
    assert_no_linked_path_components(staging_dir, "staging")?;
    assert_no_symbolic_links(staging_dir)?;
    let output = resolve_lexical(output_path);
    assert_outside_path(staging_dir, &output, "output")?;
    assert_outside_path(Path::new(&info.root_path), &output, "output")?;
    assert_no_linked_path_components(&output, "output")?;
    if let Some(ref archive_str) = info.archive_path {
        if output == resolve_lexical(Path::new(archive_str)) {
            return Err("원본 archive에 직접 pack할 수 없습니다".to_string());
        }
    }
    let output_artifacts = container_output_artifacts(info, &output);
    for candidate in &output_artifacts {
        if fs::symlink_metadata(candidate).is_ok() {
            return Err(format!(
                "출력 파일/디렉터리가 이미 존재합니다: {}",
                candidate.display()
            ));
        }
    }
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let res = match info.container_type.as_str() {
        "electron-asar" => pack_asar(info, staging_dir, &output),
        "nwjs-package" => pack_nw(info, staging_dir, &output),
        "directory" => pack_directory(staging_dir, &output),
        other => Err(format!("지원하지 않는 컨테이너입니다: {other}")),
    };
    if let Err(err) = res {
        for candidate in &output_artifacts {
            let _ = remove_path_best_effort(candidate, true);
        }
        return Err(err);
    }
    Ok(())
}

pub fn copy_external_resources(info: &ContainerInfo, output_root: &Path) -> Result<(), String> {
    match info.container_type.as_str() {
        "electron-asar" => copy_asar_external_resources(info, output_root),
        "nwjs-package" | "directory" | "unknown" => Ok(()),
        other => Err(format!("지원하지 않는 컨테이너입니다: {other}")),
    }
}

pub fn verify_container_output(
    output_path: &Path,
    required_entries: &[String],
) -> Result<ContainerInfo, String> {
    let info = inspect_container(output_path, &ContainerLimits::default())?;
    let entries = info
        .archive
        .as_ref()
        .map(|a| &a.entries)
        .unwrap_or(&info.entries);
    let missing: Vec<String> = required_entries
        .iter()
        .map(|e| normalize_archive_entry(e))
        .filter(|e| !entries.contains(e))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "출력 컨테이너 필수 항목이 없습니다: {}",
            missing.join(", ")
        ));
    }
    Ok(info)
}
