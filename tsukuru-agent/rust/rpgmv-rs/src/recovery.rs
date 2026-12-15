use core_policy_rs::{
    js_json,
    manifest::{build_rpg_manifest, sha256_text, MANIFEST_FILE},
    path_safety::{
        find_linked_path_component, is_symlink_or_reparse, normalize_lexical,
        resolve_contained_path_without_links,
    },
    types::{error_codes as codes, OperationError},
};
use core_runtime_rs::atomic::atomic_write_file;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

type Result<T> = std::result::Result<T, OperationError>;

fn corrupt(message: impl Into<String>) -> OperationError {
    OperationError::new(codes::MAPPING_CORRUPT, message, None)
}

fn io_error(e: impl std::fmt::Display) -> OperationError {
    OperationError::new(codes::INTERNAL, e.to_string(), None)
}

pub fn resolve_extract_artifact_path(root: &Path, relative: &str) -> Result<PathBuf> {
    resolve_contained_path_without_links(root, Some(relative)).map_err(|reason| {
        let prefix = match reason {
            "linked" => "추출 파일 경로에 심볼릭 링크/정션이 있습니다",
            "outside" => "추출 폴더 밖을 가리키는 경로입니다",
            _ => "안전하지 않은 추출 파일 경로입니다",
        };
        corrupt(format!("{prefix}: {relative}"))
    })
}

fn available_backup(extract: &Path) -> Result<PathBuf> {
    for index in 0..10_000 {
        let file = if index == 0 {
            "manifest.pre-recovery.json".to_owned()
        } else {
            format!("manifest.pre-recovery.{index}.json")
        };
        let path = extract.join(file);
        match fs::symlink_metadata(&path) {
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(path),
            Err(e) => return Err(io_error(e)),
        }
    }
    Err(OperationError::new(
        codes::OUTPUT_CONFLICT,
        "manifest 복구 백업 파일 이름을 확보할 수 없습니다",
        None,
    ))
}

fn old_hashes(bytes: Option<&[u8]>) -> HashMap<String, String> {
    let Some(parsed) = bytes.and_then(|b| serde_json::from_slice::<Value>(b).ok()) else {
        return HashMap::new();
    };
    parsed["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some((
                entry["id"].as_str()?.to_owned(),
                entry["hash"].as_str()?.to_owned(),
            ))
        })
        .collect()
}

fn read_backup(root: &Path, name: &str) -> Result<Value> {
    let path = resolve_extract_artifact_path(root, name)?;
    if !path.exists() {
        return Err(corrupt(format!(
            "Backup 원본 파일을 찾을 수 없습니다: {name}"
        )));
    }
    let metadata = fs::symlink_metadata(&path).map_err(io_error)?;
    if is_symlink_or_reparse(&metadata) || !metadata.is_file() {
        return Err(corrupt(format!(
            "Backup 원본은 링크가 아닌 일반 파일이어야 합니다: {name}"
        )));
    }
    let bytes = fs::read(path).map_err(io_error)?;
    let text = String::from_utf8_lossy(&bytes);
    js_json::parse(text.strip_prefix('\u{feff}').unwrap_or(&text)).map_err(|e| {
        OperationError::new(
            codes::MAPPING_CORRUPT,
            format!("Backup JSON 파싱에 실패했습니다: {name}"),
            Some(json!({"cause":e.to_string()})),
        )
    })
}

pub(super) fn lookup<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .try_fold(value, |current, key| match current {
            Value::Array(array) => key
                .parse::<usize>()
                .ok()
                .filter(|index| index.to_string() == key)
                .and_then(|index| array.get(index)),
            Value::Object(object) => object.get(key),
            _ => None,
        })
}

