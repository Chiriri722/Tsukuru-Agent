use super::engines::{apply_dictionary, copy_apply_artifacts, run_rpg};
use crate::{attach_translation_quality, internal, paths, rpg_progress, Detected};
use core_policy_rs::{
    path_safety::{
        is_symlink_or_reparse, normalize_lexical, resolve_contained_path_without_links,
        resolve_lexical,
    },
    types::{error_codes as err, OperationError},
};
use core_runtime_rs::{
    atomic::{make_staging_dir, remove_path_best_effort, ArtifactReplacement},
    operation_runtime::OperationRuntime,
    rpg_translation_pack::sha256_file_stream,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

type OpResult<T> = Result<T, OperationError>;

fn output_path(request: &Value, default: PathBuf) -> PathBuf {
    request["outputPath"]
        .as_str()
        .map(PathBuf::from)
        .unwrap_or_else(|| normalize_lexical(&default))
}

fn apply_report(result: &mut Value, completed: &Path, report: &Value) {
    attach_translation_quality(result, &report["translationQuality"]);
    result["artifacts"] = json!([completed]);
    result["validation"] = report["validation"].clone();
    result["stats"] = json!({"files":report["appliedFiles"].as_array().map_or(0, Vec::len),
        "elapsedMs":report["elapsedMs"].as_f64().unwrap_or_default().round() as u64});
}

const REQUIRED: &[&str] = &["Extract", "Backup", ".extracteddata"];
const OPTIONAL: &[&str] = &[
    "System.json",
    "ExternMessage.csv",
    "Extract_img",
    "Extract_audio",
];

fn visit_dictionary_input(path: &Path, label: &str, state: &mut Sha256) -> OpResult<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            state.update(json!([label, "absent"]).to_string());
            return Ok(());
        }
        Err(e) => return Err(internal(e)),
    };
    if is_symlink_or_reparse(&metadata) || !(metadata.is_dir() || metadata.is_file()) {
        return Err(OperationError::new(
            err::SOURCE_CHANGED,
            "RPG 사전 입력이 일반 파일/디렉터리가 아닙니다",
            None,
        ));
    }
    if metadata.is_file() {
        state.update(json!([label, sha256_file_stream(path).map_err(internal)?]).to_string());
    } else {
        state.update(json!([label, "directory"]).to_string());
        let mut children = fs::read_dir(path)
            .map_err(internal)?
            .map(|e| e.map(|e| e.file_name()))
            .collect::<io::Result<Vec<_>>>()
            .map_err(internal)?;
        children.sort_by(|a, b| {
            a.to_string_lossy()
                .encode_utf16()
                .cmp(b.to_string_lossy().encode_utf16())
        });
        for child in children {
            visit_dictionary_input(
                &path.join(&child),
                &format!("{label}/{}", child.to_string_lossy()),
                state,
            )?;
        }
    }
    Ok(())
}

fn plugin_path(data: &Path, code: &str, message: &str) -> OpResult<PathBuf> {
    let game = data.parent().unwrap_or(data);
    resolve_contained_path_without_links(game, Some("js/plugins.js"))
        .map_err(|_| OperationError::new(code, message, None))
}

fn dictionary_source_state(data: &Path) -> OpResult<[u8; 32]> {
    let mut state = Sha256::new();
    for &name in REQUIRED.iter().chain(OPTIONAL) {
        let file = resolve_contained_path_without_links(data, Some(name)).map_err(|_| {
            OperationError::new(
                err::SOURCE_CHANGED,
                "RPG 사전 입력 경로가 안전하지 않습니다",
                None,
            )
        })?;
        visit_dictionary_input(&file, name, &mut state)?;
    }
    let plugin = plugin_path(
        data,
        err::SOURCE_CHANGED,
        "RPG plugins 원본 경로가 안전하지 않습니다",
    )?;
    visit_dictionary_input(&plugin, "js/plugins.js", &mut state)?;
    Ok(state.finalize().into())
}

