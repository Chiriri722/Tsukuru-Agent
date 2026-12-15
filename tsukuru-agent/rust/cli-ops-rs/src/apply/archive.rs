use super::{internal, Op};
use container_rs::{
    archive_policy::normalize_archive_entry,
    asar::{assert_asar_extractable, selected_files::SelectedFiles},
    inspect::inspect_container,
    operations::{extract_with_nw_filter, verify_container_output},
    provenance::ContainerProvenance,
    types::{ArchiveInspection, ContainerInfo, ContainerLimits},
};
use core_policy_rs::{
    path_safety::{
        find_linked_path_component, is_symlink_or_reparse, relative_path_string,
        resolve_contained_path_without_links,
    },
    types::{error_codes as code, OperationError},
};
use core_runtime_rs::rpg_translation_pack::sha256_file_stream;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};
use tyrano_validation_rs::shared::{
    diff_file_maps, matches_protected_path, snapshot_directory, FileDiff, FileMapEntry,
    ProtectedProfile,
};

pub(super) fn source<'a>(request: &'a Value, name: &str) -> Op<&'a str> {
    request["options"]["containerSourcePath"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            OperationError::new(
                code::REQUEST_INVALID,
                format!("{name} apply에는 options.containerSourcePath 원본 경로가 필요합니다"),
                None,
            )
        })
}
pub(super) fn inspect(path: &Path) -> Op<ContainerInfo> {
    inspect_container(path, &ContainerLimits::default()).map_err(internal)
}
pub(super) fn archive(info: &ContainerInfo) -> Op<&ArchiveInspection> {
    info.archive
        .as_ref()
        .ok_or_else(|| internal("missing archive inspection"))
}
pub(super) fn archive_path(info: &ContainerInfo) -> Op<&Path> {
    info.archive_path
        .as_deref()
        .map(Path::new)
        .ok_or_else(|| internal("missing archive path"))
}
pub(super) fn relative(info: &ContainerInfo) -> Op<String> {
    Ok(normalize_archive_entry(&relative_path_string(
        Path::new(&info.root_path),
        archive_path(info)?,
    )))
}
fn same_paths(a: &[String], b: &[String]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let sorted = |list: &[String]| {
        let mut paths: Vec<_> = list.iter().map(|s| normalize_archive_entry(s)).collect();
        paths.sort_unstable();
        paths
    };
    sorted(a) == sorted(b)
}

pub(super) fn validate_source(info: &ContainerInfo, prov: &ContainerProvenance) -> Op<()> {
    let asar = info.container_type == "electron-asar";
    let name = if asar { "ASAR" } else { "package.nw" };
    let archive = archive(info)?;
    let path = relative(info)?;
    if path != prov.archive_relative_path || archive.sha256 != prov.archive_sha256 {
        return Err(OperationError::new(
            code::SOURCE_CHANGED,
            format!("지정한 원본 {name}가 작업본 provenance와 일치하지 않습니다"),
            Some(json!({
                "expectedPath":prov.archive_relative_path,"actualPath":path,"expectedSha256":prov.archive_sha256,"actualSha256":archive.sha256
            })),
        ));
    }
    let engine_matches =
        info.engine.engine_type == prov.engine.engine_type && info.engine.root == prov.engine.root;
    if asar && !engine_matches {
        return Err(OperationError::new(
            code::SOURCE_CHANGED,
            "원본 ASAR 엔진 프로파일이 작업본 provenance와 일치하지 않습니다",
            Some(json!({"expected":prov.engine,"actual":info.engine})),
        ));
    }
    if !engine_matches
        || !same_paths(&archive.file_entries, &prov.archive_files)
        || asar && !same_paths(&archive.unpacked_entries, &prov.unpacked_files)
    {
        return Err(OperationError::new(
            code::SOURCE_CHANGED,
            if asar {
                "원본 ASAR 파일 목록이 작업본 provenance와 일치하지 않습니다"
            } else {
                "원본 package.nw 엔진 또는 파일 목록이 provenance와 일치하지 않습니다"
            },
            None,
        ));
    }
    Ok(())
}

fn checked_working(root: &Path, rel: &str) -> Op<PathBuf> {
    let path = resolve_contained_path_without_links(root, Some(rel)).map_err(|_| {
        OperationError::new(
            code::CONTAINER_PROVENANCE_INVALID,
            "ASAR 작업본에 심볼릭 링크/정션을 사용할 수 없습니다",
            Some(json!({"relative":rel})),
        )
    })?;
    let stat = fs::symlink_metadata(&path).map_err(|_| {
        OperationError::new(
            code::SOURCE_CHANGED,
            "ASAR 작업본에서 원본 파일이 누락되었습니다",
            Some(json!({"relative":rel})),
        )
    })?;
    if !stat.is_file() || is_symlink_or_reparse(&stat) {
        return Err(OperationError::new(
            code::SOURCE_CHANGED,
            "ASAR 작업본의 원본 파일이 일반 파일이 아닙니다",
            Some(json!({"relative":rel})),
        ));
    }
    Ok(path)
}
pub(super) fn copy_working(root: &Path, staged: &Path, prov: &ContainerProvenance) -> Op<()> {
    if find_linked_path_component(root)
        .map_err(internal)?
        .is_some()
    {
        return Err(OperationError::new(
            code::CONTAINER_PROVENANCE_INVALID,
            "ASAR 작업본 루트는 심볼릭 링크/정션일 수 없습니다",
            Some(json!({"root":root})),
        ));
    }
    fs::create_dir_all(staged).map_err(internal)?;
    let copy_files = |files: &[String]| -> Op<()> {
        for rel in files {
            let source = checked_working(root, rel)?;
            let target = resolve_contained_path_without_links(staged, Some(rel)).map_err(|_| {
                OperationError::new(
                    code::CONTAINER_PROVENANCE_INVALID,
                    "ASAR staging 경로가 안전하지 않습니다",
                    Some(json!({"relative":rel})),
                )
            })?;
            fs::create_dir_all(
                target
                    .parent()
                    .ok_or_else(|| internal("missing staging parent"))?,
            )
            .map_err(internal)?;
            let mut input = fs::File::open(source).map_err(internal)?;
            let mut output = fs::File::create_new(target).map_err(internal)?;
            std::io::copy(&mut input, &mut output).map_err(internal)?;
            #[cfg(unix)]
            output
                .set_permissions(input.metadata().map_err(internal)?.permissions())
                .map_err(internal)?;
        }
        Ok(())
    };
    // Keep concurrent handles bounded. Never share writable files with the workspace.
    let files = &prov.archive_files;
    if files.len() < 64 {
        return copy_files(files);
    }
    std::thread::scope(|scope| {
        let jobs: Vec<_> = files
            .chunks(files.len().div_ceil(4))
            .map(|chunk| scope.spawn(move || copy_files(chunk)))
            .collect();
        for job in jobs {
            job.join()
                .map_err(|_| internal("archive copy worker failed"))??;
        }
        Ok(())
    })
}

