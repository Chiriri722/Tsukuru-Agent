use crate::{apply, recovery::lookup, validation::message_blocks};
use core_policy_rs::{
    contracts::read_extract_manifest,
    js_json,
    manifest::sha256_text,
    types::{error_codes as codes, OperationError},
};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::LazyLock,
};

mod glossary;

type Result<T> = std::result::Result<T, OperationError>;

fn invalid(message: &str) -> OperationError {
    OperationError::new(codes::REQUEST_INVALID, message, None)
}
fn mapping(message: &str) -> OperationError {
    OperationError::new(codes::MAPPING_CORRUPT, message, None)
}
fn digest(value: &Value) -> String {
    sha256_text(&js_json::stringify(value))
}
fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn selected<'a>(entries: &'a [Value], options: &Value) -> Result<Vec<&'a Value>> {
    if let Some(ids) = options["entryIds"].as_array() {
        let distinct: HashSet<_> = ids.iter().filter_map(Value::as_str).collect();
        let known: HashSet<_> = entries
            .iter()
            .filter_map(|entry| entry["id"].as_str())
            .collect();
        if distinct.len() != ids.len() || !distinct.is_subset(&known) {
            return Err(invalid("review ID가 중복되었거나 manifest에 없습니다"));
        }
        return Ok(entries
            .iter()
            .filter(|entry| distinct.contains(text(&entry["id"])))
            .collect());
    }
    let offset = options["offset"].as_u64().unwrap_or(0) as usize;
    if offset != 0 && offset >= entries.len() {
        return Err(invalid("review offset이 항목 수를 벗어납니다"));
    }
    let limit = options["limit"].as_u64().unwrap_or(100) as usize;
    Ok(entries.iter().skip(offset).take(limit).collect())
}

fn command(backup: &Value, path: &str) -> Option<Value> {
    static COMMAND: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.*\.list)\.([0-9]+)\.parameters(?:\.|$)").unwrap());
    static EVENT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:events\.)?([0-9]+)\.").unwrap());
    static PAGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|\.)pages\.([0-9]+)\.").unwrap());
    let matched = COMMAND.captures(path)?;
    let list = &matched[1];
    let index = matched[2].parse::<usize>().ok()?;
    let raw = lookup(backup, list)?.get(index)?;
    let code = raw["code"].as_i64()?;
    let mut out = json!({"code":code,"index":index,"listPath":list});
    if let Some(indent) = raw["indent"].as_i64() {
        out["indent"] = indent.into();
    }
    for (key, pattern) in [("eventIndex", &*EVENT), ("pageIndex", &*PAGE)] {
        if let Some(num) = pattern
            .captures(list)
            .and_then(|m| m[1].parse::<u64>().ok())
        {
            out[key] = num.into();
        }
    }
    Some(out)
}

fn category(entry: &Value, command: Option<&Value>) -> &'static str {
    let code = command.and_then(|c| c["code"].as_i64());
    let qpath = text(&entry["mv"]["qpath"]).to_ascii_lowercase();
    let path = text(&entry["dataPath"]);
    let field = path.rsplit_once('.').map(|(_, field)| field).unwrap_or("");
    if matches!(code, Some(101 | 401 | 405)) {
        return "dialogue";
    }
    if matches!(code, Some(102 | 402)) {
        return "choice";
    }
    if qpath.contains("note") || path == "note" || field == "note" {
        return "note";
    }
    if qpath.contains("plugin") || matches!(code, Some(356 | 357)) {
        return "plugin";
    }
    if qpath.contains("script") || matches!(code, Some(355 | 655)) {
        return "script";
    }
    if text(&entry["sourceFile"])
        .to_ascii_lowercase()
        .ends_with("system.json")
    {
        return "system";
    }
    if matches!(field, "name" | "nickname" | "profile" | "description")
        || field
            .strip_prefix("message")
            .is_some_and(|suffix| suffix.bytes().all(|b| b.is_ascii_digit()))
    {
        return "database";
    }
    "other"
}

