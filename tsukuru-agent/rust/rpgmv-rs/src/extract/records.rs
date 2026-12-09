use super::{error, Extractor, Options};
use core_policy_rs::{js_json, types::OperationError};
use serde_json::{json, Map, Value};
use std::path::Path;

pub(super) fn is_map(name: &str) -> bool {
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let Some(suffix) = stem.strip_prefix("Map") else {
        return false;
    };
    if suffix.is_empty() {
        return true;
    }
    let s = suffix.trim_start_matches(js_space);
    let s = s.strip_prefix(['-', '+']).unwrap_or(s);
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return hex.starts_with(|c: char| c.is_ascii_hexdigit());
    }
    s.starts_with(|c: char| c.is_ascii_digit())
}

pub(super) fn kind(name: &str, extended: bool) -> Option<&'static str> {
    Some(match name {
        _ if is_map(name) => "map",
        "Actors.json" => "actor",
        "Armors.json" | "Items.json" | "Weapons.json" => "item",
        "Classes.json" => "class",
        "CommonEvents.json" => "events",
        "Skills.json" => "skill",
        "States.json" => "state",
        "System.json" => "sys",
        "Enemies.json" => "enemy",
        "Troops.json" => "troop",
        "ext_plugins.json" => "plugin",
        "Animations.json" | "Tilesets.json" => return None,
        _ if extended => "ex",
        _ => return None,
    })
}

fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

pub(super) fn numeric(s: &str) -> bool {
    let s = s.trim_matches(js_space);
    if s.is_empty() || matches!(s, "Infinity" | "+Infinity" | "-Infinity") {
        return true;
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return !rest.is_empty() && rest.chars().all(|c| c.is_digit(radix));
        }
    }
    !s.to_ascii_lowercase().contains("inf") && s.parse::<f64>().is_ok_and(|n| !n.is_nan())
}

fn plugin_ignored(v: &Value) -> bool {
    match v {
        Value::Null | Value::Number(_) | Value::Bool(_) => true,
        Value::String(s) => {
            numeric(s) || matches!(s.as_str(), "false" | "true" | "on" | "off" | "auto")
        }
        Value::Array(_) => numeric(&js_json::js_text(Some(v))),
        _ => false,
    }
}

fn lookup<'a>(data: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = data;
    for component in path.split('.') {
        current = match current {
            Value::Array(array) => array.get(
                component
                    .parse::<usize>()
                    .ok()
                    .filter(|i| i.to_string() == component)?,
            )?,
            _ => current.get(component)?,
        };
    }
    Some(current)
}

fn array(data: &Value) -> &[Value] {
    data.as_array().map(Vec::as_slice).unwrap_or(&[])
}

// Keep insertion order for ordinary property names, then enumerate integer names first as Object.keys does.
pub(super) struct Records<'a> {
    data: &'a Value,
    records: Value,
    state: &'a mut Extractor,
    cfg: &'a Options,
}

impl<'a> Records<'a> {
    pub(super) fn collect(
        data: &'a Value,
        ty: &str,
        state: &'a mut Extractor,
        cfg: &'a Options,
    ) -> Result<Map<String, Value>, OperationError> {
        if data.is_null() {
            return Err(error("RPG JSON 입력의 최상위 값이 null입니다"));
        }
        let mut out = Self {
            data,
            records: json!({}),
            state,
            cfg,
        };
        match ty {
            "ex" => out.walk(data, "", "ext", None, false),
            "map" => out.map()?,
            "sys" => out.system(),
            "troop" => {
                for (i, troop) in array(data).iter().enumerate() {
                    out.pages(&format!("{i}.pages"), &troop["pages"])?;
                }
            }
            _ => out.database(ty)?,
        }
        js_json::order_keys(&mut out.records);
        Ok(out
            .records
            .as_object_mut()
            .map(std::mem::take)
            .unwrap_or_default())
    }

    fn comment_entry(&mut self, text: &str, route: &str) {
        let key = format!("comment_{}", self.records.as_object().unwrap().len());
        self.records[key] = json!({"text":text,"route":route,"conf":{"isComment":true}});
    }

    fn comment(&mut self, text: &str, force: bool) {
        if force || !self.state.had_comment {
            self.comment_entry(text, "");
            self.state.had_comment = true;
        }
    }

    fn add(&mut self, path: &str, route: &str, split: bool, conf: Option<&Value>) {
        let Some(text) = lookup(self.data, path).and_then(Value::as_str) else {
            return;
        };
        if text.is_empty() && !self.cfg.add_empty {
            return;
        }
        if route == "note" || split {
            self.comment_entry("-----", route);
        }
        self.records[path] = json!({"text":text,"route":route,"conf":conf});
        self.state.had_comment = false;
    }

    fn note(&mut self, path: &str, value: &Value) {
        if self.cfg.note && self.cfg.matches(value) {
            self.add(path, "note", false, None);
        }
    }

    fn map(&mut self) -> Result<(), OperationError> {
        if self.cfg.one_map {
            self.comment("------- MAP -------", false);
        }
        self.add("displayName", "", false, None);
        self.note("note", &self.data["note"]);
        for (i, event) in array(&self.data["events"]).iter().enumerate() {
            if event["pages"].is_array() || event["pages"].is_object() {
                self.note(&format!("events.{i}.note"), &event["note"]);
                self.pages(&format!("events.{i}.pages"), &event["pages"])?;
            }
        }
        Ok(())
    }

