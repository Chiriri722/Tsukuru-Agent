use super::{
    archive, copy_tree,
    engines::{self, ContainerEnginePaths},
    internal, output_path, probe, transaction, warn, with_temp, working, Detected, Op,
    OperationRuntime,
};
use container_rs::{
    operations::{extract_container, pack_container},
    provenance::{create_container_provenance, ContainerProvenance, CONTAINER_PROVENANCE_FILE},
    types::ContainerInfo,
};
use core_policy_rs::{
    path_safety::relative_path_string,
    types::{error_codes as code, OperationError},
};
use core_runtime_rs::{
    rpg_translation_pack::{sha256_file_stream, RpgTranslationPack},
    runtime_diagnostics::inspect_electron_runtime,
};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) enum Workspace<'a> {
    Working(&'a ContainerProvenance),
    Compact {
        data: &'a Path,
        pack: &'a RpgTranslationPack,
    },
}

fn resolve(request: &Value, detected: &Detected, workspace: &Workspace<'_>) -> Op<ContainerInfo> {
    if !matches!(detected.format.as_str(), "rpgmv" | "rpgmz" | "gdevelop") {
        return Err(OperationError::new(
            code::FORMAT_MISMATCH,
            "ASAR 작업본의 지원 엔진을 판별할 수 없습니다",
            Some(json!({"format":detected.format})),
        ));
    }
    let source = archive::source(request, "ASAR")?;
    let info = archive::inspect(Path::new(source))?;
    if info.container_type != "electron-asar"
        || info.archive.is_none()
        || info.archive_path.is_none()
    {
        return Err(OperationError::new(
            code::FORMAT_MISMATCH,
            "containerSourcePath에서 Electron app.asar를 찾지 못했습니다",
            Some(json!({"sourcePath":source})),
        ));
    }
    let a = archive::archive(&info)?;
    if a.invalid_entry_count > 0 && request["options"]["experimentalMalformedAsarRepack"] != true {
        return Err(OperationError::new(code::EXPERIMENTAL_FEATURE_DISABLED,"비정상 ASAR metadata를 제외한 재패키징은 options.experimentalMalformedAsarRepack=true가 필요합니다",Some(json!({"invalidEntryCount":a.invalid_entry_count}))));
    }
    match workspace {
        Workspace::Compact { pack, .. }
            if Some(a.sha256.as_str()) != pack.source.archive_sha256.as_deref()
                || Some(archive::relative(&info)?.as_str())
                    != pack.source.archive_path.as_deref()
                || info.engine.engine_type != pack.engine
                || info.engine.root != pack.source.engine_root =>
        {
            return Err(OperationError::new(
                code::SOURCE_CHANGED,
                "재연결 후 원본 ASAR가 변경되었습니다",
                None,
            ));
        }
        Workspace::Working(prov) => archive::validate_source(&info, prov)?,
        _ => {}
    }
    Ok(info)
}

fn install_host(
    info: &ContainerInfo,
    staged: &Path,
    out: &Path,
    prov: &ContainerProvenance,
) -> Op<PathBuf> {
    let archive = archive::archive_path(info)?;
    let external = info
        .unpacked_path
        .as_deref()
        .map(Path::new)
        .filter(|p| p.exists());
    let mut excluded = vec![archive.to_owned()];
    if let Some(path) = external {
        excluded.push(path.to_owned());
    }
    copy_tree(Path::new(&info.root_path), out, &excluded)?;
    let destination = out.join(&prov.archive_relative_path);
    pack_container(info, staged, &destination).map_err(internal)?;
    if let Some(path) = external {
        let excluded: Vec<_> = archive::archive(info)?
            .unpacked_entries
            .iter()
            .map(|entry| path.join(entry))
            .collect();
        let mut target = destination.as_os_str().to_owned();
        target.push(".unpacked");
        copy_tree(path, Path::new(&target), &excluded)?;
    }
    Ok(destination)
}