fn review_rows(
    buckets: &[Value],
    backups: &Map<String, Value>,
    entries: &[Value],
    translations: &[Value],
    options: &Value,
) -> Result<Vec<Value>> {
    let by_id: HashMap<_, _> = translations
        .iter()
        .map(|item| (text(&item["entryId"]), item))
        .collect();
    let by_file: HashMap<_, _> = buckets
        .iter()
        .map(|bucket| (text(&bucket["extractFile"]), bucket))
        .collect();
    let mut rows = Vec::new();
    for entry in selected(entries, options)? {
        let filename = text(&entry["extractFile"]).replace('\\', "/");
        let bucket = by_file
            .get(filename.as_str())
            .ok_or_else(|| mapping("review bucket이 없습니다"))?;
        let lines = bucket["lines"]
            .as_array()
            .ok_or_else(|| mapping("review bucket이 없습니다"))?;
        let start = entry["lineStart"].as_u64().unwrap_or_default() as usize;
        let end = entry["lineEnd"].as_u64().unwrap_or_default() as usize;
        let value = lines
            .iter()
            .take(end)
            .skip(start)
            .map(text)
            .collect::<Vec<_>>()
            .join("\n");
        let hash = sha256_text(&value);
        if !hash.eq_ignore_ascii_case(text(&entry["hash"])) {
            return Err(OperationError::new(
                codes::PATCH_HASH_MISMATCH,
                "review 대상의 현재 해시가 manifest와 다릅니다",
                None,
            ));
        }
        let translated = by_id.get(text(&entry["id"]));
        let source = translated.and_then(|item| item["source"].as_str());
        let file = text(&entry["sourceFile"]).replace('\\', "/");
        let command = backups
            .get(file.strip_prefix("Backup/").unwrap_or(""))
            .and_then(|b| command(b, text(&entry["dataPath"])));
        let kind = category(entry, command.as_ref());
        let state = match source {
            None => "unsupported",
            Some(s) if s == value => "source-preserved",
            Some(_) => "changed",
        };
        let mut row = json!({
            "id":entry["id"], "sourceFile":entry["sourceFile"], "dataPath":entry["dataPath"],
            "extractFile":entry["extractFile"],"lineStart":entry["lineStart"],"lineEnd":entry["lineEnd"],
            "category":kind,"source":source,"text":value,"sourceHash":source.map(sha256_text),"currentHash":hash,
            "supported":translated.is_some(),"state":state,
            "contextStatus":if kind=="dialogue" {"unavailable"} else {"not-applicable"}
        });
        if let Some(c) = command {
            row["command"] = c;
        }
        rows.push(row);
    }
    Ok(rows)
}

fn groups(backups: &Map<String, Value>, rows: &mut [Value]) -> Vec<Value> {
    let positions: HashMap<String, usize> = rows
        .iter()
        .enumerate()
        .map(|(pos, row)| (text(&row["id"]).to_owned(), pos))
        .collect();
    let mut result = Vec::new();
    for block in message_blocks(backups) {
        let Some(header) = block.header else {
            continue;
        };
        let selected: Vec<_> = block
            .lines
            .iter()
            .filter_map(|line| positions.get(&line.id))
            .collect();
        if selected.is_empty() {
            continue;
        }
        let name = header["parameters"]
            .get(4)
            .and_then(Value::as_str)
            .unwrap_or("");
        let speaker = if name.contains('\\') {
            json!({"status":"unknown","basis":"dynamic-name"})
        } else if name
            .trim_matches(|c: char| (c.is_whitespace() && c != '\u{0085}') || c == '\u{feff}')
            .is_empty()
        {
            json!({"status":"unknown","basis":"no-explicit-name"})
        } else {
            json!({"status":"explicit","name":name,"basis":"101.parameters.4"})
        };
        let id = format!("{}#{}.{}", block.file, block.list_path, block.header_index);
        for &pos in selected {
            rows[pos]["groupId"] = json!(id);
            rows[pos]["contextStatus"] = "available".into();
        }
        result.push(json!({"id":id,"file":block.file,"listPath":block.list_path,"headerIndex":block.header_index,
            "lines":&block.lines[..50.min(block.lines.len())], "omittedLines":block.lines.len().saturating_sub(50),
            "contextHash":digest(&json!([header,block.lines])), "speaker":speaker}));
    }
    result
}