    fn system(&mut self) {
        for field in [
            "armorTypes",
            "currencyUnit",
            "elements",
            "equipTypes",
            "gameTitle",
            "skillTypes",
            "terms.basic",
            "terms.commands",
            "terms.params",
            "terms.messages",
            "weaponTypes",
        ] {
            if matches!(field, "currencyUnit" | "gameTitle") {
                self.add(field, "", false, None);
            } else if let Some(value) = lookup(self.data, field) {
                if let Some(obj) = value.as_object().filter(|_| field == "terms.messages") {
                    for key in obj.keys() {
                        self.add(&format!("{field}.{key}"), "", true, None);
                    }
                } else {
                    for i in 0..array(value).len() {
                        self.add(&format!("{field}.{i}"), "", true, None);
                    }
                }
            }
        }
    }

    fn database(&mut self, ty: &str) -> Result<(), OperationError> {
        let fields: &[&str] = match ty {
            "actor" => &["name", "nickname", "profile"],
            "class" => &["name", "learnings.name"],
            "skill" => &["description", "message1", "message2", "name"],
            "state" => &[
                "description",
                "message1",
                "message2",
                "message3",
                "message4",
                "name",
            ],
            "enemy" => &["name"],
            "item" => &["name", "description"],
            _ => &[],
        };
        for (i, entry) in array(self.data).iter().enumerate() {
            if !entry.is_object() && !entry.is_array() {
                continue;
            }
            if ty == "events" {
                self.event(&i.to_string(), entry)?;
                continue;
            }
            for field in fields {
                self.add(&format!("{i}.{field}"), "", true, None);
            }
            if ty != "plugin" {
                self.note(&format!("{i}.note"), &entry["note"]);
                continue;
            }
            let params = &entry["parameters"];
            if params.is_null() {
                return Err(error("RPG 플러그인 parameters 객체가 없습니다"));
            }
            let mut shown = false;
            if let Some(map) = params.as_object() {
                for (key, value) in map {
                    if plugin_ignored(value) {
                        continue;
                    }
                    let name = entry["name"].as_str().unwrap_or("");
                    if !shown {
                        self.comment(
                            &format!("//== {} ==//", js_json::js_text(entry.get("name"))),
                            true,
                        );
                        shown = true;
                    }
                    self.comment(&format!("--- {key}"), true);
                    self.add(&format!("{i}.parameters.{key}"), name, false, None);
                    self.comment("", false);
                }
            }
        }
        Ok(())
    }

    fn pages(&mut self, path: &str, pages: &Value) -> Result<(), OperationError> {
        for (i, page) in array(pages).iter().enumerate() {
            if page["list"].is_array() || page["list"].is_object() {
                self.event(&format!("{path}.{i}"), page)?;
            }
        }
        Ok(())
    }

    fn event(&mut self, path: &str, d: &Value) -> Result<(), OperationError> {
        self.note(&format!("{path}.note"), &d["note"]);
        for (i, command) in array(&d["list"]).iter().enumerate() {
            if command.is_null() {
                return Err(error(format!(
                    "RPG 이벤트 명령이 null입니다: {path}.list.{i}"
                )));
            }
            self.state.event_id += 1;
            let Some(code) = command["code"].as_f64() else {
                continue;
            };
            if code.fract() != 0.0 {
                continue;
            }
            let code = code as i64;
            let route = match code {
                401 | 102 | 405 | 101 | 105 => "",
                356 | 357 if self.cfg.script => "script",
                355 | 655 if self.cfg.javascript => "javascript",
                108 | 408 if self.cfg.note => "note2",
                _ => continue,
            };
            let params = &command["parameters"];
            if params.is_null() {
                continue;
            }
            if matches!(code, 101 | 102 | 105) {
                self.comment(&format!("--- {code} ---"), false);
            }
            let conf = json!({"type":"event","code":code,"eid":self.state.event_id,"face":false});
            for (j, param) in array(params).iter().enumerate() {
                if code == 105 || (code == 101 && j != 4) {
                    continue;
                }
                self.walk(
                    param,
                    &format!("{path}.list.{i}.parameters.{j}"),
                    route,
                    Some(&conf),
                    matches!(code, 356 | 355 | 108 | 408 | 357),
                );
            }
        }
        Ok(())
    }

    fn walk(&mut self, value: &Value, path: &str, route: &str, conf: Option<&Value>, filter: bool) {
        let child = |key: &str| {
            if path.is_empty() {
                key.to_owned()
            } else {
                format!("{path}.{key}")
            }
        };
        match value {
            Value::Array(array) => {
                for (index, v) in array.iter().enumerate() {
                    self.walk(v, &child(&index.to_string()), route, conf, filter);
                }
            }
            Value::Object(map) => {
                for (key, v) in map {
                    self.walk(v, &child(key), route, conf, filter);
                }
            }
            _ if !filter || self.cfg.matches(value) => self.add(path, route, false, conf),
            _ => {}
        }
    }
}
