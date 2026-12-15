use crate::internal;
use container_rs::{
    asar::{assert_asar_extractable, selected_files::SelectedFiles},
    directory::assert_directory_extractable,
    types::ContainerInfo,
};
use core_policy_rs::{
    path_safety::relative_path_string,
    types::{error_codes, OperationError},
};
use core_runtime_rs::{
    operation_runtime::OperationRuntime,
    rpg_translation_pack::{
        rpg_pack_estimated_temp_bytes_from_sizes, rpg_pack_immutable_files, rpg_pack_input_paths,
        rpg_pack_path, sha256_file_stream, RpgPackFile, RpgPackFlags, RpgPackSource,
        RpgTranslationPack,
    },
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

fn mapping_error(message: impl ToString) -> OperationError {
    OperationError::new(error_codes::MAPPING_CORRUPT, message.to_string(), None)
}

enum Inputs<'a> {
    Directory(&'a Path),
    Asar(SelectedFiles<'a>),
}

impl<'a> Inputs<'a> {
    fn open(info: &'a ContainerInfo) -> Result<Self, OperationError> {
        if info.container_type == "electron-asar" {
            Ok(Self::Asar(SelectedFiles::open(info).map_err(internal)?))
        } else {
            Ok(Self::Directory(Path::new(&info.root_path)))
        }
    }

    fn size(&self, relative: &str) -> Result<u64, OperationError> {
        match self {
            Self::Asar(archive) => archive.size(relative).map_err(internal),
            Self::Directory(root) => fs::metadata(rpg_pack_path(root, relative)?)
                .map(|m| m.len())
                .map_err(internal),
        }
    }

    fn copy_to(&mut self, relative: &str, output: &mut impl Write) -> Result<(), OperationError> {
        match self {
            Self::Asar(archive) => archive.copy_to(relative, output).map_err(mapping_error),
            Self::Directory(root) => {
                let path = rpg_pack_path(root, relative)?;
                if !fs::symlink_metadata(&path).map_err(internal)?.is_file() {
                    return Err(mapping_error("RPG 추출 입력은 일반 파일이어야 합니다"));
                }
                let mut file = File::open(path).map_err(internal)?;
                io::copy(&mut file, output).map_err(internal)?;
                Ok(())
            }
        }
    }
}

fn selected_paths(
    info: &ContainerInfo,
    flags: &RpgPackFlags,
) -> Result<Vec<String>, OperationError> {
    let entries = info
        .archive
        .as_ref()
        .map(|archive| &archive.file_entries)
        .unwrap_or(&info.entries);
    rpg_pack_input_paths(
        &info.container_type,
        &info.engine.engine_type,
        &info.engine.root,
        entries,
        flags,
    )
}

pub(crate) fn estimated_temp_bytes(
    info: &ContainerInfo,
    flags: &RpgPackFlags,
) -> Result<u64, OperationError> {
    let selected = selected_paths(info, flags)?;
    let inputs = Inputs::open(info)?;
    let sizes: Result<Vec<_>, _> = selected.iter().map(|path| inputs.size(path)).collect();
    Ok(rpg_pack_estimated_temp_bytes_from_sizes(&sizes?))
}

fn stage_inputs(
    info: &ContainerInfo,
    flags: &RpgPackFlags,
    stage: &Path,
) -> Result<RpgPackSource, OperationError> {
    let selected = selected_paths(info, flags)?;
    match info.container_type.as_str() {
        "electron-asar" => assert_asar_extractable(info),
        _ => assert_directory_extractable(info),
    }
    .map_err(internal)?;
    let prefix = if info.engine.root.is_empty() {
        String::new()
    } else {
        format!("{}/", info.engine.root)
    };
    let mut inputs = Inputs::open(info)?;
    let mut files = Vec::with_capacity(selected.len());
    for relative in selected {
        let target = rpg_pack_path(
            stage,
            relative
                .strip_prefix(&prefix)
                .ok_or_else(|| mapping_error("작업팩 상대 경로가 안전하지 않습니다"))?,
        )?;
        fs::create_dir_all(target.parent().unwrap()).map_err(internal)?;
        inputs.copy_to(&relative, &mut File::create(&target).map_err(internal)?)?;
        files.push(RpgPackFile {
            path: relative,
            sha256: sha256_file_stream(&target).map_err(internal)?,
        });
    }
    let archive_path = info
        .archive_path
        .as_deref()
        .map(|p| relative_path_string(Path::new(&info.root_path), Path::new(p)).replace('\\', "/"));
    Ok(RpgPackSource {
        source_type: info.container_type.clone(),
        engine_root: info.engine.root.clone(),
        archive_path,
        archive_sha256: info.archive.as_ref().map(|archive| archive.sha256.clone()),
        inputs: files,
    })
}

pub fn assert_rpg_pack_source_unchanged(
    info: &ContainerInfo,
    source: &RpgPackSource,
) -> Result<(), OperationError> {
    if let Some(path) = &info.archive_path {
        if sha256_file_stream(Path::new(path)).map_err(internal)?
            != source.archive_sha256.as_deref().unwrap_or_default()
        {
            return Err(OperationError::new(
                error_codes::SOURCE_CHANGED,
                "추출 중 원본 ASAR가 변경되었습니다",
                None,
            ));
        }
    }
    let mut inputs = Inputs::open(info)?;
    for input in &source.inputs {
        let mut digest = Sha256::new();
        inputs.copy_to(&input.path, &mut digest)?;
        if format!("{:x}", digest.finalize()) != input.sha256 {
            return Err(OperationError::new(
                error_codes::SOURCE_CHANGED,
                "작업 중 원본 RPG 입력이 변경되었습니다",
                None,
            ));
        }
    }
    Ok(())
}

pub fn prepare_rpg_translation_pack(
    info: &ContainerInfo,
    flags: &RpgPackFlags,
    stage: &Path,
    runtime: &OperationRuntime,
    observer: &rpgmv_rs::Observer<'_>,
) -> Result<(PathBuf, RpgTranslationPack, Value), OperationError> {
    runtime.throw_if_aborted(Some("compact-inputs"))?;
    let source = stage_inputs(info, flags, stage)?;
    let data = stage.join("data");
    let mut options = serde_json::to_value(flags).map_err(internal)?;
    options["dir"] = serde_json::to_value(&data).map_err(internal)?;
    let report = rpgmv_rs::extract::extract_with_context(&options, &runtime.token, observer)?;
    assert_rpg_pack_source_unchanged(info, &source)?;
    let pack = RpgTranslationPack {
        schema_version: 1,
        kind: "rpg-translation-pack".into(),
        engine: info.engine.engine_type.clone(),
        extraction: flags.clone(),
        source,
        immutable: rpg_pack_immutable_files(&data)?,
    };
    Ok((data, pack, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use container_rs::{inspect::inspect_container, types::ContainerLimits};
    use serde_json::json;

    #[test]
    fn compact_asar_reproduces_recorded_node_artifacts_and_input_budget() {
        let rust = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let source = rust.join("app-cases/files/rust/record-fixtures/asar-rpgmz");
        let expected = rust.join("app-cases/cli-asar-translation-pack.out/out-asar-pack");
        let request =
            json!({"schemaVersion":2,"profile":"standard","options":{"translationPack":true}});
        let info = inspect_container(&source, &ContainerLimits::default()).unwrap();
        let flags = crate::extract::rpg_pack_flags(&request);
        assert_eq!(estimated_temp_bytes(&info, &flags).unwrap(), 2272);
        let stage = tempfile::tempdir().unwrap();
        let runtime = OperationRuntime::new(None).unwrap();
        let (data, pack, report) =
            prepare_rpg_translation_pack(&info, &flags, stage.path(), &runtime, &|_| {}).unwrap();
        assert_eq!(report["manifestEntries"], 3);
        assert_eq!(
            serde_json::to_vec_pretty(&pack).unwrap(),
            fs::read(expected.join(".tsukuru-rpg-pack.json")).unwrap()
        );
        assert_eq!(
            fs::read(data.join(".extracteddata")).unwrap(),
            fs::read(expected.join(".extracteddata")).unwrap()
        );
        assert!(!stage.path().join("package.json").exists());
    }

    #[test]
    fn restaging_directory_checks_selected_inputs_against_original_bytes() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("www/data");
        fs::create_dir_all(&data).unwrap();
        let system = data.join("System.json");
        fs::write(&system, b"{\"gameTitle\":\"Source\"}").unwrap();
        fs::write(data.join("Actors.json"), b"[]").unwrap();
        let info = inspect_container(root.path(), &ContainerLimits::default()).unwrap();
        let stage = tempfile::tempdir().unwrap();
        let source = stage_inputs(&info, &RpgPackFlags::default(), stage.path()).unwrap();
        assert_rpg_pack_source_unchanged(&info, &source).unwrap();
        fs::write(&system, b"{}").unwrap();
        assert_eq!(
            assert_rpg_pack_source_unchanged(&info, &source)
                .unwrap_err()
                .code,
            error_codes::SOURCE_CHANGED
        );
    }
}