fn update_hashes(
    manifest: &mut Value,
    data_dir: &Path,
    extract: &Path,
    old: &HashMap<String, String>,
) -> Result<(usize, usize)> {
    let mut ids = HashSet::new();
    let mut backups = HashMap::new();
    let mut texts = HashMap::new();
    let mut changed = 0;
    let entries = manifest["entries"]
        .as_array_mut()
        .expect("manifest builder creates entries");
    for entry in entries {
        let id = entry["id"].as_str().unwrap_or("");
        if !ids.insert(id.to_owned()) {
            return Err(corrupt(format!(
                ".extracteddata에 중복 ID가 있습니다: {id}"
            )));
        }
        let data_path = entry["dataPath"].as_str().unwrap_or("");
        if data_path.encode_utf16().count() > 16_384
            || data_path.contains('\0')
            || data_path
                .split('.')
                .any(|segment| matches!(segment, "" | "__proto__" | "prototype" | "constructor"))
        {
            return Err(corrupt(format!(
                "RPG data path에 금지된 prototype 경로나 빈 세그먼트가 있습니다: {data_path}"
            )));
        }
        let source = entry["sourceFile"].as_str().unwrap_or("");
        let backup = match backups.entry(source.to_owned()) {
            std::collections::hash_map::Entry::Occupied(item) => item.into_mut(),
            std::collections::hash_map::Entry::Vacant(item) => {
                item.insert(read_backup(data_dir, source)?)
            }
        };
        if entry["mv"]["conf"]["isComment"] != true {
            let target = lookup(backup, data_path).ok_or_else(|| {
                corrupt(format!(
                    "Backup JSON에서 RPG data path 대상을 찾을 수 없습니다: {source}#{data_path}"
                ))
            })?;
            if !target.is_string() {
                return Err(corrupt(format!(
                    "Backup JSON의 RPG data path 대상은 문자열이어야 합니다: {source}#{data_path}"
                )));
            }
        }
        let filename = entry["extractFile"].as_str().unwrap_or("");
        let lines: &Vec<String> = match texts.entry(filename.to_owned()) {
            std::collections::hash_map::Entry::Occupied(item) => item.into_mut(),
            std::collections::hash_map::Entry::Vacant(item) => {
                let path = resolve_extract_artifact_path(extract, filename)?;
                if !path.is_file() {
                    return Err(corrupt(format!("추출 텍스트 파일이 없습니다: {filename}")));
                }
                let bytes = fs::read(path).map_err(io_error)?;
                item.insert(
                    String::from_utf8_lossy(&bytes)
                        .split('\n')
                        .map(str::to_owned)
                        .collect(),
                )
            }
        };
        let range = entry["lineStart"]
            .as_u64()
            .zip(entry["lineEnd"].as_u64())
            .filter(|(a, b)| a < b && *b <= lines.len() as u64);
        let (start, end) = range.ok_or_else(|| {
            let pos = |v: &Value| match v {
                Value::Null => "NaN".into(),
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            corrupt(format!(
                "줄 매핑이 손상되었습니다: {id} ({}..{} / {}줄)",
                pos(&entry["lineStart"]),
                pos(&entry["lineEnd"]),
                lines.len()
            ))
        })?;
        let hash = sha256_text(&lines[start as usize..end as usize].join("\n"));
        changed += usize::from(old.get(id) != Some(&hash));
        entry["hash"] = hash.into();
    }
    Ok((texts.len(), changed))
}

// Publish complete bytes without overwriting a name another recovery just claimed.
fn publish_new(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("manifest output has no parent"))?;
    let mut temp = NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.persist_noclobber(target)
        .map(|_| ())
        .map_err(|error| error.error)
}

fn publish(manifest: &Path, data: &[u8], old: Option<&[u8]>, backup: Option<&Path>) -> Result<()> {
    if let Some((bytes, path)) = old.zip(backup) {
        publish_new(path, bytes).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => OperationError::new(
                codes::OUTPUT_CONFLICT,
                "manifest 복구 백업 경로가 작업 중 충돌했습니다",
                Some(json!({"backupPath":path})),
            ),
            _ => io_error(e),
        })?;
        let result = match fs::read(manifest) {
            Ok(current) if current == bytes => atomic_write_file(manifest, data).map_err(io_error),
            _ => Err(OperationError::new(
                codes::OUTPUT_CONFLICT,
                "manifest 복구 중 원본이 변경되었습니다",
                Some(json!({"manifestPath":manifest})),
            )),
        };
        if result.is_err() && fs::read(path).ok().as_deref() == Some(bytes) {
            let _ = fs::remove_file(path);
        }
        result
    } else {
        publish_new(manifest, data).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => OperationError::new(
                codes::OUTPUT_CONFLICT,
                "기존 manifest가 있어 복구를 중단했습니다",
                Some(json!({"manifestPath":manifest})),
            ),
            _ => io_error(e),
        })
    }
}

