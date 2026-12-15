use crate::Detected;
use core_policy_rs::{
    path_safety::{is_within_path, normalize_lexical, resolve_lexical},
    types::{error_codes, OperationError},
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn engine_roots(detected: &Detected) -> (&Path, PathBuf) {
    let (root, engine) = match &detected.container {
        Some(c) => (Path::new(&c.root_path), c.engine.root.as_str()),
        None => (detected.data_dir.parent().unwrap_or(Path::new(".")), ""),
    };
    (root, normalize_lexical(&root.join(engine)))
}

pub fn gdevelop_project_root(detected: &Detected) -> PathBuf {
    let (root, candidate) = engine_roots(detected);
    if candidate.join("data.js").exists() || candidate.join("www/data.js").exists() {
        candidate
    } else {
        root.to_owned()
    }
}

pub fn tyrano_project_root(detected: &Detected) -> PathBuf {
    let (root, candidate) = engine_roots(detected);
    let is_data = |dir: &Path| {
        dir.file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("data"))
            && dir.join("scenario").exists()
    };
    if is_data(&candidate) {
        return candidate.parent().unwrap_or(root).to_owned();
    }
    if candidate.join("data/scenario").exists() {
        return candidate;
    }
    if is_data(&detected.data_dir) {
        return detected.data_dir.parent().unwrap_or(root).to_owned();
    }
    root.to_owned()
}

pub fn extraction_workspace_path(detected: &Detected) -> PathBuf {
    match detected.format.as_str() {
        "gdevelop" => gdevelop_project_root(detected).join("_Extract"),
        "rpgmv" | "rpgmz" => normalize_lexical(&detected.data_dir.join("Extract")),
        _ => normalize_lexical(&detected.data_dir.join("_Extract")),
    }
}

pub fn patch_workspace_path(detected: &Detected) -> PathBuf {
    if detected.format == "tyrano" {
        tyrano_project_root(detected).join("data").join("_Extract")
    } else {
        extraction_workspace_path(detected)
    }
}

pub fn paths_overlap(left: &Path, right: &Path) -> bool {
    is_within_path(left, right) || is_within_path(right, left)
}

pub fn resolve_container_output_path(
    request: &Value,
    source_root: &Path,
) -> Result<PathBuf, OperationError> {
    let source = resolve_lexical(source_root);
    let output = match request["outputPath"].as_str() {
        Some(path) => resolve_lexical(Path::new(path)),
        None => {
            let mut name = source.file_name().unwrap_or_default().to_owned();
            name.push("_tsukuru");
            source.with_file_name(name)
        }
    };
    let conflict = |message: &str| {
        OperationError::new(
            error_codes::OUTPUT_CONFLICT,
            message,
            Some(json!({"outputPath":output})),
        )
    };
    if paths_overlap(&source, &output) {
        return Err(conflict("컨테이너 출력은 원본 경로 바깥이어야 합니다"));
    }
    if output.exists() && request["options"]["force"] != true {
        return Err(conflict("출력 경로가 이미 존재합니다"));
    }
    Ok(output)
}
