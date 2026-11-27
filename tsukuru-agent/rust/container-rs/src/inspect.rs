use crate::asar::inspect_asar;
use crate::directory::inspect_directory;
use crate::engine_detection::{detect_container_engine, find_nested_engine_root};
use crate::file_system_policy::{is_directory, is_file, walk_container_files};
use crate::nwjs::inspect_nw;
use crate::nwjs_appended_zip::inspect_nw_appended_zip;
use crate::types::{unknown_container_info, ContainerInfo, ContainerLimits, DEFAULT_MAX_FILES};
use core_policy_rs::path_safety::{find_linked_path_component, resolve_lexical};
use std::fs;
use std::path::{Path, PathBuf};

fn container_root_for_archive(archive_path: &Path) -> PathBuf {
    let parent = archive_path.parent().unwrap_or_else(|| Path::new("."));
    let is_resources = parent
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("resources"));
    if is_resources {
        parent.parent().unwrap_or(parent).to_path_buf()
    } else {
        parent.to_path_buf()
    }
}

fn lower_ext(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|s| format!(".{}", s.to_ascii_lowercase()))
        .unwrap_or_default()
}

fn lower_name(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn inspect_container(project_path: &Path, limits: &ContainerLimits) -> Result<ContainerInfo, String> {
    let resolved = resolve_lexical(project_path);
    if let Some(linked) = find_linked_path_component(&resolved).map_err(|e| e.to_string())? {
        return Err(format!(
            "컨테이너 경로에 심볼릭 링크/정션이 있습니다: {}",
            linked.display()
        ));
    }

    if is_file(&resolved) {
        let ext = lower_ext(&resolved);
        let name = lower_name(&resolved);
        if ext == ".asar" || name == "app.asar" {
            return inspect_asar(&resolved, &container_root_for_archive(&resolved), limits);
        }
        if ext == ".nw" || name == "package.nw" {
            return inspect_nw(&resolved, &container_root_for_archive(&resolved), limits);
        }
        if ext == ".exe" && inspect_nw_appended_zip(&resolved).is_some() {
            let root = resolved.parent().unwrap_or_else(|| Path::new("."));
            return inspect_nw(&resolved, root, limits);
        }
        let parent = resolved
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_string_lossy()
            .into_owned();
        return Ok(unknown_container_info(&parent));
    }

    if !is_directory(&resolved) {
        return Err(format!("경로가 없습니다: {}", resolved.display()));
    }

    if lower_name(&resolved) == "package.nw" {
        return inspect_nw(&resolved, &container_root_for_archive(&resolved), limits);
    }

    for candidate in [
        resolved.join("resources").join("app.asar"),
        resolved.join("app.asar"),
    ] {
        if is_file(&candidate) {
            return inspect_asar(&candidate, &resolved, limits);
        }
    }

    for candidate in [
        resolved.join("package.nw"),
        resolved.join("resources").join("package.nw"),
    ] {
        if is_file(&candidate) || is_directory(&candidate) {
            return match inspect_nw(&candidate, &resolved, limits) {
                Ok(info) => Ok(info),
                Err(_) => {
                    let entries = walk_container_files(
                        &resolved,
                        limits.max_files.unwrap_or(DEFAULT_MAX_FILES),
                    )?;
                    let root = find_nested_engine_root(&entries);
                    let mut engine = detect_container_engine(&entries, &root);
                    engine.wrapper = Some("nwjs".to_string());
                    engine.features.push("nwjs-package-unreadable".to_string());
                    let pkg_str = candidate.to_string_lossy().into_owned();
                    Ok(ContainerInfo {
                        container_type: "nwjs-package".to_string(),
                        root_path: resolved.to_string_lossy().into_owned(),
                        archive_path: Some(pkg_str.clone()),
                        unpacked_path: None,
                        package_path: Some(pkg_str),
                        archive: None,
                        engine,
                        entries,
                    })
                }
            };
        }
    }

    let mut exe_candidates: Vec<(String, PathBuf)> = Vec::new();
    for entry in fs::read_dir(&resolved).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if is_file(&path) && lower_ext(&path) == ".exe" {
            let name = entry.file_name().to_string_lossy().into_owned();
            exe_candidates.push((name, path));
        }
    }
    exe_candidates.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));

    let mut appended_candidates: Vec<ContainerInfo> = Vec::new();
    for (_, candidate) in exe_candidates {
        if inspect_nw_appended_zip(&candidate).is_none() {
            continue;
        }
        if let Ok(info) = inspect_nw(&candidate, &resolved, limits) {
            if info
                .archive
                .as_ref()
                .is_some_and(|a| a.entries.iter().any(|e| e.eq_ignore_ascii_case("package.json")))
            {
                appended_candidates.push(info);
            }
        }
    }

    if appended_candidates.len() == 1 {
        return Ok(appended_candidates.remove(0));
    }
    if appended_candidates.len() > 1 {
        let entries = walk_container_files(
            &resolved,
            limits.max_files.unwrap_or(DEFAULT_MAX_FILES),
        )?;
        let root = find_nested_engine_root(&entries);
        let mut engine = detect_container_engine(&entries, &root);
        engine.wrapper = Some("nwjs".to_string());
        engine
            .features
            .push("nwjs-appended-zip-ambiguous".to_string());
        return Ok(ContainerInfo {
            container_type: "nwjs-package".to_string(),
            root_path: resolved.to_string_lossy().into_owned(),
            archive_path: None,
            unpacked_path: None,
            package_path: None,
            archive: None,
            engine,
            entries,
        });
    }

    inspect_directory(&resolved, limits)
}
