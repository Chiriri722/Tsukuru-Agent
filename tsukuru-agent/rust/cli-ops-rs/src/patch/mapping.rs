mod wolf;

use super::{corrupt, files::resolve, OpResult};
use core_policy_rs::js_json;
use core_runtime_rs::atomic::AtomicFileWrite;
use rpgmv_rs::formats::{read_mapping_file, serialize_mapping};
use serde_json::{Map, Value};
use std::{collections::HashMap, path::Path};

pub(super) fn regenerate(
    root: &Path,
    format: &str,
    entries: &[Value],
    files: &[String],
) -> OpResult<Option<AtomicFileWrite>> {
    let data = match format {
        "tyrano" | "gdevelop" => return Ok(None),
        "rpgmv" => {
            let path = resolve(
                root.parent()
                    .ok_or_else(|| corrupt("RPG data 경로가 없습니다"))?,
                ".extracteddata",
            )?;
            let mut metadata = read_mapping_file(&path)?;
            let groups = file_entries(entries, files);
            for (name, rows) in files.iter().zip(groups) {
                let stem = Path::new(name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                let bucket = format!("{stem}.json");
                let data = metadata["main"]
                    .get_mut(&bucket)
                    .and_then(|b| b.get_mut("data"))
                    .and_then(Value::as_object_mut)
                    .ok_or_else(|| {
                        corrupt(format!(".extracteddata에 버킷이 없습니다: {bucket}"))
                    })?;
                let mut indexed = HashMap::with_capacity(data.len());
                for (cid, row) in std::mem::take(data) {
                    let fields = row.as_object().ok_or_else(|| {
                        corrupt(format!(
                            ".extracteddata 항목이 올바르지 않습니다: {bucket}#{cid}"
                        ))
                    })?;
                    let id = format!(
                        "{}#{}",
                        js_json::js_text(fields.get("origin")),
                        js_json::js_text(fields.get("val"))
                    );
                    if indexed.insert(id.clone(), row).is_some() {
                        return Err(corrupt(format!(
                            ".extracteddata에 중복 항목이 있습니다: {id}"
                        )));
                    }
                }
                let mut updated = Map::new();
                for e in rows {
                    let id = format!(
                        "{}#{}",
                        js_json::js_text(e["mv"].get("originFile")),
                        js_json::js_text(e.get("dataPath"))
                    );
                    let mut row = indexed.get(&id).cloned().ok_or_else(|| {
                        corrupt(format!(
                            ".extracteddata 항목을 찾을 수 없습니다: {}",
                            js_json::js_text(e.get("id"))
                        ))
                    })?;
                    row["m"] = e["lineEnd"].clone();
                    updated.insert(js_json::js_text(e.get("lineStart")), row);
                }
                *data = updated;
            }
            AtomicFileWrite {
                file: path,
                data: serialize_mapping(&metadata)?,
            }
        }
        "wolf" => {
            let path = resolve(root, ".extracteddata")?;
            let data = wolf::regenerate(&path, &file_entries(entries, files))?;
            AtomicFileWrite { file: path, data }
        }
        _ => return Err(corrupt(format!("지원하지 않는 patch 포맷입니다: {format}"))),
    };
    Ok(Some(data))
}

fn file_entries<'a>(entries: &'a [Value], files: &[String]) -> Vec<Vec<&'a Value>> {
    let positions = files
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect::<HashMap<_, _>>();
    let mut groups = vec![Vec::new(); files.len()];
    for e in entries {
        if let Some(&i) = e["extractFile"].as_str().and_then(|s| positions.get(s)) {
            groups[i].push(e);
        }
    }
    groups
}