pub(super) fn apply(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
    workspace: Workspace<'_>,
    observer: &rpgmv_rs::Observer<'_>,
) -> Op<()> {
    let info = resolve(request, detected, &workspace)?;
    let working = working(request)?;
    let output = output_path(request, Path::new(&info.root_path), &working)?;
    with_temp(
        "tsukuru-agent-pack-",
        "ASAR 재포장 임시 경로",
        result,
        |temp, result| {
            let staged = temp.join("pack");
            let mut tx = transaction(request, &output, runtime)?;
            let regenerated;
            let (prov, compact_data) = match workspace {
                Workspace::Working(prov) => {
                    archive::copy_working(&working, &staged, prov)?;
                    archive::verify_protected(&staged, &temp.join("original"), &info, prov)?;
                    (prov, None)
                }
                Workspace::Compact { data, .. } => {
                    extract_container(&info, &staged).map_err(internal)?;
                    regenerated = create_container_provenance(&info, &staged)?;
                    (&regenerated, Some(data))
                }
            };
            let before = archive::snapshot(&staged)?;
            let paths = ContainerEnginePaths {
                relative_root: &prov.engine.root,
                engine_root: &staged.join(&prov.engine.root),
                working_root: &working.join(&prov.engine.root),
                output: &temp.join("output"),
                compact_data,
            };
            let applied = engines::apply_container_engine(
                request, detected, result, runtime, &paths, observer,
            )?;
            let marker = staged.join(CONTAINER_PROVENANCE_FILE);
            if marker.exists() {
                fs::remove_file(marker).map_err(internal)?;
            }
            let diff = archive::changes(
                &before,
                &staged,
                &applied.approved,
                "apply 과정에서 보호 스크립트가 변경되었습니다",
            )?;
            let dest = install_host(&info, &staged, &tx.staging_path, prov)?;
            let verified = archive::verify(&dest, prov)?;
            let mut diag =
                inspect_electron_runtime(&tx.staging_path, &dest, &prov.archive_relative_path);
            if diag.blocked {
                return Err(OperationError::new(
                    code::RUNTIME_INTEGRITY,
                    diag.block_reason
                        .as_deref()
                        .unwrap_or("Electron 런타임 무결성 검증에 실패했습니다"),
                    Some(json!(diag)),
                ));
            }
            if request["options"]["launchProbe"] == true {
                probe::run(request, &mut diag, &tx.staging_path, &dest, runtime, result)?;
            }
            let archive_path = archive::archive_path(&info)?;
            if sha256_file_stream(archive_path).map_err(internal)? != prov.archive_sha256 {
                return Err(OperationError::new(
                    code::SOURCE_CHANGED,
                    "작업 도중 원본 ASAR가 변경되었습니다",
                    Some(json!({"source":archive_path})),
                ));
            }
            runtime.throw_if_aborted(Some("apply-asar-commit"))?;
            tx.commit(vec![])?;
            let remap = |s: &str| {
                output
                    .join(relative_path_string(&tx.staging_path, Path::new(s)))
                    .to_string_lossy()
                    .into_owned()
            };
            diag.executable = diag.executable.as_deref().map(remap);
            for path in &mut diag.executable_candidates {
                *path = remap(path);
            }
            if let (Some(executable), Some(launch)) = (&diag.executable, &mut diag.launch_probe) {
                launch["executable"] = json!(executable);
            }
            archive::result_fields(result, prov, &verified, &diff, &output)?;
            result["runtime"] = json!(diag);
            if !applied.validation.is_null() {
                result["validation"] = applied.validation;
            }
            let mut stats =
                json!({"files":applied.files,"entries":archive::archive(&verified)?.file_count});
            if let Some(ms) = applied.elapsed_ms {
                stats["elapsedMs"] = ms.into();
            }
            if let Some(dict) = applied.dictionary {
                stats["patched"] = dict["patched"].clone();
                stats["dictionary"] = dict["dictionary"].clone();
            }
            result["stats"] = stats;
            for message in diag.warnings {
                warn(result, message);
            }
            if request["options"]["launchProbe"] != true {
                warn(result,"Electron fuse·내장 ASAR 해시·코드 서명은 정적으로 검사했지만 실행 프로브는 요청되지 않았습니다");
            }
            if prov.invalid_entry_count > 0 {
                warn(result,format!("원본 ASAR의 잘못된 메타데이터 항목 {}개는 정리된 재포장본에서 제외했습니다",prov.invalid_entry_count));
            }
            Ok(())
        },
    )
}
