use crate::engine_detection::{detect_container_engine, find_nested_engine_root};
use crate::file_system_policy::{
    assert_no_symbolic_links, copy_tree_without_links, walk_container_files, CopyTreeOptions,
};
use crate::types::{ContainerInfo, ContainerLimits, DEFAULT_MAX_FILES};
use std::path::Path;

pub fn inspect_directory(root_path: &Path, limits: &ContainerLimits) -> Result<ContainerInfo, String> {
    let entries = walk_container_files(root_path, limits.max_files.unwrap_or(DEFAULT_MAX_FILES))?;
    let root = find_nested_engine_root(&entries);
    let engine = detect_container_engine(&entries, &root);
    Ok(ContainerInfo {
        container_type: "directory".to_string(),
        root_path: root_path.to_string_lossy().into_owned(),
        archive_path: None,
        unpacked_path: None,
        package_path: None,
        archive: None,
        engine,
        entries,
    })
}

pub fn assert_directory_extractable(info: &ContainerInfo) -> Result<(), String> {
    assert_no_symbolic_links(Path::new(&info.root_path))
}

pub fn extract_directory(info: &ContainerInfo, staging_dir: &Path) -> Result<(), String> {
    copy_tree_without_links(
        Path::new(&info.root_path),
        staging_dir,
        CopyTreeOptions::default(),
    )
}

pub fn pack_directory(staging_dir: &Path, output_path: &Path) -> Result<(), String> {
    copy_tree_without_links(staging_dir, output_path, CopyTreeOptions::default())
}
