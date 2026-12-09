use super::{digest, invalid, text, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

fn priority(definition: &Value) -> u8 {
    match text(&definition["priority"]) {
        "user" => 3,
        "manual" => 2,
        "derived" => 1,
        _ => 0,
    }
}

fn definitions(entries: &[Value]) -> Result<Vec<&Value>> {
    let mut seen = HashMap::new();
    let mut winners = HashMap::new();
    for definition in entries {
        let term = text(&definition["term"]);
        if term.is_empty() {
            return Err(invalid("빈 용어는 사용할 수 없습니다"));
        }
        let translation = text(&definition["translation"]);
        let rank = priority(definition);
        if seen
            .insert((term, rank), translation)
            .is_some_and(|old| old != translation)
        {
            return Err(invalid("동일 우선순위 용어 정의가 충돌합니다"));
        }
        let winner = winners.entry(term).or_insert(definition);
        if priority(winner) < rank {
            *winner = definition;
        }
    }
    let mut result: Vec<_> = winners.into_values().collect();
    result.sort_by(|a, b| {
        let a = text(&a["term"]);
        let b = text(&b["term"]);
        b.encode_utf16()
            .count()
            .cmp(&a.encode_utf16().count())
            .then_with(|| a.encode_utf16().cmp(b.encode_utf16()))
    });
    Ok(result)
}

fn collect_matches<'a>(definitions: &[&'a Value], source: &str, selected: &mut HashSet<&'a str>) {
    // For scalar strings, two matched intervals overlap in UTF-8 iff they overlap in UTF-16.
    let mut occupied = vec![false; source.len()];
    for definition in definitions {
        let term = text(&definition["term"]);
        let mut cursor = 0;
        while let Some(offset) = source[cursor..].find(term) {
            let start = cursor + offset;
            let end = start + term.len();
            if !occupied[start..end].iter().any(|&v| v) {
                selected.insert(term);
                occupied[start..end].fill(true);
            }
            // Overlapping occurrences also participate in Node's longest-term-first selection.
            cursor = start + term.chars().next().map_or(0, char::len_utf8);
        }
    }
}

pub(super) fn preview(report: &Value, config: &Value) -> Result<Value> {
    let empty = json!({"version":null,"entries":[]});
    let glossary = config
        .get("glossary")
        .filter(|v| !v.is_null())
        .unwrap_or(&empty);
    let definitions = definitions(
        glossary["entries"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]),
    )?;
    let rows = report["entries"]
        .as_array()
        .expect("review contains entries");
    let groups = report["groups"].as_array().expect("review contains groups");
    let mut selected = HashSet::new();
    for source in rows
        .iter()
        .filter(|row| row["supported"] == true)
        .filter_map(|row| row["source"].as_str())
    {
        collect_matches(&definitions, source, &mut selected);
    }
    for group in groups {
        for line in group["lines"].as_array().into_iter().flatten() {
            collect_matches(&definitions, text(&line["source"]), &mut selected);
        }
    }
    let relevant: Vec<_> = definitions
        .iter()
        .filter(|d| selected.contains(text(&d["term"])))
        .collect();
    let max = config["maxTerms"].as_u64().unwrap_or(32) as usize;
    let ids: Vec<_> = rows
        .iter()
        .filter(|row| row["supported"] == true)
        .map(|row| &row["id"])
        .collect();
    let mut preview = json!({"mode":"offline","approved":false,
        "sourceLanguage":config["sourceLanguage"],"targetLanguage":config["targetLanguage"],"entryIds":ids,
        "glossaryVersion":glossary["version"],"glossaryHash":digest(glossary),
        "terms":&relevant[..relevant.len().min(max)],"omittedTerms":relevant.len().saturating_sub(max)});
    preview["requestHash"] = digest(&json!([report, preview])).into();
    Ok(preview)
}
