use super::{corrupt, io_error, read_data_path, ApplyPlan, Bucket, Entry, OpResult};
use core_policy_rs::{
    path_safety::resolve_contained_path_without_links,
    translation_lint::{
        diagnostic_label, inspect_translations, TranslationCandidate, TranslationQualityReport,
    },
    types::{error_codes as err, OperationError},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{collections::HashMap, fs};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Translation {
    pub file: String,
    pub entry_id: String,
    pub source: String,
    pub text: String,
    pub entry: Entry,
    pub bucket_index: usize,
}

fn js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

pub fn parse_rpg_message_csv(text: &str, strict: bool) -> OpResult<Map<String, Value>> {
    let mut result = Map::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut closed = false;
    let mut chars = text
        .strip_prefix('\u{feff}')
        .unwrap_or(text)
        .chars()
        .peekable();
    let mut finish = |row: &mut Vec<String>, field: &mut String, closed: bool| -> OpResult<()> {
        row.push(std::mem::take(field));
        let blank = row.len() == 1 && !closed && row[0].trim_matches(js_space).is_empty();
        if strict && row.len() != 2 && !blank {
            return Err(corrupt("외부 메시지 CSV 출력은 두 열이어야 합니다", None));
        }
        let key = if blank {
            String::new()
        } else {
            std::mem::take(&mut row[0])
        };
        let value = row.get_mut(1).map(std::mem::take).unwrap_or_default();
        result.insert(key, Value::String(value));
        row.clear();
        Ok(())
    };
    while let Some(c) = chars.next() {
        if quoted {
            if c != '"' {
                field.push(c);
            } else if chars.next_if_eq(&'"').is_some() {
                field.push('"');
            } else {
                quoted = false;
                closed = true;
            }
        } else {
            match c {
                ',' => {
                    row.push(std::mem::take(&mut field));
                    closed = false;
                }
                '\r' | '\n' => {
                    if c == '\r' {
                        chars.next_if_eq(&'\n');
                    }
                    finish(&mut row, &mut field, closed)?;
                    closed = false;
                }
                '"' if !closed && field.trim_matches(js_space).is_empty() => {
                    field.clear();
                    quoted = true;
                }
                _ if closed && js_space(c) => {}
                _ if closed => {
                    return Err(corrupt(
                        "외부 메시지 CSV 따옴표 형식이 잘못되었습니다",
                        None,
                    ))
                }
                _ => field.push(c),
            }
        }
    }
    if quoted {
        return Err(corrupt("외부 메시지 CSV 따옴표가 닫히지 않았습니다", None));
    }
    if !field.trim_matches(js_space).is_empty() || !row.is_empty() || closed {
        finish(&mut row, &mut field, closed)?;
    }
    Ok(result)
}

fn external_messages(plan: &ApplyPlan) -> OpResult<Option<Map<String, Value>>> {
    for root in [&plan.backup_root, &plan.data_root] {
        let path = resolve_contained_path_without_links(root, Some("ExternMessage.csv"))
            .map_err(|_| corrupt("외부 메시지 CSV 경로가 안전하지 않습니다", None))?;
        if !path.exists() {
            continue;
        }
        let meta = fs::symlink_metadata(&path).map_err(io_error)?;
        if !meta.is_file() || meta.len() > 64 * 1024 * 1024 {
            return Err(corrupt(
                "외부 메시지 CSV가 일반 파일이 아니거나 너무 큽니다",
                None,
            ));
        }
        let text = crate::formats::decode_external_text(&fs::read(path).map_err(io_error)?);
        return Ok(Some(parse_rpg_message_csv(&text, false)?));
    }
    Ok(None)
}

pub(super) fn context(bucket: &Bucket, entry: &Entry) -> Value {
    json!({"file":diagnostic_label(&entry.origin_file),"bucket":diagnostic_label(&bucket.name),
        "entryId":diagnostic_label(&entry.id()),"dataPath":diagnostic_label(&entry.data_path)})
}

fn translated(bucket: &Bucket, entry: &Entry, autoline: bool) -> OpResult<String> {
    let lines = bucket
        .lines
        .get(entry.start..entry.end)
        .filter(|lines| !lines.is_empty())
        .ok_or_else(|| {
            corrupt(
                ".extracteddata 줄 범위가 손상되었습니다",
                Some(context(bucket, entry)),
            )
        })?;
    let Some(conf) = entry
        .conf
        .as_ref()
        .filter(|conf| autoline && conf["type"] == "event" && conf["code"] == 401)
    else {
        return Ok(lines.join("\n"));
    };
    let face = match &conf["face"] {
        Value::Bool(v) => *v,
        Value::String(v) => !v.is_empty(),
        Value::Null => false,
        Value::Number(n) => n.as_f64() != Some(0.0),
        _ => true,
    };
    let limit = if face { 80 } else { 60 };
    let mut text = String::new();
    for (n, line) in lines.iter().enumerate() {
        if n > 0 {
            text.push('\n');
        }
        if line.len() <= limit || !line.contains(' ') {
            text.push_str(line);
            continue;
        }
        let split_at = (line.split(' ').count() / 2).saturating_sub(1);
        for (i, word) in line.split(' ').enumerate() {
            if i > 0 {
                text.push(' ');
            }
            if i == split_at {
                text.push('\n');
            }
            text.push_str(word);
        }
    }
    Ok(text)
}

pub fn plan_translations(
    plan: &ApplyPlan,
    is_comment: bool,
    autoline: bool,
    replacements: Option<&HashMap<String, String>>,
) -> OpResult<(Vec<Translation>, TranslationQualityReport)> {
    let mut items = Vec::new();
    let mut candidates = Vec::new();
    let mut external = None;
    for (bucket_index, bucket) in plan.buckets.iter().enumerate() {
        for entry in &bucket.entries {
            if entry.extraction_only_comment() || (entry.conf.is_some() && is_comment) {
                continue;
            }
            let id = entry.id();
            let text = match replacements.and_then(|r| r.get(&id)) {
                Some(text) => text.clone(),
                None => translated(bucket, entry, autoline)?,
            };
            let backup = plan.backups.get(&entry.origin_file).unwrap_or(&Value::Null);
            let mut source = read_data_path(backup, &entry.data_path).map_err(|e| {
                OperationError::new(e.code, e.message, Some(context(bucket, entry)))
            })?;
            let reference = source
                .strip_prefix("\\M[")
                .and_then(|s| s.strip_suffix(']'))
                .filter(|s| !s.is_empty() && !s.contains(['[', ']', '\r', '\n']));
            if let Some(key) = reference.filter(|_| source != text) {
                if external.is_none() {
                    external = Some(external_messages(plan)?);
                }
                source = external
                    .as_ref()
                    .and_then(|e| e.as_ref())
                    .and_then(|v| v.get(key))
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        let mut details = context(bucket, entry);
                        details["code"] = json!("RPG_TRANSLATION_SOURCE_UNAVAILABLE");
                        details["status"] = json!("not-run");
                        OperationError::new(
                            err::TRANSLATION_LINT,
                            "외부 메시지 치환의 CSV 원문을 확인할 수 없습니다",
                            Some(details),
                        )
                    })?;
            }
            candidates.push(TranslationCandidate {
                file: entry.origin_file.clone(),
                entry_id: id.clone(),
                source: source.into(),
                text: text.clone(),
            });
            items.push(Translation {
                file: entry.origin_file.clone(),
                entry_id: id,
                source: source.into(),
                text,
                entry: entry.clone(),
                bucket_index,
            });
        }
    }
    let mut quality = inspect_translations(&candidates);
    crate::validation::inspect_message_quality(plan, &items, &mut quality);
    Ok((items, quality))
}

pub(super) fn pack_extern_msg(data: &Value) -> OpResult<Vec<u8>> {
    let values = data
        .as_object()
        .ok_or_else(|| corrupt("외부 메시지 JSON이 객체가 아닙니다", None))?;
    // fast-csv quotes a pipe anywhere in a field. Marking it as a special
    // character gives csv's writer the same quoting rule for either column.
    let mut writer = csv::WriterBuilder::new()
        .comment(Some(b'|'))
        .from_writer(Vec::new());
    for (key, value) in values {
        let text = value
            .as_str()
            .ok_or_else(|| corrupt("외부 메시지 JSON 값이 문자열이 아닙니다", None))?;
        writer
            .write_record([key.replace('\0', ""), text.replace('\0', "")])
            .map_err(io_error)?;
    }
    let mut bytes = writer.into_inner().map_err(io_error)?;
    bytes.pop(); // fast-csv omits the final LF, including after an empty field.
    Ok(bytes)
}
