use crate::{attach_translation_quality, internal, Detected};
use core_policy_rs::{
    translation_dictionary::load_rpg_translation_dictionary,
    types::{error_codes as err, OperationError},
};
use core_runtime_rs::{
    atomic::remove_path_best_effort, operation_runtime::OperationRuntime,
    rpg_translation_pack::rpg_pack_immutable_files,
};
use serde_json::{json, Value};
use std::{collections::HashSet, fs, path::Path};

pub struct ContainerEnginePaths<'a> {
    pub relative_root: &'a str,
    pub engine_root: &'a Path,
    pub working_root: &'a Path,
    pub output: &'a Path,
    pub compact_data: Option<&'a Path>,
}

pub struct ContainerEngineResult {
    pub files: usize,
    pub elapsed_ms: Option<u64>,
    pub validation: Value,
    pub approved: HashSet<String>,
    pub dictionary: Option<Value>,
}

pub(super) fn copy_apply_artifacts(source: &Path, target: &Path) -> Result<(), OperationError> {
    for name in ["Extract", "Backup", ".extracteddata"] {
        let artifact = source.join(name);
        if !artifact.exists() {
            return Err(OperationError::new(
                err::PATH_NOT_FOUND,
                format!("RPG 작업본에 apply 필수 산출물이 없습니다: {name}"),
                Some(json!({"source":artifact})),
            ));
        }
        super::copy_tree(&artifact, &target.join(name), &[])?;
    }
    Ok(())
}

pub(super) fn overlay(source: &Path, target: &Path) -> Result<(), OperationError> {
    if !source.exists() {
        return Ok(());
    }
    fs::create_dir_all(target).map_err(internal)?;
    for child in fs::read_dir(source).map_err(internal)? {
        let child = child.map_err(internal)?;
        super::copy_tree(&child.path(), &target.join(child.file_name()), &[])?;
    }
    Ok(())
}

pub(super) fn apply_dictionary(
    extract: &Path,
    directory: &Path,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> Result<Value, OperationError> {
    let dictionary = load_rpg_translation_dictionary(extract, directory)?;
    let warnings = result["warnings"]
        .as_array_mut()
        .ok_or_else(|| internal("result.warnings must be an array"))?;
    warnings.extend(dictionary.warnings.into_iter().map(Value::String));
    if dictionary.patches.is_empty() {
        return Err(OperationError::new(
            err::PATCH_EMPTY,
            "적용 가능한 번역 사전 항목이 없습니다",
            None,
        ));
    }
    let patch = crate::patch::apply_patches(extract, "rpgmv", &dictionary.patches, runtime)?;
    Ok(json!({"patched":patch["patched"], "dictionary":dictionary.stats}))
}

pub(super) fn run_rpg(
    request: &Value,
    data: &Path,
    output: Option<&Path>,
    force: bool,
    runtime: &OperationRuntime,
    observer: &rpgmv_rs::Observer<'_>,
) -> Result<Value, OperationError> {
    let flags = &request["options"];
    let mut options = json!({
        "dir":data,"instantapply":false,"force":force,
        "autoline":flags["autoline"] == true,"isComment":flags["isComment"] == true,
        "useYaml":flags["useYaml"] == true,
    });
    if let Some(output) = output {
        options["outputDir"] = json!(output);
    }
    rpgmv_rs::apply::apply_with_context(&options, &runtime.token, observer)
}

fn protected_name(root: &str, file: &str) -> String {
    if root.is_empty() || root == "." {
        return file.replace('\\', "/");
    }
    format!("{}/{}", root.trim_end_matches('/'), file)
        .replace('\\', "/")
        .trim_matches('/')
        .to_owned()
}

fn container_gdevelop(
    request: &Value,
    paths: &ContainerEnginePaths<'_>,
) -> Result<ContainerEngineResult, OperationError> {
    let source = paths.working_root.join("_Extract");
    if !source.exists() {
        return Err(OperationError::new(
            err::PATH_NOT_FOUND,
            "ASAR GDevelop 작업본에서 _Extract를 찾지 못했습니다",
            Some(json!({"extractArtifacts":source})),
        ));
    }
    let workspace = paths.engine_root.join("_Extract");
    super::copy_tree(&source, &workspace, &[])?;
    let report = gdevelop_rs::service::prepare_archive_overlay(
        paths.engine_root,
        paths.output,
        request["options"]["experimentalGdevelopCodeStrings"] == true,
    )?;
    overlay(paths.output, paths.engine_root)?;
    fs::remove_dir_all(&workspace).map_err(internal)?;
    let approved = report["approvedCodeFiles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|file| protected_name(paths.relative_root, file))
        .collect();
    Ok(ContainerEngineResult {
        files: report["appliedFiles"].as_u64().unwrap_or_default() as usize,
        elapsed_ms: None,
        validation: report["validation"].clone(),
        approved,
        dictionary: None,
    })
}

pub fn apply_container_engine(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
    paths: &ContainerEnginePaths<'_>,
    observer: &rpgmv_rs::Observer<'_>,
) -> Result<ContainerEngineResult, OperationError> {
    if detected.format == "gdevelop" {
        return container_gdevelop(request, paths);
    }
    let game_data = paths.engine_root.join("data");
    let working_data = paths.working_root.join("data");
    let data = paths.compact_data.unwrap_or(&game_data);
    if paths.compact_data.is_some() {
        let pack_root = request["projectPath"]
            .as_str()
            .ok_or_else(|| internal("projectPath missing"))?;
        copy_apply_artifacts(Path::new(pack_root), data)?;
        let immutable = rpg_pack_immutable_files(data)?;
        if !detected
            .translation_pack
            .as_ref()
            .is_some_and(|p| p.immutable == immutable)
        {
            return Err(OperationError::new(
                err::SOURCE_CHANGED,
                "복사 중 작업팩 원문/매핑이 변경되었습니다",
                None,
            ));
        }
    } else {
        copy_apply_artifacts(&working_data, data)?;
    }
    let plugin = rpgmv_rs::validation::assert_plugin_source_matches_backup(data)?;
    let dictionary = request["options"]["translationDirectory"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|dir| apply_dictionary(&data.join("Extract"), Path::new(dir), result, runtime))
        .transpose()?;
    let report = run_rpg(request, data, None, true, runtime, observer)?;
    attach_translation_quality(result, &report["translationQuality"]);
    let completed = data.join("Completed");
    for name in ["data", "js"] {
        overlay(&completed.join(name), &paths.engine_root.join(name))?;
    }
    for name in ["Extract", "Backup", "Completed", ".extracteddata"] {
        if let Some(error) = remove_path_best_effort(&data.join(name), true) {
            return Err(internal(error));
        }
    }
    let approved = plugin
        .then(|| protected_name(paths.relative_root, "js/plugins.js"))
        .into_iter()
        .collect();
    Ok(ContainerEngineResult {
        files: report["appliedFiles"].as_array().map_or(0, Vec::len),
        elapsed_ms: report["elapsedMs"].as_f64().map(|n| n.round() as u64),
        validation: report["validation"].clone(),
        approved,
        dictionary,
    })
}
