use crate::Detected;
use container_rs::{
    inspect::inspect_container,
    types::{ContainerInfo, ContainerLimits},
};
use core_policy_rs::{
    path_safety::normalize_lexical,
    public_error::public_error_message,
    resource_policy::ResourceLimits,
    types::{error_codes as err, OperationError},
};
use core_runtime_rs::rpg_translation_pack::read_rpg_translation_pack;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn has_extension(dir: &Path, ext: &str) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(ext)
        })
}

fn legacy(root: &Path) -> Option<(&'static str, PathBuf)> {
    if root.join("Extract/manifest.json").is_file() && has_extension(&root.join("Backup"), ".json")
    {
        return Some(("rpgmv", root.to_owned()));
    }
    let bases = [root.to_owned(), root.join("www")];
    let formats = [("wolf", ".mps"), ("rpgmv", ".json")];
    for (format, ext) in formats {
        for base in &bases {
            let wolf = format == "wolf" && base.join("Data.wolf").is_file();
            for name in ["data", "Data"] {
                let dir = normalize_lexical(&base.join(name));
                if dir.is_dir() && (wolf || has_extension(&dir, ext)) {
                    return Some((format, dir));
                }
            }
        }
    }
    formats
        .into_iter()
        .find(|(_, ext)| has_extension(root, ext))
        .map(|(format, _)| (format, root.to_owned()))
}

fn data_dir(c: &ContainerInfo) -> PathBuf {
    let root = Path::new(&c.root_path);
    let base = root.join(&c.engine.root);
    let first = normalize_lexical(&base.join("data"));
    if c.container_type == "electron-asar" || first.is_dir() {
        return first;
    }
    [
        base.join("Data"),
        root.join("www").join("data"),
        root.join("www").join("Data"),
    ]
    .into_iter()
    .find(|p| p.is_dir())
    .map(|p| normalize_lexical(&p))
    .unwrap_or(first)
}

pub fn detect_project(
    path: &Path,
    limits: &ContainerLimits,
) -> Result<Option<Detected>, OperationError> {
    if let Some(pack) = read_rpg_translation_pack(path)? {
        return Ok(Some(Detected {
            format: pack.engine.clone(),
            data_dir: path.to_owned(),
            container: None,
            translation_pack: Some(pack),
        }));
    }
    let container = inspect_container(path, limits).map_err(|message| {
        let code = if message.contains("제한 초과") {
            err::RESOURCE_LIMIT_EXCEEDED
        } else {
            err::VERIFY_FAILED
        };
        OperationError::new(
            code,
            public_error_message(
                Some(&message),
                "프로젝트/컨테이너 안전성 검사에 실패했습니다",
            ),
            None,
        )
    })?;
    let (format, data_dir) = if container.engine.engine_type == "unknown" {
        let Some((format, dir)) = legacy(path) else {
            return Ok(None);
        };
        (format.to_owned(), dir)
    } else {
        (container.engine.engine_type.clone(), data_dir(&container))
    };
    Ok(Some(Detected {
        format,
        data_dir,
        container: Some(container),
        translation_pack: None,
    }))
}

pub fn resolve(request: &Value, limits: &ResourceLimits) -> Result<Detected, OperationError> {
    let path = Path::new(request["projectPath"].as_str().unwrap_or_default());
    let details = || Some(json!({"projectPath":path}));
    if !path.exists() {
        return Err(OperationError::new(
            err::PATH_NOT_FOUND,
            "프로젝트 경로가 존재하지 않습니다",
            details(),
        ));
    }
    let container_limits = ContainerLimits {
        max_files: limits
            .max_files
            .map(|v| usize::try_from(v).unwrap_or(usize::MAX)),
        max_bytes: limits.max_input_bytes,
        max_file_bytes: limits.max_file_bytes,
    };
    let detected=detect_project(path,&container_limits)?.ok_or_else(||OperationError::new(err::FORMAT_UNKNOWN,
        "프로젝트 포맷을 판별할 수 없습니다(data 폼더의 .json/.mps 또는 Data.wolf를 찾지 못했습니다)",details()))?;
    let requested = request["format"].as_str().unwrap_or("auto");
    let actual = detected.format.as_str();
    let compatible = matches!(
        (requested, actual),
        ("auto", _) | ("rpgmv" | "rpgmz-electron", "rpgmz") | ("gdevelop-electron", "gdevelop")
    ) || requested == actual
        || (requested == "nwjs-webgame"
            && detected
                .container
                .as_ref()
                .is_some_and(|c| c.container_type == "nwjs-package"));
    if !compatible {
        return Err(OperationError::new(
            err::FORMAT_MISMATCH,
            format!("요청 포맷({requested})과 실제 포맷({actual})이 다릅니다"),
            Some(json!({"detected":detected})),
        ));
    }
    if !matches!(
        actual,
        "rpgmv" | "rpgmz" | "gdevelop" | "tyrano" | "wolf" | "nwjs"
    ) {
        return Err(OperationError::new(
            err::FORMAT_UNKNOWN,
            format!("지원되는 엔진 프로파일을 찾을 수 없습니다: {actual}"),
            None,
        ));
    }
    Ok(detected)
}
