use super::map_file;
use crate::apply::{ApplyPlan, Translation};
use core_policy_rs::translation_lint::{
    add_translation_issue, TranslationIssue, TranslationQualityReport,
};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap};

#[derive(Serialize)]
pub struct MessageLine<'a> {
    pub id: String,
    pub source: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageBlock<'a> {
    pub file: &'a str,
    pub list_path: String,
    pub header_index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<&'a Value>,
    pub lines: Vec<MessageLine<'a>>,
}

pub fn event_lists<'a>(file: &str, data: &'a Value) -> Vec<(String, &'a [Value])> {
    let mut lists = Vec::new();
    let mut add = |prefix: String, item: &'a Value| {
        if let Some(list) = item["list"].as_array() {
            lists.push((format!("{prefix}.list"), list.as_slice()));
        }
    };
    if map_file(file, false) || file == "Troops.json" {
        let (records, prefix) = if file == "Troops.json" {
            (data, "")
        } else {
            (&data["events"], "events.")
        };
        for (id, item) in records.as_array().into_iter().flatten().enumerate() {
            for (page, value) in item["pages"].as_array().into_iter().flatten().enumerate() {
                add(format!("{prefix}{id}.pages.{page}"), value);
            }
        }
    } else if file == "CommonEvents.json" {
        for (id, event) in data.as_array().into_iter().flatten().enumerate() {
            add(id.to_string(), event);
        }
    }
    lists
}

pub fn message_blocks(backups: &Map<String, Value>) -> Vec<MessageBlock<'_>> {
    let mut blocks = Vec::new();
    for (file, data) in backups {
        for (list_path, commands) in event_lists(file, data) {
            let line = |index: usize, source| MessageLine {
                id: format!("{file}#{list_path}.{index}.parameters.0"),
                source,
            };
            let mut index = 0;
            while index < commands.len() {
                let header_index = index;
                let header = &commands[index];
                index += 1;
                let mut lines = Vec::new();
                let header = match header["code"].as_f64() {
                    Some(401.0) => {
                        lines.push(line(
                            header_index,
                            header["parameters"][0].as_str().unwrap_or(""),
                        ));
                        None
                    }
                    Some(101.0) => {
                        while let Some(record) = commands.get(index) {
                            let same_indent = match header.get("indent") {
                                Some(Value::Number(n)) => record["indent"].as_f64() == n.as_f64(),
                                Some(Value::Object(_) | Value::Array(_)) => false,
                                indent => record.get("indent") == indent,
                            };
                            if record["code"].as_f64() != Some(401.0) || !same_indent {
                                break;
                            }
                            let Some(source) = record["parameters"][0].as_str() else {
                                break;
                            };
                            lines.push(line(index, source));
                            index += 1;
                        }
                        Some(header)
                    }
                    _ => continue,
                };
                if !lines.is_empty() {
                    blocks.push(MessageBlock {
                        file,
                        list_path: list_path.clone(),
                        header_index,
                        header,
                        lines,
                    });
                }
            }
        }
    }
    blocks
}

fn quote_shape(text: &str) -> (bool, BTreeSet<char>) {
    let mut expected = Vec::new();
    let mut style = BTreeSet::new();
    let mut ascii_quote = false;
    let mut balanced = true;
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                chars.next();
            }
            '"' => {
                ascii_quote = !ascii_quote;
                style.insert(ch);
            }
            '「' | '『' | '“' | '‘' => {
                expected.push(match ch {
                    '「' => '」',
                    '『' => '』',
                    '“' => '”',
                    _ => '’',
                });
                style.insert(ch);
            }
            '」' | '』' | '”' | '’' => {
                balanced &= expected.pop() == Some(ch);
            }
            _ => {}
        }
    }
    (balanced && !ascii_quote && expected.is_empty(), style)
}

pub fn inspect_message_quality(
    plan: &ApplyPlan,
    translations: &[Translation],
    quality: &mut TranslationQualityReport,
) {
    let translated: HashMap<_, _> = translations
        .iter()
        .map(|t| (t.entry_id.as_str(), t.text.as_str()))
        .collect();
    let mut has_block = false;
    for block in message_blocks(&plan.backups) {
        let (code, severity, reason) = if block.header.is_none() {
            (
                "RPG_MESSAGE_CONTEXT_UNAVAILABLE",
                "warning",
                "401 command has no contiguous 101 header at the same indent",
            )
        } else {
            has_block = true;
            let before = quote_shape(
                &block
                    .lines
                    .iter()
                    .map(|l| l.source)
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            let after = quote_shape(
                &block
                    .lines
                    .iter()
                    .map(|l| translated.get(l.id.as_str()).copied().unwrap_or(l.source))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            if !after.0 {
                let reason = if before.0 {
                    "unbalanced within one 101/401 message block"
                } else {
                    "source block already unbalanced; review retained fragments"
                };
                ("RPG_MESSAGE_QUOTES", "warning", reason)
            } else if before.0 && before.1 != after.1 {
                (
                    "RPG_MESSAGE_QUOTE_STYLE",
                    "info",
                    "balanced quote-style change; confirm intended rendering",
                )
            } else {
                continue;
            }
        };
        if severity == "warning" {
            quality.context = "needs-review".into();
        }
        add_translation_issue(
            quality,
            TranslationIssue {
                code: code.into(),
                severity: severity.into(),
                reason: Some(reason.into()),
                file: block.file.into(),
                entry_id: Some(block.lines[0].id.clone()),
            },
        );
    }
    if quality.context != "needs-review" {
        quality.context = if has_block { "pass" } else { "not-run" }.into();
    }
}
