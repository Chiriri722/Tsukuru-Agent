mod plan;
mod translation;

pub use plan::{load_plan, read_data_path, set_data_path, ApplyPlan, Bucket, Entry};
pub use translation::{parse_rpg_message_csv, plan_translations, Translation};

use core_policy_rs::{
    js_json,
    path_safety::{
        find_linked_path_component, is_within_path, resolve_contained_path_without_links,
        resolve_lexical,
    },
    translation_lint::{assert_translation_quality, translation_quality_summary},
    types::{error_codes as err, OperationError},
};
use core_runtime_rs::{
    operation_runtime::{throw_if_aborted, CancellationToken},
    workspace_transaction::WorkspaceTransaction,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;

type OpResult<T> = Result<T, OperationError>;

fn corrupt(message: impl Into<String>, details: Option<Value>) -> OperationError {
    OperationError::new(err::MAPPING_CORRUPT, message, details)
}
fn io_error(error: impl std::fmt::Display) -> OperationError {
    OperationError::new(err::INTERNAL, error.to_string(), None)
}

fn child(root: &Path, relative: &str, label: &str) -> OpResult<PathBuf> {
    let fail = |why: &str| {
        corrupt(
            format!("{label} 경로가 작업 루트를 벗어나거나 링크를 통과합니다"),
            Some(json!({"root":root,"relativePath":relative,"reason":why})),
        )
    };
    let target = resolve_contained_path_without_links(root, Some(relative)).map_err(fail)?;
    if find_linked_path_component(root)
        .map_err(io_error)?
        .is_some()
    {
        return Err(fail("linked"));
    }
    Ok(target)
}

pub fn assert_output_safe(data_dir: &Path, output_dir: &Path) -> OpResult<()> {
    let data = resolve_lexical(data_dir);
    let output = resolve_lexical(output_dir);
    let game = data
        .parent()
        .ok_or_else(|| corrupt("RPG game 경로가 올바르지 않습니다", None))?;
    let protected = [
        "Extract",
        "Backup",
        ".extracteddata",
        "Extract_img",
        "Extract_audio",
    ]
    .iter()
    .map(|name| data.join(name))
    .chain(
        ["js", "img", "audio", "fonts", "movies", "icon", "save"]
            .iter()
            .map(|name| game.join(name)),
    );
    if is_within_path(&output, &data) || protected.into_iter().any(|p| is_within_path(&p, &output))
    {
        return Err(OperationError::new(
            err::OUTPUT_CONFLICT,
            "RPG 출력 경로는 원본 data·runtime·media 또는 추출 작업 파일과 겹칠 수 없습니다",
            Some(json!({"dataDir":data,"outputDir":output})),
        ));
    }
    Ok(())
}

fn write_outputs(
    plan: &ApplyPlan,
    completed: &Path,
    originals: &HashMap<String, String>,
    yaml: bool,
    pretty: bool,
    token: &CancellationToken,
) -> OpResult<Vec<PathBuf>> {
    let mut outputs = Vec::with_capacity(plan.backups.len());
    let game_root = plan
        .data_root
        .parent()
        .ok_or_else(|| corrupt("RPG game 경로가 올바르지 않습니다", None))?;
    let data_dir = completed.join("data");
    let js_dir = completed.join("js");
    fs::create_dir(&data_dir).map_err(io_error)?;
    fs::create_dir(&js_dir).map_err(io_error)?;
    for (name, value) in &plan.backups {
        throw_if_aborted(token, Some("rpg-apply-write"))?;
        let compact = js_json::stringify(value);
        let unchanged = originals.get(name) == Some(&compact);
        let output = match name.as_str() {
            "ext_plugins.json" => {
                let path = child(&js_dir, "plugins.js", "RPG plugins 출력")?;
                let source = child(game_root, "js/plugins.js", "RPG plugins 원본")?;
                if unchanged
                    && plan
                        .data_root
                        .file_name()
                        .is_some_and(|s| s.eq_ignore_ascii_case("data"))
                    && source.is_file()
                    && crate::validation::can_preserve_plugin_source(
                        &String::from_utf8_lossy(&fs::read(&source).map_err(io_error)?),
                        &compact,
                        plan,
                    )
                {
                    fs::copy(source, &path).map_err(io_error)?;
                } else {
                    fs::write(&path, format!("var $plugins = {compact};")).map_err(io_error)?;
                }
                path
            }
            "ExternMsgcsv.json" => {
                let path = child(&data_dir, "ExternMessage.csv", "RPG 외부 메시지 출력")?;
                fs::write(&path, translation::pack_extern_msg(value)?).map_err(io_error)?;
                path
            }
            _ => {
                if yaml {
                    let path = child(&data_dir, &format!("{name}.yaml"), "RPG YAML 출력")?;
                    fs::write(&path, crate::formats::dump_yaml(value)?).map_err(io_error)?;
                    path
                } else {
                    let path = child(&data_dir, name, "RPG JSON 출력")?;
                    if unchanged {
                        let backup = child(&plan.backup_root, name, "RPG Backup 원본")?;
                        fs::copy(backup, &path).map_err(io_error)?;
                    } else {
                        fs::write(
                            &path,
                            if pretty {
                                js_json::pretty(value, 4)
                            } else {
                                compact
                            },
                        )
                        .map_err(io_error)?;
                    }
                    path
                }
            }
        };
        outputs.push(output);
    }
    Ok(outputs)
}

pub fn apply(options: &Value) -> OpResult<Value> {
    apply_with_token(options, &CancellationToken::new())
}

pub fn apply_with_token(options: &Value, token: &CancellationToken) -> OpResult<Value> {
    apply_with_context(options, token, &|_| {})
}

pub fn apply_with_context(
    options: &Value,
    token: &CancellationToken,
    observer: &crate::Observer<'_>,
) -> OpResult<Value> {
    let started = Instant::now();
    throw_if_aborted(token, Some("rpg-apply-start"))?;
    let dir = options["dir"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| {
            OperationError::new(err::REQUEST_INVALID, "RPG data 디렉터리가 필요합니다", None)
        })?;
    let dir_path = Path::new(dir);
    if !dir_path.join("Extract").exists() {
        return Err(OperationError::new(
            err::PATH_NOT_FOUND,
            "Extract 폴더가 존재하지 않습니다",
            Some(json!({"dir":dir})),
        ));
    }
    if !dir_path.join(".extracteddata").exists() {
        return Err(OperationError::new(
            err::PATH_NOT_FOUND,
            ".extracteddata 파일이 존재하지 않습니다",
            Some(json!({"dir":dir})),
        ));
    }
    let mut plan = load_plan(dir_path)?;
    let originals: HashMap<_, _> = plan
        .backups
        .iter()
        .map(|(file, value)| (file.clone(), js_json::stringify(value)))
        .collect();
    let instant = options["instantapply"] == true;
    let completed = match options["outputDir"].as_str() {
        Some(out) => resolve_lexical(Path::new(out)),
        None => plan.data_root.join("Completed"),
    };
    if !instant {
        assert_output_safe(&plan.data_root, &completed)?;
    }
    throw_if_aborted(token, Some("rpg-apply-plan"))?;
    let (translations, quality) = plan_translations(
        &plan,
        options["isComment"] == true,
        options["autoline"] == true,
        None,
    )?;
    assert_translation_quality(&quality)?;
    for (i, item) in translations.iter().enumerate() {
        throw_if_aborted(token, Some("rpg-apply-file"))?;
        let backup = plan
            .backups
            .get_mut(&item.file)
            .ok_or_else(|| corrupt("RPG Backup 원본이 없습니다", None))?;
        set_data_path(backup, &item.entry.data_path, &item.text).map_err(|e| {
            OperationError::new(
                e.code,
                e.message,
                Some(translation::context(
                    &plan.buckets[item.bucket_index],
                    &item.entry,
                )),
            )
        })?;
        if translations
            .get(i + 1)
            .is_none_or(|next| next.bucket_index != item.bucket_index)
        {
            observer(crate::Progress::Percent(
                (i + 1) as f64 / translations.len() as f64 * 100.0,
            ));
        }
    }
    if let Some(warning) = translation_quality_summary(&quality) {
        observer(crate::Progress::Warning(&warning));
    }
    throw_if_aborted(token, Some("rpg-apply-write"))?;
    let force = options["force"].as_bool().unwrap_or(true);
    // Legacy installation uses the same isolated staging and validation as a copy.
    let target = if instant {
        plan.data_root
            .join(format!(".tsukuru-instant-{}", Uuid::new_v4()))
    } else {
        completed.clone()
    };
    let mut tx = WorkspaceTransaction::new(&target, !instant && force, Some(token.clone()))?;
    let yaml = options["useYaml"] == true;
    let pretty = options["settings"]["JsonChangeLine"] == true;
    let staged = write_outputs(&plan, &tx.staging_path, &originals, yaml, pretty, token)?;
    for area in ["img", "audio"] {
        crate::formats::encrypt_dir_with_context(
            &plan.data_root,
            area,
            false,
            Some(&tx.staging_path),
            token,
            observer,
        )?;
    }
    throw_if_aborted(token, Some("rpg-apply-validate"))?;
    let validation = crate::validation::validate_output(
        &plan,
        &tx.staging_path,
        &originals,
        &translations,
        yaml,
    )?;
    throw_if_aborted(token, Some("rpg-apply-commit"))?;
    let files = if instant {
        let installed = crate::validation::publish_legacy_output(&plan, &tx.staging_path, yaml)?;
        staged
            .iter()
            .map(|p| {
                installed
                    .get(p)
                    .cloned()
                    .ok_or_else(|| io_error("missing published RPG artifact"))
            })
            .collect::<OpResult<Vec<_>>>()?
    } else {
        tx.commit(Vec::new())?;
        staged
            .iter()
            .map(|file| {
                file.strip_prefix(&tx.staging_path)
                    .map(|p| completed.join(p))
                    .map_err(io_error)
            })
            .collect::<OpResult<Vec<_>>>()?
    };
    Ok(
        json!({"dir":dir,"extractedFiles":[],"appliedFiles":files,"textBytes":0,
        "elapsedMs":started.elapsed().as_secs_f64()*1000.0,"translationQuality":quality,"validation":validation}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pre_cancelled_apply_preserves_existing_output() {
        let temp = std::env::temp_dir().join(format!("tsukuru-rpg-cancel-{}", Uuid::new_v4()));
        fs::create_dir(&temp).unwrap();
        fs::write(temp.join("prior"), b"retained").unwrap();
        let token = CancellationToken::new();
        token.cancel(None);
        let err = apply_with_token(&json!({"dir":temp.join("data"),"outputDir":temp}), &token)
            .unwrap_err();
        assert_eq!(
            err.code,
            core_policy_rs::types::error_codes::OPERATION_CANCELLED
        );
        assert_eq!(fs::read(temp.join("prior")).unwrap(), b"retained");
        fs::remove_dir_all(temp).unwrap();
    }
}
