use super::{corrupt, internal, OpResult};
use core_policy_rs::{
    js_json,
    manifest::sha256_text,
    path_safety::{relative_path, resolve_lexical},
};
use core_runtime_rs::atomic::AtomicFileWrite;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    path::{Component, Path, PathBuf},
};

pub(super) use rpgmv_rs::recovery::resolve_extract_artifact_path as resolve;

fn identity(root: &Path, name: &str) -> OpResult<Option<PathBuf>> {
    #[cfg(windows)]
    {
        let normalized = name.replace('/', "\\");
        if normalized.starts_with(r"\\?\") || normalized.starts_with(r"\\.\") {
            return Err(corrupt(format!(
                "추출 파일의 장치 경로는 지원하지 않습니다: {name}"
            )));
        }
    }
    let target = resolve_lexical(&root.join(name));
    let Some(rel) = relative_path(root, &target) else {
        return Ok(None);
    };
    if rel.as_os_str().is_empty()
        || matches!(
            rel.components().next(),
            Some(Component::Prefix(_) | Component::ParentDir | Component::RootDir)
        )
    {
        // Unrelated legacy entries must not cause probes outside the workspace.
        return Ok(None);
    }
    let safe = resolve(
        root,
        rel.to_str()
            .ok_or_else(|| corrupt("안전하지 않은 추출 파일 경로입니다"))?,
    )?;
    Ok(Some(if safe.exists() {
        fs::canonicalize(safe).map_err(internal)?
    } else {
        safe
    }))
}

fn line_number(v: &Value) -> Option<usize> {
    let n = v.as_f64()?;
    (n >= 0.0 && n.fract() == 0.0 && n < usize::MAX as f64).then_some(n as usize)
}

pub(super) fn coordinates(entry: &Value) -> Option<(usize, usize)> {
    Some((
        line_number(&entry["lineStart"])?,
        line_number(&entry["lineEnd"])?,
    ))
}

pub(super) struct WorkFile {
    pub name: String,
    path: PathBuf,
    pub lines: Vec<String>,
    entries: Vec<usize>,
}

pub(super) struct Affected {
    pub ordered: Vec<WorkFile>,
    by_name: HashMap<String, usize>,
}

impl Affected {
    pub fn load(
        root: &Path,
        entries: &[Value],
        targets: impl Iterator<Item = usize>,
    ) -> OpResult<Self> {
        let mut out = Self {
            ordered: Vec::new(),
            by_name: HashMap::new(),
        };
        let mut by_identity = HashMap::new();
        let mut identities = HashMap::new();
        for i in targets {
            let name = entries[i]["extractFile"].as_str().unwrap_or_default();
            if out.by_name.contains_key(name) {
                continue;
            }
            let path = resolve(root, name)?;
            if !path.exists() {
                return Err(corrupt(format!("추출 텍스트 파일이 없습니다: {name}")));
            }
            let bytes = fs::read(&path).map_err(internal)?;
            let lines = String::from_utf8_lossy(&bytes)
                .split('\n')
                .map(str::to_owned)
                .collect();
            let target = identity(root, name)?
                .ok_or_else(|| corrupt(format!("안전하지 않은 추출 파일 경로입니다: {name}")))?;
            if let Some(previous) = by_identity.insert(target.clone(), name) {
                return Err(corrupt(format!(
                    "같은 추출 파일의 경로 표기가 다릅니다: {previous}, {name}"
                )));
            }
            identities.insert(name, Some(target));
            out.by_name.insert(name.to_owned(), out.ordered.len());
            out.ordered.push(WorkFile {
                name: name.to_owned(),
                path,
                lines,
                entries: Vec::new(),
            });
        }
        if out.ordered.is_empty() {
            return Ok(out);
        }
        for (i, entry) in entries.iter().enumerate() {
            let name = entry["extractFile"].as_str().unwrap_or_default();
            if !identities.contains_key(name) {
                identities.insert(name, identity(root, name)?);
            }
            let Some(&matched) = identities[name].as_ref().and_then(|id| by_identity.get(id))
            else {
                continue;
            };
            if matched != name {
                return Err(corrupt(format!(
                    "같은 추출 파일의 경로 표기가 다릅니다: {matched}, {name}"
                )));
            }
            let file = &mut out.ordered[out.by_name[name]];
            if !coordinates(entry).is_some_and(|(a, b)| a < b && b <= file.lines.len()) {
                return Err(corrupt(format!(
                    "줄 매핑이 손상되었습니다: {} ({}..{} / {}줄)",
                    js_json::js_text(entry.get("id")),
                    js_json::js_text(entry.get("lineStart")),
                    js_json::js_text(entry.get("lineEnd")),
                    file.lines.len()
                )));
            }
            file.entries.push(i);
        }
        for file in &mut out.ordered {
            file.entries
                .sort_by_key(|&i| coordinates(&entries[i]).unwrap().0);
            for pair in file.entries.windows(2) {
                if coordinates(&entries[pair[0]]).unwrap().1
                    > coordinates(&entries[pair[1]]).unwrap().0
                {
                    return Err(corrupt(format!(
                        "manifest 줄 매핑이 겹칩니다: {}",
                        file.name
                    )));
                }
            }
        }
        Ok(out)
    }

    pub fn get(&self, name: &str) -> &WorkFile {
        &self.ordered[self.by_name[name]]
    }

    pub fn rewrite(
        self,
        entries: &mut [Value],
        replacements: &HashMap<String, String>,
    ) -> Vec<AtomicFileWrite> {
        self.ordered
            .into_iter()
            .map(|file| {
                let mut output = Vec::with_capacity(file.lines.len());
                let mut source = file.lines.into_iter();
                let mut old_end = 0;
                for i in file.entries {
                    let e = &mut entries[i];
                    let (start, end) = coordinates(e).unwrap();
                    output.extend(source.by_ref().take(start - old_end));
                    let new_start = output.len();
                    if let Some(value) = e["id"].as_str().and_then(|id| replacements.get(id)) {
                        source.by_ref().nth(end - start - 1);
                        output.extend(value.split('\n').map(str::to_owned));
                        e["hash"] = json!(sha256_text(value));
                    } else {
                        output.extend(source.by_ref().take(end - start));
                    }
                    e["lineStart"] = json!(new_start);
                    e["lineEnd"] = json!(output.len());
                    if e["mv"].is_object() {
                        e["mv"]["endLine"] = json!(output.len());
                    }
                    old_end = end;
                }
                output.extend(source);
                AtomicFileWrite {
                    file: file.path,
                    data: output.join("\n").into_bytes(),
                }
            })
            .collect()
    }
}
