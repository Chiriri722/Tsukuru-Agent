use crate::archive_policy::normalize_archive_entry;
use core_policy_rs::path_safety::{
    find_linked_path_component, is_symlink_or_reparse, is_within_path, resolve_lexical,
};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub use core_runtime_rs::rpg_translation_pack::sha256_file_stream as sha256_file;

pub fn is_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !is_symlink_or_reparse(&m))
}

pub fn is_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !is_symlink_or_reparse(&m))
}

pub fn walk_container_files(root: &Path, limit: usize) -> Result<Vec<String>, String> {
    let mut output = Vec::new();
    fn visit(
        current: &Path,
        relative: &str,
        limit: usize,
        output: &mut Vec<String>,
    ) -> Result<(), String> {
        for entry in fs::read_dir(current).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            if is_symlink_or_reparse(&meta) {
                return Err(format!(
                    "심볼릭 링크/정션은 지원하지 않습니다: {}",
                    path.display()
                ));
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let child_rel = if relative.is_empty() {
                name
            } else {
                format!("{relative}/{name}")
            };
            if meta.is_dir() {
                visit(&path, &child_rel, limit, output)?;
            } else if meta.is_file() {
                if output.len() >= limit {
                    return Err(format!("파일 수 제한 초과: {limit}"));
                }
                output.push(normalize_archive_entry(&child_rel));
            }
        }
        Ok(())
    }
    visit(root, "", limit, &mut output)?;
    Ok(output)
}

pub fn prepare_empty_directory(target: &Path) -> Result<(), String> {
    if fs::symlink_metadata(target).is_ok() {
        if !is_directory(target) {
            return Err(format!(
                "staging/output 경로가 비어 있지 않습니다: {}",
                target.display()
            ));
        }
        let mut iter = fs::read_dir(target).map_err(|e| e.to_string())?;
        if iter.next().is_some() {
            return Err(format!(
                "staging/output 경로가 비어 있지 않습니다: {}",
                target.display()
            ));
        }
    } else {
        fs::create_dir_all(target).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn assert_no_symbolic_links(source_path: &Path) -> Result<(), String> {
    let root = resolve_lexical(source_path);
    if let Some(linked) = find_linked_path_component(&root).map_err(|e| e.to_string())? {
        return Err(format!(
            "외부 리소스 심볼릭 링크/정션은 지원하지 않습니다: {}",
            linked.display()
        ));
    }
    fn visit(candidate: &Path) -> Result<(), String> {
        let meta = fs::symlink_metadata(candidate).map_err(|e| e.to_string())?;
        if is_symlink_or_reparse(&meta) {
            return Err(format!(
                "외부 리소스 심볼릭 링크/정션은 지원하지 않습니다: {}",
                candidate.display()
            ));
        }
        if meta.is_dir() {
            for entry in fs::read_dir(candidate).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                visit(&entry.path())?;
            }
        } else if !meta.is_file() {
            return Err(format!(
                "외부 리소스의 일반 파일이 아닌 항목은 지원하지 않습니다: {}",
                candidate.display()
            ));
        }
        Ok(())
    }
    visit(&root)
}

#[derive(Debug, Clone, Copy)]
pub struct CopyTreeOptions {
    pub error_on_exist: bool,
    pub force: bool,
}

impl Default for CopyTreeOptions {
    fn default() -> Self {
        Self {
            error_on_exist: false,
            force: true,
        }
    }
}

pub fn copy_tree_without_links(
    source_path: &Path,
    target_path: &Path,
    options: CopyTreeOptions,
) -> Result<(), String> {
    copy_tree_filtered(source_path, target_path, options, &[], false)
}

pub fn copy_tree_filtered(
    source_path: &Path,
    target_path: &Path,
    options: CopyTreeOptions,
    excluded: &[PathBuf],
    preserve_timestamps: bool,
) -> Result<(), String> {
    assert_no_symbolic_links(source_path)?;
    if is_within_path(source_path, target_path)
        || is_within_path(target_path, source_path)
        || find_linked_path_component(target_path)
            .map_err(|e| e.to_string())?
            .is_some()
    {
        return Err("복사 대상 경로가 원본과 겹치거나 링크입니다".to_string());
    }
    fn copy_node(
        source: &Path,
        target: &Path,
        options: CopyTreeOptions,
        excluded: &[PathBuf],
        preserve_timestamps: bool,
    ) -> Result<(), String> {
        let stat = fs::symlink_metadata(source).map_err(|e| e.to_string())?;
        if is_symlink_or_reparse(&stat) || (!stat.is_dir() && !stat.is_file()) {
            return Err(format!(
                "복사 원본은 링크가 아닌 일반 파일/디렉터리여야 합니다: {}",
                source.display()
            ));
        }
        if excluded.iter().any(|path| is_within_path(path, source)) {
            return Ok(());
        }
        let existing = match fs::symlink_metadata(target) {
            Ok(m) => Some(m),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.to_string()),
        };
        if let Some(ref ex) = existing {
            if is_symlink_or_reparse(ex)
                || ex.is_dir() != stat.is_dir()
                || (!ex.is_dir() && !ex.is_file())
            {
                return Err(format!(
                    "복사 대상 형식이 올바르지 않습니다: {}",
                    target.display()
                ));
            }
        }
        if stat.is_dir() {
            fs::create_dir_all(target).map_err(|e| e.to_string())?;
            for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                copy_node(
                    &entry.path(),
                    &target.join(entry.file_name()),
                    options,
                    excluded,
                    preserve_timestamps,
                )?;
            }
        } else {
            if existing.is_some() && !options.force {
                if options.error_on_exist {
                    return Err(format!(
                        "복사 대상 파일이 이미 존재합니다: {}",
                        target.display()
                    ));
                }
                return Ok(());
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            if existing.is_some() {
                fs::remove_file(target).map_err(|e| e.to_string())?;
            }
            if preserve_timestamps {
                let mut input = fs::File::open(source).map_err(|e| e.to_string())?;
                let mut output = fs::File::create_new(target).map_err(|e| e.to_string())?;
                io::copy(&mut input, &mut output).map_err(|e| e.to_string())?;
                let times = fs::FileTimes::new()
                    .set_accessed(stat.accessed().map_err(|e| e.to_string())?)
                    .set_modified(stat.modified().map_err(|e| e.to_string())?);
                output.set_times(times).map_err(|e| e.to_string())?;
            } else {
                fs::copy(source, target).map_err(|e| e.to_string())?;
            }
            let _ = fs::set_permissions(target, stat.permissions());
        }
        Ok(())
    }
    copy_node(
        source_path,
        target_path,
        options,
        excluded,
        preserve_timestamps,
    )
}