fn build_parts(
    buckets: &[Value],
    backups: &Map<String, Value>,
    manifest: &Value,
    translations: &[Value],
    options: &Value,
) -> Result<Value> {
    let entries = manifest["entries"]
        .as_array()
        .ok_or_else(|| mapping("review에 필요한 원문/manifest 매핑이 유효하지 않습니다"))?;
    let mut rows = review_rows(buckets, backups, entries, translations, options)?;
    let groups = groups(backups, &mut rows);
    let bucket_hashes = buckets.iter().map(digest).collect::<Vec<_>>();
    let mut ordered: Vec<_> = backups.iter().collect();
    ordered.sort_unstable_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
    let backup_hashes = ordered
        .into_iter()
        .map(|(file, data)| digest(&json!([file, data])))
        .collect::<Vec<_>>();
    let mut report = json!({"schemaVersion":1,"kind":"rpg-review",
        "workspaceHash":digest(&json!([digest(manifest),bucket_hashes,backup_hashes])),
        "totalEntries":entries.len(), "omittedEntries":entries.len()-rows.len(),"entries":rows,"groups":groups});
    if options["preview"].is_object() {
        assert_size(&report)?;
        report["preview"] = glossary::preview(&report, &options["preview"])?;
    }
    Ok(report)
}

pub fn build(
    plan: &Value,
    manifest: &Value,
    translations: &Value,
    options: &Value,
) -> Result<Value> {
    let buckets = plan["buckets"]
        .as_array()
        .ok_or_else(|| mapping("review bucket이 없습니다"))?;
    let backups = plan["backups"]
        .as_object()
        .ok_or_else(|| mapping("review에 필요한 원문/manifest 매핑이 유효하지 않습니다"))?;
    let translations = translations
        .as_array()
        .ok_or_else(|| invalid("review translations 배열이 필요합니다"))?;
    build_parts(buckets, backups, manifest, translations, options)
}

pub fn assert_size(report: &Value) -> Result<()> {
    if js_json::pretty(report, 2).len() + 1 > 16 * 1024 * 1024 {
        return Err(OperationError::new(
            codes::RESOURCE_LIMIT_EXCEEDED,
            "review 보고서가 16 MiB를 초과했습니다. 선택 범위를 줄이세요",
            None,
        ));
    }
    Ok(())
}

pub fn workspace(data_dir: &Path, options: &Value) -> Result<Value> {
    let plan = apply::load_plan(data_dir)?;
    let path = plan
        .manifest_path
        .as_deref()
        .ok_or_else(|| mapping("review에 필요한 원문/manifest 매핑이 유효하지 않습니다"))?;
    let manifest = read_extract_manifest(path)?;
    let (translations, _) = apply::plan_translations(&plan, false, false, None)?;
    from_plan(&plan, &manifest, &translations, options)
}

/// Build a bounded report from the exact plan used for verification.
pub fn from_plan(
    plan: &apply::ApplyPlan,
    manifest: &Value,
    translations: &[apply::Translation],
    options: &Value,
) -> Result<Value> {
    let buckets = plan
        .buckets
        .iter()
        .map(|bucket| serde_json::to_value(bucket).expect("serializable RPG bucket"))
        .collect::<Vec<_>>();
    let sources = translations
        .iter()
        .map(|t| json!({"entryId":t.entry_id,"source":t.source}))
        .collect::<Vec<_>>();
    let result = build_parts(&buckets, &plan.backups, manifest, &sources, options)?;
    assert_size(&result)?;
    Ok(result)
}