pub fn recover(data_dir: &Path, main: &Value, options: &Value) -> Result<Value> {
    if !main.is_object() {
        return Err(corrupt(".extracteddata의 main 매핑이 올바르지 않습니다"));
    }
    // Node path.join normalizes separators but keeps relative backup paths relative.
    let extract = normalize_lexical(&data_dir.join("Extract"));
    if !extract.is_dir() {
        return Err(OperationError::new(
            codes::MAPPING_CORRUPT,
            "Extract 디렉터리가 없습니다",
            Some(json!({"extractDir":extract})),
        ));
    }
    if find_linked_path_component(&extract)
        .map_err(io_error)?
        .is_some()
    {
        return Err(corrupt(format!(
            "추출 파일 경로에 심볼릭 링크/정션이 있습니다: {MANIFEST_FILE}"
        )));
    }
    let mut manifest = build_rpg_manifest(main);
    let count = manifest["entries"].as_array().map_or(0, Vec::len);
    if count == 0 {
        return Err(corrupt(".extracteddata에 복구할 manifest 항목이 없습니다"));
    }
    let path = resolve_extract_artifact_path(&extract, MANIFEST_FILE)?;
    let old = match fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(io_error(e)),
    };
    let dry_run = options["dryRun"] == true;
    let policy = options["conflictPolicy"]
        .as_str()
        .unwrap_or("backup-and-replace");
    if !matches!(policy, "backup-and-replace" | "fail-if-present") {
        return Err(OperationError::new(
            codes::REQUEST_INVALID,
            "올바르지 않은 manifest 복구 정책입니다",
            None,
        ));
    }
    let conflict = old.is_some() && policy == "fail-if-present";
    let (files, changed) = update_hashes(
        &mut manifest,
        data_dir,
        &extract,
        &old_hashes(old.as_deref()),
    )?;
    let backup = if old.is_some() && policy == "backup-and-replace" {
        Some(available_backup(&extract)?)
    } else {
        None
    };
    let mut out = json!({"manifestPath":path});
    if let Some(backup) = &backup {
        out[if dry_run {
            "plannedBackupPath"
        } else {
            "backupPath"
        }] = json!(backup);
    }
    out["entries"] = count.into();
    out["files"] = files.into();
    out["hashesUpdated"] = changed.into();
    out["dryRun"] = dry_run.into();
    out["conflictPolicy"] = policy.into();
    out["wouldReplaceExisting"] = old.is_some().into();
    out["wouldConflict"] = conflict.into();
    if dry_run {
        return Ok(out);
    }
    if conflict {
        return Err(OperationError::new(
            codes::OUTPUT_CONFLICT,
            "기존 manifest가 있어 conflictPolicy=fail-if-present 복구를 중단했습니다",
            Some(json!({"manifestPath":path})),
        ));
    }
    let mut data = js_json::pretty(&manifest, 2);
    data.push('\n');
    publish(&path, data.as_bytes(), old.as_deref(), backup.as_deref())?;
    Ok(out)
}

pub fn recover_workspace(data_dir: &Path, options: &Value) -> Result<Value> {
    let path = resolve_extract_artifact_path(data_dir, ".extracteddata")?;
    let mapping = crate::formats::read_mapping_file(&path)?;
    recover(data_dir, &mapping["main"], options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn create_only_publication_leaves_an_existing_file_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("manifest.json");
        publish_new(&path, b"first").unwrap();
        assert_eq!(
            publish_new(&path, b"second").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(path).unwrap(), b"first");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn recovery_preserves_previous_bytes_and_hashes_current_multiline_text() {
        let dir = std::env::temp_dir().join(format!("tsukuru-rpg-recover-{}", Uuid::new_v4()));
        let extract = dir.join("Extract");
        fs::create_dir_all(&extract).unwrap();
        fs::create_dir(dir.join("Backup")).unwrap();
        let manifest = extract.join(MANIFEST_FILE);
        fs::write(&manifest, b"old manifest").unwrap();
        fs::write(extract.join("Actors.txt"), "두\n줄").unwrap();
        fs::write(
            dir.join("Backup/Actors.json"),
            r#"[null,{"name":"original"}]"#,
        )
        .unwrap();
        let main = json!({"Actors.json":{"data":{"0":{"origin":"Actors.json","val":"1.name","originText":"original","m":2}}}});
        let dry = recover(
            &dir,
            &main,
            &json!({"dryRun":true,"conflictPolicy":"fail-if-present"}),
        )
        .unwrap();
        assert_eq!(dry["wouldConflict"], true);
        assert_eq!(fs::read(&manifest).unwrap(), b"old manifest");
        let value = recover(&dir, &main, &json!({})).unwrap();
        assert_eq!(
            fs::read(value["backupPath"].as_str().unwrap()).unwrap(),
            b"old manifest"
        );
        let rebuilt: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        assert_eq!(rebuilt["entries"][0]["hash"], sha256_text("두\n줄"));
        fs::remove_dir_all(dir).unwrap();
    }
}
