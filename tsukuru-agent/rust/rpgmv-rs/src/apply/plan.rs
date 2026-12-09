use super::{child, corrupt, io_error, OpResult};
use core_policy_rs::{
    contracts::read_extract_manifest,
    js_json,
    path_safety::{is_symlink_or_reparse, resolve_contained_path_without_links, resolve_lexical},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
use unicode_normalization::UnicodeNormalization;

const MAX_BUCKETS: usize = 100_000;
const MAX_ENTRIES: usize = 2_000_000;
const MAX_TEXT_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub start: usize,
    pub end: usize,
    pub origin_file: String,
    pub data_path: String,
    pub qpath: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conf: Option<Value>,
}
impl Entry {
    pub fn extraction_only_comment(&self) -> bool {
        self.conf.as_ref().is_some_and(|v| v["isComment"] == true)
    }
    pub fn id(&self) -> String {
        format!("{}#{}", self.origin_file, self.data_path)
    }
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bucket {
    pub name: String,
    pub extract_file: String,
    pub lines: Vec<String>,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyPlan {
    pub data_root: PathBuf,
    pub extract_root: PathBuf,
    pub backup_root: PathBuf,
    pub extracted_data_path: PathBuf,
    pub buckets: Vec<Bucket>,
    pub backups: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_path: Option<PathBuf>,
}

fn required(
    root: &Path,
    relative: &str,
    label: &str,
    directory: bool,
) -> OpResult<(PathBuf, fs::Metadata)> {
    let path = child(root, relative, label)?;
    let kind = if directory {
        "디렉터리를"
    } else {
        "파일을"
    };
    let stat = fs::symlink_metadata(&path).map_err(|e| {
        corrupt(
            format!("{label} {kind} 찾을 수 없습니다"),
            Some(json!({"path":path,"cause":e.to_string()})),
        )
    })?;
    if is_symlink_or_reparse(&stat)
        || !(if directory {
            stat.is_dir()
        } else {
            stat.is_file()
        })
    {
        let expected = if directory {
            "디렉터리여야"
        } else {
            "일반 파일이어야"
        };
        return Err(corrupt(
            format!("{label}은 링크가 아닌 {expected} 합니다"),
            Some(json!({"path":path})),
        ));
    }
    Ok((path, stat))
}

fn safe_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".json") else {
        return false;
    };
    if stem.is_empty() || name.contains(['\0', '/', '\\']) || stem.ends_with([' ', '.']) {
        return false;
    }
    #[cfg(windows)]
    if name.contains(':') {
        return false;
    }
    #[cfg(windows)]
    let stem = stem.split('.').next().unwrap_or_default();
    let stem = stem.to_ascii_lowercase();
    !matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        && !((stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.len() == 4
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

fn register(name: &str, aliases: &mut HashMap<String, String>, label: &str) -> OpResult<()> {
    let key = name.nfc().collect::<String>().to_lowercase();
    if let Some(first) = aliases.get(&key) {
        if first != name {
            return Err(corrupt(
                format!("{label}에 대소문자 또는 유니코드 별칭 충돌이 있습니다"),
                Some(json!({"first":first,"second":name})),
            ));
        }
    } else {
        aliases.insert(key, name.into());
    }
    Ok(())
}

fn validate_path(path: &str) -> OpResult<()> {
    if path.is_empty() || path.contains('\0') || path.encode_utf16().count() > 16384 {
        return Err(corrupt(
            ".extracteddata data path가 올바르지 않습니다",
            Some(json!({"dataPath":path})),
        ));
    }
    if path
        .split('.')
        .any(|s| matches!(s, "" | "__proto__" | "prototype" | "constructor"))
    {
        return Err(corrupt(
            ".extracteddata data path에 금지된 prototype 경로가 포함되어 있습니다",
            Some(json!({"dataPath":path})),
        ));
    }
    Ok(())
}

fn index(key: &str) -> Option<usize> {
    if key.is_empty()
        || !key.bytes().all(|b| b.is_ascii_digit())
        || (key.len() > 1 && key.starts_with('0'))
    {
        None
    } else {
        key.parse::<usize>().ok()
    }
}

fn line_number(value: &Value) -> Option<usize> {
    let number = value.as_f64()?;
    // JSON.parse accepts integral decimal and exponential forms in mapping files.
    if number.fract() == 0.0 && (0.0..=9_007_199_254_740_991.0).contains(&number) {
        usize::try_from(number as u64).ok()
    } else {
        None
    }
}

pub fn read_data_path<'a>(target: &'a Value, path: &str) -> OpResult<&'a str> {
    validate_path(path)?;
    let mut current = target;
    let mut parts = path.split('.').peekable();
    while let Some(segment) = parts.next() {
        let details = || Some(json!({"dataPath":path,"segment":segment}));
        current = match current {
            Value::Array(_) if segment == "length" => {
                return Err(if let Some(next) = parts.peek() {
                    corrupt(
                        "RPG Backup 구조가 .extracteddata data path와 일치하지 않습니다",
                        Some(json!({"dataPath":path,"segment":next})),
                    )
                } else {
                    corrupt(
                        "RPG Backup의 번역 대상이 문자열이 아닙니다",
                        Some(json!({"dataPath":path})),
                    )
                });
            }
            Value::Array(values) => index(segment).and_then(|n| values.get(n)),
            Value::Object(object) => object.get(segment),
            _ => {
                return Err(corrupt(
                    "RPG Backup 구조가 .extracteddata data path와 일치하지 않습니다",
                    details(),
                ))
            }
        }
        .ok_or_else(|| {
            corrupt(
                "RPG Backup에 .extracteddata data path가 존재하지 않습니다",
                details(),
            )
        })?;
    }
    current.as_str().ok_or_else(|| {
        corrupt(
            "RPG Backup의 번역 대상이 문자열이 아닙니다",
            Some(json!({"dataPath":path})),
        )
    })
}

pub fn set_data_path(target: &mut Value, path: &str, text: &str) -> OpResult<()> {
    read_data_path(target, path)?;
    let mut current = target;
    for segment in path.split('.') {
        current = match current {
            Value::Array(values) => index(segment).and_then(|n| values.get_mut(n)),
            Value::Object(object) => object.get_mut(segment),
            _ => None,
        }
        .ok_or_else(|| {
            corrupt(
                "RPG Backup에 .extracteddata data path가 존재하지 않습니다",
                Some(json!({"dataPath":path,"segment":segment})),
            )
        })?;
    }
    *current = Value::String(text.into());
    Ok(())
}

fn check_manifest(manifest: &Value, buckets: &[Bucket]) -> OpResult<()> {
    if manifest["format"] != "rpgmv" {
        return Err(corrupt(
            "RPG .extracteddata와 manifest 형식이 일치하지 않습니다",
            Some(json!({"manifestFormat":manifest["format"]})),
        ));
    }
    let mut mappings = HashMap::new();
    let mut required = 0;
    for bucket in buckets {
        for entry in &bucket.entries {
            mappings.insert(entry.id(), (bucket, entry));
            required += usize::from(!entry.extraction_only_comment());
        }
    }
    let list = manifest["entries"]
        .as_array()
        .ok_or_else(|| corrupt("RPG manifest entries가 배열이 아닙니다", None))?;
    if list.len() < required || list.len() > mappings.len() {
        return Err(corrupt(
            "RPG .extracteddata와 manifest 항목 수가 일치하지 않습니다",
            Some(json!({
            "mappingEntries":mappings.len(),"requiredMappingEntries":required,"optionalCommentEntries":mappings.len()-required,"manifestEntries":list.len()})),
        ));
    }
    for item in list {
        let id = item["id"].as_str().unwrap_or_default();
        let invalid = || {
            corrupt(
                "RPG .extracteddata와 manifest 매핑이 일치하지 않습니다",
                Some(json!({"manifestEntry":id})),
            )
        };
        let (bucket, entry) = mappings.remove(id).ok_or_else(invalid)?;
        let mv = &item["mv"];
        if item["sourceFile"].as_str().map(|s| s.replace('\\', "/"))
            != Some(format!("Backup/{}", entry.origin_file))
            || item["dataPath"] != entry.data_path
            || item["extractFile"]
                .as_str()
                .map(|s| s.replace('\\', "/"))
                .as_deref()
                != Some(&bucket.extract_file)
            || line_number(&item["lineStart"]) != Some(entry.start)
            || line_number(&item["lineEnd"]) != Some(entry.end)
            || mv.get("qpath").is_some_and(|v| v != &entry.qpath)
            || mv
                .get("endLine")
                .is_some_and(|v| line_number(v) != Some(entry.end))
            || mv
                .get("originFile")
                .is_some_and(|v| v != &entry.origin_file)
            || mv
                .get("conf")
                .is_some_and(|v| Some(v) != entry.conf.as_ref())
        {
            return Err(invalid());
        }
    }
    let missing = mappings
        .values()
        .filter(|(_, entry)| !entry.extraction_only_comment())
        .count();
    if missing > 0 {
        return Err(corrupt(
            "RPG .extracteddata에 manifest와 다른 필수 매핑이 남아 있습니다",
            Some(json!({"missingEntries":missing})),
        ));
    }
    Ok(())
}

#[derive(Default)]
struct Mappings {
    buckets: Vec<Bucket>,
    origins: Vec<String>,
    identities: HashSet<String>,
    bucket_names: HashMap<String, String>,
    origin_names: HashMap<String, String>,
    extract_names: HashMap<String, String>,
}

impl Mappings {
    fn bucket(&mut self, root: &Path, name: &str, raw: &Value) -> OpResult<()> {
        if !safe_name(name) {
            return Err(corrupt(
                ".extracteddata bucket 이름이 안전한 JSON 파일명이 아닙니다",
                Some(json!({"bucketName":name})),
            ));
        }
        register(name, &mut self.bucket_names, ".extracteddata bucket")?;
        let data = raw["data"].as_object().ok_or_else(|| {
            corrupt(
                ".extracteddata bucket data 구조가 올바르지 않습니다",
                Some(json!({"bucketName":name})),
            )
        })?;
        if data.is_empty() {
            return Err(corrupt(
                ".extracteddata bucket에 적용할 항목이 없습니다",
                Some(json!({"bucketName":name})),
            ));
        }
        let file = if name == "ext_javascript.json" {
            "ext_javascript.js".into()
        } else {
            format!("{}.txt", &name[..name.len() - 5])
        };
        register(&file, &mut self.extract_names, "RPG Extract 파일")?;
        let (path, stat) = required(root, &file, "RPG Extract 텍스트", false)?;
        if stat.len() > MAX_TEXT_BYTES {
            return Err(corrupt(
                "RPG Extract 텍스트가 허용 크기를 초과했습니다",
                Some(json!({"extractFile":file,"maximum":MAX_TEXT_BYTES,"observed":stat.len()})),
            ));
        }
        let raw_text = fs::read(path).map_err(io_error)?;
        let lines: Vec<String> = String::from_utf8_lossy(&raw_text)
            .split('\n')
            .map(str::to_owned)
            .collect();
        let mut entries = Vec::new();
        for (key, v) in data {
            let details = || Some(json!({"bucketName":name,"lineKey":key}));
            if key.is_empty()
                || !key.bytes().all(|b| b.is_ascii_digit())
                || (key.len() > 1 && key.starts_with('0'))
            {
                return Err(corrupt(
                    ".extracteddata 줄 시작 위치가 정수가 아닙니다",
                    details(),
                ));
            }
            if !v.is_object() {
                return Err(corrupt(
                    ".extracteddata 줄 매핑 항목이 JSON 객체가 아닙니다",
                    details(),
                ));
            }
            let range_error = || {
                corrupt(
                    ".extracteddata 줄 범위가 손상되었습니다",
                    Some(
                        json!({"bucketName":name,"lineKey":key,"end":v["m"],"availableLines":lines.len()}),
                    ),
                )
            };
            let start = index(key).ok_or_else(range_error)?;
            let end = line_number(&v["m"])
                .filter(|n| start < *n && *n <= lines.len())
                .ok_or_else(range_error)?;
            let origin = if v["origin"].is_null() {
                Some(name)
            } else {
                v["origin"].as_str()
            };
            let origin = origin.filter(|s| safe_name(s)).ok_or_else(|| {
                corrupt(
                    ".extracteddata origin 경로가 안전한 JSON 파일명이 아닙니다",
                    Some(json!({"bucketName":name,"lineKey":key,"originFile":v["origin"]})),
                )
            })?;
            let normalized = origin.nfc().collect::<String>().to_lowercase();
            if !self.origin_names.contains_key(&normalized) {
                self.origins.push(origin.into());
            }
            register(origin, &mut self.origin_names, ".extracteddata origin")?;
            let val = v["val"].as_str().ok_or_else(|| {
                corrupt(
                    ".extracteddata data path가 올바르지 않습니다",
                    Some(if let Some(val) = v.get("val") {
                        json!({"dataPath":val})
                    } else {
                        json!({})
                    }),
                )
            })?;
            validate_path(val)?;
            if v.get("conf").is_some_and(|c| !c.is_object()) {
                return Err(corrupt(
                    ".extracteddata conf가 JSON 객체가 아닙니다",
                    details(),
                ));
            }
            if v.get("qpath").is_some_and(|q| !q.is_string()) {
                return Err(corrupt(
                    ".extracteddata qpath가 문자열이 아닙니다",
                    details(),
                ));
            }
            let identity = format!("{origin}#{val}");
            if !self.identities.insert(identity.clone()) {
                return Err(corrupt(
                    ".extracteddata에 중복 데이터 ID가 있습니다",
                    Some(json!({"identity":identity})),
                ));
            }
            if self.identities.len() > MAX_ENTRIES {
                return Err(corrupt(
                    ".extracteddata 항목 수가 허용 한도를 초과했습니다",
                    Some(json!({"maximum":MAX_ENTRIES,"observed":self.identities.len()})),
                ));
            }
            entries.push(Entry {
                start,
                end,
                origin_file: origin.into(),
                data_path: val.into(),
                qpath: v["qpath"].as_str().unwrap_or_default().into(),
                conf: v.get("conf").cloned(),
            });
        }
        self.buckets.push(Bucket {
            name: name.into(),
            extract_file: file,
            lines,
            entries,
        });
        Ok(())
    }
}

pub fn load_plan(data_dir: &Path) -> OpResult<ApplyPlan> {
    let root = resolve_lexical(data_dir);
    let extract = required(&root, "Extract", "RPG Extract", true)?.0;
    let backup = required(&root, "Backup", "RPG Backup", true)?.0;
    let metadata = required(&root, ".extracteddata", "RPG .extracteddata", false)?.0;
    let mut mapping = crate::formats::read_mapping_file(&metadata)?;
    js_json::order_keys(&mut mapping);
    let main = mapping["main"]
        .as_object()
        .ok_or_else(|| corrupt(".extracteddata main 구조가 올바르지 않습니다", None))?;
    if main.is_empty() || main.len() > MAX_BUCKETS {
        return Err(corrupt(
            ".extracteddata bucket 수가 올바르지 않습니다",
            Some(json!({"maximum":MAX_BUCKETS,"observed":main.len()})),
        ));
    }
    let mut mappings = Mappings::default();
    for (name, raw) in main {
        mappings.bucket(&extract, name, raw)?;
    }
    let mut backups = Map::new();
    for origin in &mappings.origins {
        let file = required(&backup, origin, "RPG Backup 원본", false)?.0;
        let bytes = fs::read(&file).map_err(io_error)?;
        let raw =
            String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes));
        let value = js_json::parse(&raw).map_err(|_| {
            if let Some(mut problem) = crate::game_json::surrogate_error(origin, raw.as_bytes()) {
                problem.message = format!("RPG Backup의 {}", problem.message);
                if let Some(details) = &mut problem.details {
                    details["filePath"] = json!(file);
                }
                return problem;
            }
            corrupt(
                "RPG Backup JSON 파싱에 실패했습니다",
                Some(json!({"fileName":origin,"cause":"JSON_PARSE_ERROR"})),
            )
        })?;
        backups.insert(origin.clone(), value);
    }
    let manifest_path = resolve_contained_path_without_links(&extract, Some("manifest.json"))
        .map_err(|reason| {
            corrupt(
                "RPG manifest 경로가 링크를 통과하거나 Extract를 벗어납니다",
                Some(json!({"reason":reason})),
            )
        })?;
    let manifest_path = if manifest_path.exists() {
        if !manifest_path.is_file() {
            return Err(corrupt(
                "RPG manifest는 링크가 아닌 일반 파일이어야 합니다",
                Some(json!({"manifestPath":manifest_path})),
            ));
        }
        let manifest = read_extract_manifest(&manifest_path)?;
        check_manifest(&manifest, &mappings.buckets)?;
        Some(manifest_path)
    } else {
        None
    };
    Ok(ApplyPlan {
        data_root: root,
        extract_root: extract,
        backup_root: backup,
        extracted_data_path: metadata,
        buckets: mappings.buckets,
        backups,
        manifest_path,
    })
}

#[cfg(test)]
mod tests {
    use super::safe_name;

    #[test]
    fn json_filenames_follow_host_filesystem_rules() {
        assert!(safe_name("Map.Origin.json"));
        assert!(!safe_name("NUL.json"));
        assert_eq!(safe_name("Chapter:01.json"), !cfg!(windows));
        assert_eq!(safe_name("NUL.chapter.json"), !cfg!(windows));
    }
}
