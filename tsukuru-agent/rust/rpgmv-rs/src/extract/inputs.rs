use super::{child, error, Options};
use crate::formats::{decode_external_text, load_yaml};
use core_policy_rs::{
    js_json,
    path_safety::{find_linked_path_component, is_symlink_or_reparse, resolve_lexical},
    types::{error_codes, OperationError},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
};
use unicode_normalization::UnicodeNormalization;

pub(super) fn checked_entries(root: &Path, cfg: &Options) -> Result<Vec<String>, OperationError> {
    if !root.exists() {
        return Err(OperationError::new(
            error_codes::PATH_NOT_FOUND,
            "지정된 디렉토리가 없습니다",
            Some(json!({"dir":root})),
        ));
    }
    if !cfg.force && root.file_stem().and_then(|s| s.to_str()) != Some("data") {
        return Err(OperationError::new(
            error_codes::FORMAT_MISMATCH,
            "data 폼더가 아닙니다",
            Some(json!({"dir":root})),
        ));
    }
    let stat = fs::symlink_metadata(root).map_err(error)?;
    if !stat.is_dir() || find_linked_path_component(root).map_err(error)?.is_some() {
        return Err(OperationError::new(
            error_codes::MAPPING_CORRUPT,
            "RPG data 경로는 링크가 아닌 디렉터리여야 합니다",
            Some(json!({"dataDir":resolve_lexical(root)})),
        ));
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(root).map_err(error)? {
        let entry = entry.map_err(error)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| error("RPG 입력 파일명이 UTF-8이 아닙니다"))?;
        let stat = fs::symlink_metadata(entry.path()).map_err(error)?;
        let problem = if is_symlink_or_reparse(&stat) {
            Some("RPG 추출 입력 또는 관리 경로에 심볼릭 링크/정션이 있습니다")
        } else if (name.ends_with(".json")
            || name.ends_with(".json.yaml")
            || name == "ExternMessage.csv")
            && !stat.is_file()
        {
            Some("RPG JSON 추출 입력은 일반 파일이어야 합니다")
        } else if matches!(
            name.as_str(),
            "Extract" | "Backup" | "Extract_img" | "Extract_audio"
        ) && !stat.is_dir()
        {
            Some("RPG 추출 관리 경로는 디렉터리여야 합니다")
        } else if name == ".extracteddata" && !stat.is_file() {
            Some("RPG .extracteddata는 일반 파일이어야 합니다")
        } else {
            None
        };
        if let Some(message) = problem {
            return Err(OperationError::new(
                error_codes::MAPPING_CORRUPT,
                message,
                Some(json!({"entry":name})),
            ));
        }
        names.push(name);
    }
    names.sort_unstable();
    Ok(names)
}

pub(super) struct Inputs {
    pub files: BTreeMap<String, Option<String>>,
    pub csv: bool,
    pub external: Value,
    yaml: Vec<(String, String)>,
    plugin: Option<PathBuf>,
}

impl Inputs {
    pub fn plan(root: &Path, names: &[String], cfg: &Options) -> Result<Self, OperationError> {
        let mut reservations = HashMap::new();
        let mut reserve = |name: &str, source: &str| -> Result<(), OperationError> {
            let key = name.nfc().collect::<String>().to_lowercase();
            if let Some(first) = reservations.insert(key, source.to_owned()) {
                Err(OperationError::new(
                    error_codes::OUTPUT_CONFLICT,
                    "RPG 임시 JSON 입력 이름이 서로 충돌합니다",
                    Some(json!({"fileName":name,"first":first,"second":source})),
                ))
            } else if root.join(name).exists() {
                Err(OperationError::new(
                    error_codes::OUTPUT_CONFLICT,
                    "RPG 임시 JSON 변환이 기존 파일을 덮어쓸 수 있습니다",
                    Some(json!({"fileName":name,"source":source})),
                ))
            } else {
                Ok(())
            }
        };
        let csv = cfg.extended_json && names.iter().any(|n| n == "ExternMessage.csv");
        if cfg.plugin {
            reserve("ext_plugins.json", "plugins.js")?;
        }
        if csv && cfg.separate_csv {
            reserve("ExternMsgcsv.json", "ExternMessage.csv")?;
        }
        let mut files = BTreeMap::new();
        let mut yaml = Vec::new();
        for name in names.iter().filter(|n| !n.starts_with("._")) {
            if let Some(input) = name.strip_suffix(".yaml").filter(|s| s.ends_with(".json")) {
                reserve(input, name)?;
                yaml.push((name.to_owned(), input.to_owned()));
            } else if Path::new(name).extension().is_some_and(|x| x == "json") {
                files.insert(name.to_owned(), None);
            }
        }
        let plugin = if cfg.plugin {
            let data_root = resolve_lexical(root);
            let game_root = data_root
                .parent()
                .ok_or_else(|| error("RPG 게임 상위 경로가 없습니다"))?;
            let source = child(game_root, "js/plugins.js")?;
            let stat = fs::symlink_metadata(&source).map_err(|e| {
                OperationError::new(
                    error_codes::PATH_NOT_FOUND,
                    "plugins.js가 존재하지 않습니다",
                    Some(json!({"pluginPath":source,"cause":e.to_string()})),
                )
            })?;
            if !stat.is_file() || is_symlink_or_reparse(&stat) {
                return Err(error("RPG plugins.js는 링크가 아닌 일반 파일이어야 합니다"));
            }
            Some(source)
        } else {
            None
        };
        Ok(Self {
            files,
            csv,
            external: json!({}),
            yaml,
            plugin,
        })
    }