fn apply_loose_dictionary(
    request: &Value,
    data: &Path,
    dictionary: &Path,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> OpResult<()> {
    let data = resolve_lexical(data);
    let completed = resolve_lexical(&output_path(request, data.join("Completed")));
    rpgmv_rs::apply::assert_output_safe(&data, &completed)?;
    let mut transaction = super::transaction(request, &completed, runtime)?;
    let baseline = dictionary_source_state(&data)?;
    let stage = make_staging_dir(&data, ".tsukuru-dictionary").map_err(internal)?;
    let applied = (|| {
        // Asset encryption identifies MV's www directory by its basename.
        let game = stage.join(data.parent().and_then(Path::file_name).unwrap_or_default());
        let staged_data = game.join(data.file_name().unwrap_or_default());
        fs::create_dir_all(&staged_data).map_err(internal)?;
        copy_apply_artifacts(&data, &staged_data)?;
        for &name in OPTIONAL {
            let source = data.join(name);
            if source.exists() {
                super::copy_tree(&source, &staged_data.join(name), &[])?;
            }
        }
        let plugin = plugin_path(
            &data,
            err::MAPPING_CORRUPT,
            "RPG plugins.js 원본 경로가 안전하지 않습니다",
        )?;
        if plugin.exists() {
            super::copy_tree(&plugin, &game.join("js/plugins.js"), &[])?;
        }
        let outcome = apply_dictionary(&staged_data.join("Extract"), dictionary, result, runtime)?;
        let report = run_rpg(
            request,
            &staged_data,
            Some(&transaction.staging_path),
            true,
            runtime,
            &rpg_progress(request),
        )?;
        runtime.throw_if_aborted(Some("rpg-dictionary-commit"))?;
        if dictionary_source_state(&data)? != baseline {
            return Err(OperationError::new(
                err::SOURCE_CHANGED,
                "사전 적용 중 원본 또는 작업본이 변경되었습니다",
                None,
            ));
        }
        transaction.commit(
            ["Extract", ".extracteddata"]
                .iter()
                .map(|name| ArtifactReplacement::Replace {
                    staged: staged_data.join(name),
                    target: data.join(name),
                })
                .collect(),
        )?;
        apply_report(result, &completed, &report);
        result["stats"]["patched"] = outcome["patched"].clone();
        result["stats"]["dictionary"] = outcome["dictionary"].clone();
        Ok(())
    })();
    if let Some(cleanup) = remove_path_best_effort(&stage, true) {
        let code = match cleanup.kind() {
            io::ErrorKind::PermissionDenied => "EPERM",
            io::ErrorKind::DirectoryNotEmpty => "ENOTEMPTY",
            _ => "UNKNOWN",
        };
        if let Some(warnings) = result["warnings"].as_array_mut() {
            warnings.push(json!(format!("RPG 사전 작업 경로 정리에 실패했습니다({code}); 복구 가능한 임시 파일이 남을 수 있습니다")));
        }
    }
    applied
}

fn loose_rpg(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> OpResult<()> {
    let data = &detected.data_dir;
    if let Some(directory) = request["options"]["translationDirectory"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        return apply_loose_dictionary(request, data, Path::new(directory), result, runtime);
    }
    let output = output_path(request, data.join("Completed"));
    let report = run_rpg(
        request,
        data,
        Some(&output),
        request["options"]["force"] == true,
        runtime,
        &rpg_progress(request),
    )?;
    apply_report(result, &output, &report);
    Ok(())
}

fn loose_wolf(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> OpResult<()> {
    let data = &detected.data_dir;
    let output = output_path(request, data.parent().unwrap_or(data).join("Completed"));
    let mut tx = super::transaction(request, &output, runtime)?;
    super::copy_tree(data, &tx.staging_path, &[data.join("_Extract")])?;
    let observe = rpg_progress(request);
    let report = wolf_rs::apply::apply_to_copy_with_progress(data, &tx.staging_path, &|percent| {
        observe(rpgmv_rs::Progress::Percent(percent));
        runtime.throw_if_aborted(Some("wolf-apply-copy"))
    })?;
    runtime.throw_if_aborted(Some("wolf-apply-copy"))?;
    for skipped in report.skipped {
        observe(rpgmv_rs::Progress::Warning(&format!(
            "wolf apply skipped: {} - {}",
            skipped.source_file, skipped.reason
        )));
    }
    tx.commit(vec![])?;
    result["artifacts"] = json!([output]);
    result["stats"] = json!({"entries":report.applied});
    Ok(())
}

fn loose_script_engine(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> OpResult<()> {
    let gdevelop = detected.format == "gdevelop";
    let project = if gdevelop {
        paths::gdevelop_project_root(detected)
    } else {
        paths::tyrano_project_root(detected)
    };
    let output = output_path(
        request,
        project.parent().unwrap_or(&project).join("Completed"),
    );
    let mut tx = super::transaction(request, &output, runtime)?;
    // Each service creates its own output directory. The outer transaction owns publication.
    fs::remove_dir(&tx.staging_path).map_err(internal)?;
    let report = if gdevelop {
        gdevelop_rs::service::apply_to_copy(
            &project,
            &tx.staging_path,
            false,
            request["options"]["experimentalGdevelopCodeStrings"] == true,
        )?
    } else {
        tyrano_validation_rs::apply_to_copy(&project, &tx.staging_path, false)?
    };
    tx.commit(vec![])?;
    result["artifacts"] = json!([output]);
    result["stats"] = json!({"files":report["appliedFiles"], "entries":report["appliedEntries"]});
    if gdevelop {
        result["stats"]["approvedCodeFiles"] =
            json!(report["approvedCodeFiles"].as_array().map_or(0, Vec::len));
    }
    result["validation"] = report["validation"].clone();
    Ok(())
}

pub fn handle(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
) -> OpResult<()> {
    match detected.format.as_str() {
        "rpgmv" | "rpgmz" => loose_rpg(request, detected, result, runtime)?,
        "wolf" | "tyrano" | "gdevelop" => {
            if request["options"]["translationDirectory"].is_string() {
                return Err(OperationError::new(
                    err::NOT_IMPLEMENTED,
                    "translationDirectory 자동 조립은 RPG MV/MZ만 지원합니다",
                    None,
                ));
            }
            if detected.format == "wolf" {
                loose_wolf(request, detected, result, runtime)?;
            } else {
                loose_script_engine(request, detected, result, runtime)?;
            }
        }
        _ => {
            return Err(OperationError::new(
                err::NOT_IMPLEMENTED,
                format!(
                    "현재 엔진 프로파일은 진단만 지원합니다: {}",
                    detected.format
                ),
                Some(json!({"format":detected.format})),
            ))
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_dictionary_publishes_workspace_with_output_and_preserves_it_on_failure() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("game/www/data");
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/rpgmv-basic/www/data");
        super::super::copy_tree(&fixture, &data, &[]).unwrap();
        rpgmv_rs::extract::extract(&json!({"dir":data,"ext_note":true})).unwrap();

        let directory = root.path().join("translations");
        fs::create_dir(&directory).unwrap();
        let dictionary = directory.join("Actors_trans.json");
        fs::write(&dictionary, r#"{"Actors.json#1.name":"Translated actor"}"#).unwrap();
        let output = root.path().join("output");
        let request = json!({"projectPath":data,"outputPath":output,"options":{"translationDirectory":directory,"force":true}});
        let runtime = OperationRuntime::new(None).unwrap();
        let mut result = json!({"warnings":[]});
        let actor_path = data.join("Actors.json");
        let original = fs::read(&actor_path).unwrap();
        apply_loose_dictionary(&request, &data, &directory, &mut result, &runtime).unwrap();
        assert_eq!(result["stats"]["patched"], 1);
        assert_eq!(result["stats"]["dictionary"]["selected"], 1);
        let translated = fs::read(output.join("data/Actors.json")).unwrap();
        let text = fs::read(data.join("Extract/Actors.txt")).unwrap();
        let saved_mapping = fs::read(data.join(".extracteddata")).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&translated).unwrap()[1]["name"],
            "Translated actor"
        );
        assert!(std::str::from_utf8(&text)
            .unwrap()
            .contains("Translated actor"));
        assert_eq!(fs::read(&actor_path).unwrap(), original);

        fs::write(&dictionary, r#"{"Actors.json#1.name":"Another name"}"#).unwrap();
        fs::write(data.join("Backup/Actors.json"), b"{invalid").unwrap();
        let error =
            apply_loose_dictionary(&request, &data, &directory, &mut result, &runtime).unwrap_err();
        assert_eq!(error.code, err::MAPPING_CORRUPT);
        assert_eq!(fs::read(data.join("Extract/Actors.txt")).unwrap(), text);
        assert_eq!(
            fs::read(data.join(".extracteddata")).unwrap(),
            saved_mapping
        );
        assert_eq!(
            fs::read(output.join("data/Actors.json")).unwrap(),
            translated
        );
        assert_eq!(fs::read(actor_path).unwrap(), original);
    }
}
