use super::{
    archive, copy_tree, internal, output_path, transaction, with_temp, working, Detected, Op,
    OperationRuntime,
};
use container_rs::{
    archive_policy::normalize_archive_entry, operations::pack_container,
    provenance::ContainerProvenance,
};
use core_policy_rs::types::{error_codes as code, OperationError};
use serde_json::{json, Value};
use std::{collections::HashSet, path::Path};

pub(super) fn apply(
    request: &Value,
    detected: &Detected,
    result: &mut Value,
    runtime: &OperationRuntime,
    prov: &ContainerProvenance,
) -> Op<()> {
    if detected.format != "gdevelop" || prov.engine.engine_type != "gdevelop" {
        return Err(OperationError::new(
            code::FORMAT_MISMATCH,
            "NW.js 작업본은 현재 GDevelop 엔진만 적용할 수 있습니다",
            Some(json!({"format":detected.format})),
        ));
    }
    let source = archive::source(request, "NW.js")?;
    let info = archive::inspect(Path::new(source))?;
    if info.container_type != "nwjs-package"
        || info.archive.is_none()
        || info.archive_path.is_none()
        || info.package_path.is_none()
    {
        return Err(OperationError::new(
            code::FORMAT_MISMATCH,
            "containerSourcePath에서 package.nw를 찾지 못했습니다",
            Some(json!({"sourcePath":source})),
        ));
    }
    let options = &request["options"];
    let has = |f: &str| info.engine.features.iter().any(|s| s == f);
    if has("nwjs-directory-form") && options["experimentalNwDirectory"] != true {
        return Err(OperationError::new(
            code::EXPERIMENTAL_FEATURE_DISABLED,
            "directory-form package.nw 적용은 options.experimentalNwDirectory=true가 필요합니다",
            None,
        ));
    }
    if has("nwjs-appended-zip") {
        if options["experimentalNwAppendedZip"] != true {
            return Err(OperationError::new(
                code::EXPERIMENTAL_FEATURE_DISABLED,
                "appended ZIP NW.js 적용은 options.experimentalNwAppendedZip=true가 필요합니다",
                None,
            ));
        }
        let appended = archive::archive(&info)?.appended_zip.as_ref();
        if !appended.is_some_and(|a| a.safe_to_repack) {
            return Err(OperationError::new(
                code::EXPERIMENTAL_FEATURE_UNSAFE,
                appended
                    .and_then(|a| a.reason.as_deref())
                    .unwrap_or("appended ZIP NW.js 실행 파일은 안전하게 변경할 수 없습니다"),
                None,
            ));
        }
    }
    archive::validate_source(&info, prov)?;
    let working = working(request)?;
    let source_root = Path::new(&info.root_path);
    let output = output_path(request, source_root, &working)?;
    with_temp(
        "tsukuru-agent-nw-pack-",
        "NW.js 적용 임시 경로",
        result,
        |temp, result| {
            let mut tx = transaction(request, &output, runtime)?;
            let staged = temp.join("archive-working");
            archive::copy_working(&working, &staged, prov)?;
            archive::verify_protected(&staged, &temp.join("original"), &info, prov)?;
            let engine = staged.join(&prov.engine.root);
            let extract = working.join(&prov.engine.root).join("_Extract");
            if !extract.exists() {
                return Err(OperationError::new(
                    code::PATH_NOT_FOUND,
                    "NW.js GDevelop 작업본에 _Extract가 없습니다",
                    Some(json!({"extractArtifacts":extract})),
                ));
            }
            copy_tree(&extract, &engine.join("_Extract"), &[])?;
            let before = archive::snapshot(&staged)?;
            let completed = temp.join("engine-output");
            let applied = gdevelop_rs::service::prepare_archive_overlay(
                &engine,
                &completed,
                options["experimentalGdevelopCodeStrings"] == true,
            )?;
            super::engines::overlay(&completed, &engine)?;
            std::fs::remove_dir_all(engine.join("_Extract")).map_err(internal)?;
            let approved: HashSet<_> = applied["approvedCodeFiles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|p| normalize_archive_entry(&format!("{}/{p}", prov.engine.root)))
                .collect();
            let diff = archive::changes(
                &before,
                &staged,
                &approved,
                "NW.js apply 과정에서 보호 스크립트가 변경되었습니다",
            )?;
            let archive_path = archive::archive_path(&info)?;
            // Copy the host installation while leaving a vacant destination for pack_container.
            copy_tree(source_root, &tx.staging_path, &[archive_path.to_owned()])?;
            let destination = tx.staging_path.join(&prov.archive_relative_path);
            pack_container(&info, &staged, &destination).map_err(internal)?;
            let verified = archive::verify(&destination, prov)?;
            if archive::inspect(archive_path)?
                .archive
                .as_ref()
                .map(|a| &a.sha256)
                != Some(&prov.archive_sha256)
            {
                return Err(OperationError::new(
                    code::SOURCE_CHANGED,
                    "작업 도중 원본 package.nw가 변경되었습니다",
                    Some(json!({"source":archive_path})),
                ));
            }
            runtime.throw_if_aborted(Some("apply-nw-commit"))?;
            tx.commit(vec![])?;
            archive::result_fields(result, prov, &verified, &diff, &output)?;
            result["validation"] = applied["validation"].clone();
            result["stats"] =
                json!({"files":applied["appliedFiles"],"entries":applied["appliedEntries"]});
            Ok(())
        },
    )
}