pub(super) fn verify_protected(
    staged: &Path,
    original: &Path,
    info: &ContainerInfo,
    prov: &ContainerProvenance,
) -> Op<()> {
    let protected: Vec<_> = prov
        .archive_files
        .iter()
        .filter(|p| {
            matches_protected_path(
                p,
                &[ProtectedProfile::ElectronRpg, ProtectedProfile::Gdevelop],
            )
        })
        .collect();
    let asar = info.container_type == "electron-asar";
    let mut selected = if asar {
        assert_asar_extractable(info).map_err(internal)?;
        Some(SelectedFiles::open(info).map_err(internal)?)
    } else {
        let selected: HashSet<_> = protected.iter().map(|path| path.as_str()).collect();
        extract_with_nw_filter(info, original, &|path| selected.contains(path))
            .map_err(internal)?;
        None
    };
    let mut changed = Vec::new();
    for path in protected {
        let copy = checked_working(staged, path)?;
        let source_hash = if let Some(files) = selected.as_mut() {
            let mut hash = Sha256::new();
            files.copy_to(path, &mut hash).map_err(internal)?;
            format!("{:x}", hash.finalize())
        } else {
            sha256_file_stream(&checked_working(original, path)?).map_err(internal)?
        };
        if sha256_file_stream(&copy).map_err(internal)? != source_hash {
            changed.push(path);
        }
    }
    if !changed.is_empty() {
        let name = if asar { "ASAR" } else { "NW.js" };
        return Err(OperationError::new(
            code::VERIFY_FAILED,
            format!("{name} 작업본의 보호 스크립트가 원본과 다릅니다"),
            Some(json!({"changed":changed})),
        ));
    }
    Ok(())
}

pub(super) fn snapshot(path: &Path) -> Op<Vec<FileMapEntry>> {
    snapshot_directory(path, 20_000).map_err(internal)
}
pub(super) fn changes(
    before: &[FileMapEntry],
    after: &Path,
    approved: &HashSet<String>,
    message: &str,
) -> Op<FileDiff> {
    let diff = diff_file_maps(before, &snapshot(after)?, approved);
    if diff.protected_script_damage != 0 {
        return Err(OperationError::new(
            code::VERIFY_FAILED,
            message,
            Some(json!({"change":diff})),
        ));
    }
    Ok(diff)
}
pub(super) fn verify(path: &Path, prov: &ContainerProvenance) -> Op<ContainerInfo> {
    let info = verify_container_output(path, &prov.required_entries).map_err(internal)?;
    let asar = prov.container_type == "electron-asar";
    let valid = info.archive.as_ref().is_some_and(|a| {
        a.invalid_entry_count == 0
            && a.unsafe_link_count == 0
            && same_paths(&a.file_entries, &prov.archive_files)
            && (!asar || same_paths(&a.unpacked_entries, &prov.unpacked_files))
    });
    if !valid
        || info.engine.engine_type != prov.engine.engine_type
        || info.engine.root != prov.engine.root
    {
        return Err(OperationError::new(
            code::VERIFY_FAILED,
            if asar {
                "재포장한 ASAR의 구조 검증에 실패했습니다"
            } else {
                "재포장한 package.nw 구조 검증에 실패했습니다"
            },
            Some(json!({"verified":info})),
        ));
    }
    Ok(info)
}
pub(super) fn result_fields(
    result: &mut Value,
    prov: &ContainerProvenance,
    verified: &ContainerInfo,
    change: &FileDiff,
    output: &Path,
) -> Op<()> {
    let a = archive(verified)?;
    let e = &verified.engine;
    result["container"] = json!({"type":prov.container_type,"path":prov.archive_relative_path,"root":e.root,"confidence":e.confidence,"integrity":a.integrity,"invalidEntryCount":a.invalid_entry_count});
    result["engine"] = json!({"type":e.engine_type,"wrapper":e.wrapper,"features":e.features,"confidence":e.confidence});
    result["change"] = json!({"filesChanged":change.files_changed,"bytesChanged":change.bytes_changed,"textBytesChanged":change.text_bytes_changed,"protectedFilesChanged":change.protected_files_changed,"protectedScriptDamage":change.protected_script_damage});
    let installed =
        core_policy_rs::path_safety::normalize_lexical(&output.join(&prov.archive_relative_path));
    result["artifacts"] = json!([output, installed]);
    result["ok"] = true.into();
    Ok(())
}
