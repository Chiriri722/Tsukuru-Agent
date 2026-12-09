use super::{issue, map_file, number, Parsed};
use serde_json::Value;
use std::collections::HashSet;

fn records<'a>(parsed: &'a Parsed, file: &str) -> &'a [Value] {
    parsed
        .get(file)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn key(id: f64) -> u64 {
    if id == 0.0 {
        0
    } else {
        id.to_bits()
    }
}

fn ids(parsed: &Parsed, file: &str) -> HashSet<u64> {
    records(parsed, file)
        .iter()
        .filter_map(|item| item["id"].as_f64().map(key))
        .collect()
}

struct Targets<'a> {
    file: &'a str,
    ids: HashSet<u64>,
}
impl<'a> Targets<'a> {
    fn new(parsed: &Parsed, file: &'a str) -> Self {
        Self {
            file,
            ids: ids(parsed, file),
        }
    }

    fn check(
        &self,
        issues: &mut Vec<Value>,
        source: &str,
        path: &str,
        value: &Value,
        positive_only: bool,
    ) {
        if let Some(id) = value.as_f64() {
            if (!positive_only || id > 0.0) && !self.ids.contains(&key(id)) {
                issues.push(issue(
                    "RPG_REFERENCE_MISSING",
                    "error",
                    Some(source),
                    Some(path),
                    &format!("RPG 참조 대상이 없습니다: {}#{}", self.file, number(value)),
                ));
            }
        }
    }
}

pub(super) fn inspect(parsed: &Parsed, issues: &mut Vec<Value>) {
    let classes = Targets::new(parsed, "Classes.json");
    let skills = Targets::new(parsed, "Skills.json");
    let enemies = Targets::new(parsed, "Enemies.json");
    let common = Targets::new(parsed, "CommonEvents.json");
    let maps = Targets::new(parsed, "MapInfos.json");
    for (i, actor) in records(parsed, "Actors.json").iter().enumerate().skip(1) {
        classes.check(
            issues,
            "Actors.json",
            &format!("{i}.classId"),
            &actor["classId"],
            true,
        );
    }
    for (file, group, field, target) in [
        ("Classes.json", "learnings", "skillId", &skills),
        ("Enemies.json", "actions", "skillId", &skills),
        ("Troops.json", "members", "enemyId", &enemies),
    ] {
        for (i, item) in records(parsed, file).iter().enumerate().skip(1) {
            for (j, link) in item[group].as_array().into_iter().flatten().enumerate() {
                target.check(
                    issues,
                    file,
                    &format!("{i}.{group}.{j}.{field}"),
                    &link[field],
                    true,
                );
            }
        }
    }
    for (index, item) in records(parsed, "MapInfos.json").iter().enumerate().skip(1) {
        if !item.is_object() && !item.is_array() {
            continue;
        }
        let id = if item["id"].is_number() {
            number(&item["id"])
        } else {
            index.to_string()
        };
        let filename = format!(
            "Map{}{}.json",
            "0".repeat(3usize.saturating_sub(id.len())),
            id
        );
        if !parsed.contains_key(&filename) {
            issues.push(issue(
                "RPG_MAP_FILE_MISSING",
                "error",
                Some("MapInfos.json"),
                Some(&id),
                &format!("MapInfos 항목의 맵 파일이 없습니다: {filename}"),
            ));
        }
    }
    for (file, map) in parsed.iter().filter(|(name, _)| map_file(name, true)) {
        for (event_idx, event) in map["events"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .skip(1)
        {
            for (page_idx, page) in event["pages"].as_array().into_iter().flatten().enumerate() {
                for (cmd_idx, cmd) in page["list"].as_array().into_iter().flatten().enumerate() {
                    let args = &cmd["parameters"];
                    if !args.is_array() {
                        continue;
                    }
                    let path = format!("{event_idx}.pages.{page_idx}.list.{cmd_idx}");
                    match cmd["code"].as_f64() {
                        Some(117.0) => common.check(issues, file, &path, &args[0], false),
                        Some(201.0) if args[0].as_f64() == Some(0.0) => {
                            maps.check(issues, file, &path, &args[1], false)
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    if let Some(system) = parsed.get("System.json") {
        maps.check(
            issues,
            "System.json",
            "startMapId",
            &system["startMapId"],
            true,
        );
    }
}