    pub fn read(mut self, root: &Path, cfg: &Options) -> Result<Self, OperationError> {
        if let Some(path) = &self.plugin {
            let bytes = fs::read(path).map_err(error)?;
            let text = String::from_utf8_lossy(&bytes);
            let tail = text.rsplit("$plugins =").next().unwrap_or("");
            let slice = tail
                .find('[')
                .zip(tail.rfind(']'))
                .and_then(|(a, b)| tail.get(a..=b))
                .unwrap_or("");
            let plugins = js_json::parse(slice).map_err(|e| {
                let offset = text.len() - tail.len() + tail.find('[').unwrap_or_default();
                if let Some(problem) = crate::game_json::surrogate_error_in(
                    "plugins.js",
                    text.as_bytes(),
                    offset..offset + slice.len(),
                ) {
                    return problem;
                }
                OperationError::new(
                    error_codes::MAPPING_CORRUPT,
                    "RPG plugins.js의 $plugins JSON 파싱에 실패했습니다",
                    Some(json!({"pluginSourcePath":path,"cause":e.to_string()})),
                )
            })?;
            self.files.insert(
                "ext_plugins.json".into(),
                Some(js_json::stringify(&plugins)),
            );
        }
        if self.csv {
            let raw = fs::read(child(root, "ExternMessage.csv")?).map_err(error)?;
            let data = parse_csv(&raw, !cfg.separate_csv)?;
            if cfg.separate_csv {
                self.files
                    .insert("ExternMsgcsv.json".into(), Some(js_json::pretty(&data, 4)));
            } else {
                self.external = data;
            }
        }
        for (source, name) in &self.yaml {
            let path = child(root, source)?;
            let bytes = fs::read(&path).map_err(error)?;
            let value = load_yaml(&String::from_utf8_lossy(&bytes)).map_err(|e| {
                OperationError::new(
                    error_codes::MAPPING_CORRUPT,
                    "RPG YAML 입력 파싱에 실패했습니다",
                    Some(json!({"yamlPath":path,"cause":e.message})),
                )
            })?;
            self.files
                .insert(name.clone(), Some(js_json::stringify(&value)));
        }
        Ok(self)
    }
}

// Normalize fast-csv's whitespace, empty-row, and strict closing-quote rules.
// Keep the original field bytes. The CSV reader unescapes quotes and splits records
// before encoding-japanese's per-cell detection is applied.
fn parse_csv(raw: &[u8], inline: bool) -> Result<Value, OperationError> {
    let mut normalized = Vec::with_capacity(raw.len());
    // A header keeps the original first field's bytes intact for encoding detection.
    normalized.extend_from_slice(b"key,text\n");
    let mut cursor = 0;
    while cursor < raw.len() {
        let first = cursor + raw[cursor..].iter().take_while(|b| csv_space(b)).count();
        match raw.get(first) {
            None => break,
            Some(b',' | b'\r' | b'\n') => {
                cursor = first;
                if raw[cursor] != b',' {
                    // fast-csv returns a row for an empty line, with an empty key and value.
                    normalized.push(b',');
                }
            }
            _ => {}
        }
        loop {
            normalized.extend_from_slice(csv_field(raw, &mut cursor)?);
            if raw.get(cursor) != Some(&b',') {
                break;
            }
            normalized.push(b',');
            cursor += 1;
        }
        if raw.get(cursor) == Some(&b'\r') {
            cursor += 1;
        }
        if raw.get(cursor) == Some(&b'\n') {
            cursor += 1;
        }
        normalized.push(b'\n');
    }
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .from_reader(normalized.as_slice());
    let mut record = csv::ByteRecord::new();
    let mut out = json!({});
    while reader.read_byte_record(&mut record).map_err(error)? {
        let name = decode_external_text(record.get(0).unwrap_or_default());
        let key = if inline { format!("\\M[{name}]") } else { name };
        out[key] = json!(decode_external_text(record.get(1).unwrap_or_default()));
    }
    js_json::order_keys(&mut out);
    Ok(out)
}

fn csv_space(b: &u8) -> bool {
    matches!(b, b' ' | b'\t' | 0x0b | 0x0c | 0xa0)
}

// Remove only spaces that precede a quoted field or follow its closing quote.
fn csv_field<'a>(raw: &'a [u8], cursor: &mut usize) -> Result<&'a [u8], OperationError> {
    let start = *cursor;
    let first = start + raw[start..].iter().take_while(|b| csv_space(b)).count();
    if raw.get(first) != Some(&b'"') {
        while *cursor < raw.len() && !matches!(raw[*cursor], b',' | b'\r' | b'\n') {
            *cursor += 1;
        }
        return Ok(&raw[start..*cursor]);
    }
    *cursor = first + 1;
    while let Some(&byte) = raw.get(*cursor) {
        *cursor += 1;
        if byte != b'"' {
            continue;
        }
        if raw.get(*cursor) == Some(&b'"') {
            *cursor += 1;
            continue;
        }
        let end = *cursor;
        while raw.get(*cursor).is_some_and(csv_space) {
            *cursor += 1;
        }
        if raw
            .get(*cursor)
            .is_some_and(|b| !matches!(b, b',' | b'\r' | b'\n'))
        {
            return Err(error("RPG CSV 따옴표 뒤에 구분자가 없습니다"));
        }
        return Ok(&raw[first..end]);
    }
    Err(error("RPG CSV 따옴표가 닫히지 않았습니다"))
}