pub fn report_target(data_dir: &Path, request: &Value) -> Result<std::path::PathBuf> {
    use core_policy_rs::{
        diagnostics::assert_diagnostic_report_target,
        path_safety::{find_linked_path_component, relative_path, resolve_lexical},
    };
    let report = request["options"]["review"]["reportPath"]
        .as_str()
        .ok_or_else(|| invalid("review 보고서 경로가 필요합니다"))?;
    let target = resolve_lexical(Path::new(report));
    if find_linked_path_component(&target)
        .map_err(|e| invalid(&e.to_string()))?
        .is_some()
    {
        return Err(invalid("review 출력 경로에 링크/정션이 있습니다"));
    }
    for root in [
        Some(data_dir),
        request["projectPath"].as_str().map(Path::new),
        request["outputPath"].as_str().map(Path::new),
    ]
    .into_iter()
    .flatten()
    {
        assert_diagnostic_report_target(&target, Some(root))?;
        if let Ok(real) = std::fs::canonicalize(root) {
            assert_diagnostic_report_target(&target, Some(&real))?;
        }
    }
    if request["options"]["diagnosticReportPath"]
        .as_str()
        .is_some_and(|diagnostic| {
            relative_path(&target, &resolve_lexical(Path::new(diagnostic)))
                .is_some_and(|p| p.as_os_str().is_empty())
        })
    {
        return Err(invalid("review와 진단 보고서 경로는 달라야 합니다"));
    }
    Ok(target)
}

/// Publish a requested private review after structural validation succeeded.
/// Return only artifact and count fields suitable for the public CLI response.
pub fn publish(data_dir: &Path, request: &Value, validation: &Value) -> Result<Value> {
    report_target(data_dir, request)?;
    if validation["invalidEntries"].as_u64() != Some(0) {
        return Err(mapping(
            "review에 필요한 원문/manifest 매핑이 유효하지 않습니다",
        ));
    }
    let report = workspace(data_dir, &request["options"]["review"])?;
    publish_report(data_dir, request, &report, || Ok(()))
}

pub fn publish_report(
    data_dir: &Path,
    request: &Value,
    report: &Value,
    before_publication: impl FnOnce() -> Result<()>,
) -> Result<Value> {
    use core_policy_rs::{
        contracts::{validate_contract, ContractKind},
        diagnostics::{write_diagnostic_report, DiagnosticReportOptions},
    };
    if !validate_contract(ContractKind::Review, 1, report).ok {
        return Err(OperationError::new(
            codes::INTERNAL,
            "review 결과 계약 검증 실패",
            None,
        ));
    }
    before_publication()?;
    let target = report_target(data_dir, request)?;
    write_diagnostic_report(&target, report, &DiagnosticReportOptions::default())?;
    Ok(
        json!({"artifact":target,"review":{"entries":report["entries"].as_array().map(Vec::len),"omittedEntries":report["omittedEntries"]}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gathers_original_message_context_and_independent_glossary_occurrences() {
        let data_path = "events.1.pages.0.list.1.parameters.0";
        let id = format!("Map001.json#{data_path}");
        let original = "雪山 雪";
        let plan = json!({"buckets":[{"extractFile":"Map001.txt","lines":["번역"]}],"backups":{
            "Map001.json":{"events":[null,{"pages":[{"list":[
                {"code":101,"indent":0,"parameters":["",0,0,2,"案内人"]},
                {"code":401,"indent":0,"parameters":[original]}]}]}]}}});
        let manifest = json!({"entries":[{"id":id,"hash":sha256_text("번역"),"dataPath":data_path,
            "sourceFile":"Backup/Map001.json","extractFile":"Map001.txt","lineStart":0,"lineEnd":1}]});
        let translations = json!([{"entryId":id,"source":original}]);
        let options = json!({"preview":{"sourceLanguage":"ja","targetLanguage":"ko","glossary":{"version":"1","entries":[
            {"term":"雪","translation":"눈","priority":"user"},
            {"term":"雪山","translation":"설산","priority":"manual"},
            {"term":"雪","translation":"기본","priority":"derived"}]}}});
        let report = build(&plan, &manifest, &translations, &options).unwrap();
        assert_eq!(report["groups"][0]["speaker"]["name"], "案内人");
        assert_eq!(report["entries"][0]["contextStatus"], "available");
        assert_eq!(report["preview"]["terms"][0]["translation"], "설산");
        assert_eq!(report["preview"]["terms"][1]["translation"], "눈");
        assert_eq!(report["entries"][0]["state"], "changed");
    }
}
