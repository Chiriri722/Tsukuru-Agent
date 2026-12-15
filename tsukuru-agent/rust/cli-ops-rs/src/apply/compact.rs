use super::{
    archive, asar, copy_tree,
    engines::{self, ContainerEnginePaths},
    internal, output_path, transaction, with_temp, working, Detected, Op, OperationRuntime,
};
use crate::pack::{assert_rpg_pack_source_unchanged, prepare_rpg_translation_pack};
use core_policy_rs::types::{error_codes as code, OperationError};
use core_runtime_rs::rpg_translation_pack::RpgTranslationPack;
use serde_json::{json, Value};
use std::{collections::HashSet, path::Path};
use tyrano_validation_rs::shared::diff_file_maps;

pub(super) fn apply(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
    pack: &RpgTranslationPack,
) -> Op<()> {
    let options = &request["options"];
    let source = options["containerSourcePath"]
        .as_str()
        .filter(|x| !x.trim().is_empty());
    let output = request["outputPath"].as_str().filter(|x| !x.is_empty());
    let (Some(source), Some(_)) = (source, output) else {
        return Err(OperationError::new(
            code::REQUEST_INVALID,
            "번역 작업팩 apply에는 원본 containerSourcePath와 별도 outputPath가 필요합니다",
            None,
        ));
    };
    if options["useYaml"] == true {
        return Err(OperationError::new(
            code::REQUEST_INVALID,
            "번역 작업팩의 게임 복사본 적용은 JSON 출력만 지원합니다",
            None,
        ));
    }
    let info = archive::inspect(Path::new(source))?;
    if info.container_type != pack.source.source_type
        || info.engine.engine_type != pack.engine
        || info.engine.root != pack.source.engine_root
        || (info.archive.is_some()
            && (pack.source.archive_sha256.as_deref() != Some(&archive::archive(&info)?.sha256)
                || pack.source.archive_path.as_deref() != Some(&archive::relative(&info)?)))
    {
        return Err(OperationError::new(
            code::SOURCE_CHANGED,
            "지정한 원본이 번역 작업팩과 일치하지 않습니다",
            None,
        ));
    }
    let root = Path::new(&info.root_path);
    let working = working(request)?;
    let output = output_path(request, root, &working)?;
    if info.container_type != "electron-asar" && options["launchProbe"] == true {
        return Err(OperationError::new(
            code::NOT_IMPLEMENTED,
            "격리 실행 프로브는 Electron ASAR에서만 지원합니다",
            None,
        ));
    }
    with_temp(
        "tsukuru-rpg-reconnect-",
        "번역 작업팩 재연결 임시 경로",
        result,
        |stage, result| {
            let observer = crate::rpg_progress(request);
            let (data_dir, prepared, _) =
                prepare_rpg_translation_pack(&info, &pack.extraction, stage, runtime, &observer)?;
            if &prepared != pack {
                return Err(OperationError::new(
                    code::SOURCE_CHANGED,
                    "작업팩 원문/매핑이 현재 원본에서 재생성한 결과와 일치하지 않습니다",
                    None,
                ));
            }
            if info.container_type == "electron-asar" {
                return asar::apply(
                    request,
                    detected,
                    result,
                    runtime,
                    asar::Workspace::Compact {
                        data: &data_dir,
                        pack,
                    },
                    &observer,
                );
            }
            let mut tx = transaction(request, &output, runtime)?;
            let before = archive::snapshot(root)?;
            copy_tree(root, &tx.staging_path, &[])?;
            let paths = ContainerEnginePaths {
                relative_root: &info.engine.root,
                engine_root: &tx.staging_path.join(&info.engine.root),
                working_root: &working,
                output: &stage.join("output"),
                compact_data: Some(&data_dir),
            };
            let applied = engines::apply_container_engine(
                request, detected, result, runtime, &paths, &observer,
            )?;
            let diff = archive::changes(
                &before,
                &tx.staging_path,
                &applied.approved,
                "보호된 RPG 스크립트가 변경되었습니다",
            )?;
            assert_rpg_pack_source_unchanged(&info, &pack.source)?;
            if diff_file_maps(&before, &archive::snapshot(root)?, &HashSet::new()).files_changed > 0
            {
                return Err(OperationError::new(
                    code::SOURCE_CHANGED,
                    "적용 중 원본 게임 파일이 변경되었습니다",
                    None,
                ));
            }
            runtime.throw_if_aborted(Some("compact-apply-commit"))?;
            tx.commit(vec![])?;
            result["artifacts"] = json!([output]);
            result["change"] = serde_json::to_value(diff).map_err(internal)?;
            result["validation"] = applied.validation;
            result["stats"] =
                json!({"files":applied.files,"elapsedMs":applied.elapsed_ms.unwrap_or(0)});
            result["ok"] = true.into();
            Ok(())
        },
    )
}
