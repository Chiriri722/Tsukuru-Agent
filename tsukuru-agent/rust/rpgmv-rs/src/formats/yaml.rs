//! JSON-facing js-yaml 4.3.1 load/dump conventions. See yaml/LICENSE for its MIT terms.
mod dump;
mod scalar;

use super::internal;
use core_policy_rs::{js_json, types::OperationError};
use saphyr_parser::{Event, Parser, ScalarStyle, Tag};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

pub use dump::dump_yaml;

fn property_key(value: Value) -> String {
    match value {
        Value::String(s) => s,
        Value::Array(a) => a
            .into_iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    property_key(v)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
        v => js_json::stringify(&v),
    }
}

#[derive(Default)]
struct Context {
    anchors: HashMap<usize, (Value, usize)>,
    expanded_nodes: usize,
    merge_keys: usize,
}

fn tag_name(tag: Option<&Tag>) -> Result<Option<&str>, OperationError> {
    let Some(tag) = tag else { return Ok(None) };
    if tag.is_yaml_core_schema() || tag.handle.is_empty() && tag.suffix == "!" {
        return Ok(Some(&tag.suffix));
    }
    if tag.handle.is_empty() {
        if let Some(name) = tag.suffix.strip_prefix("tag:yaml.org,2002:") {
            return Ok(Some(name));
        }
    }
    Err(internal(format!("Unknown YAML tag: {}", tag.suffix)))
}

fn sequence(values: Vec<Value>, tag: Option<&str>) -> Result<Value, OperationError> {
    if matches!(tag, None | Some("!" | "seq")) {
        return Ok(Value::Array(values));
    }
    if !matches!(tag, Some("omap" | "pairs")) {
        return Err(internal("Unexpected YAML sequence tag"));
    }
    let mut seen = HashSet::new();
    let mut pairs = Vec::with_capacity(values.len());
    for value in values {
        let Value::Object(map) = value else {
            return Err(internal("Expected YAML pair"));
        };
        if map.len() != 1 {
            return Err(internal("Expected a single-key YAML pair"));
        }
        if tag == Some("omap") {
            let key = map.keys().next().unwrap();
            if !seen.insert(key.clone()) {
                return Err(internal("Duplicate YAML ordered map key"));
            }
            pairs.push(Value::Object(map));
        } else {
            let (key, value) = map.into_iter().next().unwrap();
            pairs.push(Value::Array(vec![Value::String(key), value]));
        }
    }
    Ok(Value::Array(pairs))
}

fn node<'a>(
    events: &mut impl Iterator<Item = Result<Event<'a>, OperationError>>,
    first: Event<'a>,
    ctx: &mut Context,
    depth: usize,
) -> Result<(Value, usize), OperationError> {
    if depth >= 100 {
        return Err(internal("nesting exceeded maxDepth (100)"));
    }
    let mut nodes = 1;
    let (value, id) = match first {
        Event::Scalar(text, style, id, tag) => {
            let value = if let Some(tag) = tag_name(tag.as_deref())? {
                scalar::explicit(&text, tag, style == ScalarStyle::Plain && text.is_empty())?
            } else if style == ScalarStyle::Plain {
                scalar::implicit(&text).unwrap_or_else(|| Value::String(text.to_string()))
            } else {
                Value::String(text.to_string())
            };
            (value, id)
        }
        Event::SequenceStart(id, tag) => {
            let mut values = Vec::new();
            loop {
                let e = events
                    .next()
                    .ok_or_else(|| internal("Incomplete YAML sequence"))??;
                if matches!(e, Event::SequenceEnd) {
                    break;
                }
                let (v, size) = node(events, e, ctx, depth + 1)?;
                nodes += size;
                values.push(v);
            }
            (sequence(values, tag_name(tag.as_deref())?)?, id)
        }
        Event::MappingStart(id, tag) => {
            let kind = tag_name(tag.as_deref())?;
            if !matches!(kind, None | Some("!" | "map" | "set")) {
                return Err(internal("Unexpected YAML mapping tag"));
            }
            let mut object = Map::new();
            let mut own = HashSet::new();
            loop {
                let key = events
                    .next()
                    .ok_or_else(|| internal("Incomplete YAML mapping"))??;
                if matches!(key, Event::MappingEnd) {
                    break;
                }
                let merge = match &key {
                    Event::Scalar(text, style, _, tag) => {
                        let name = tag_name(tag.as_deref())?;
                        name == Some("merge")
                            || (name.is_none() && *style == ScalarStyle::Plain && text == "<<")
                    }
                    _ => false,
                };
                let (key, key_size) = node(events, key, ctx, depth + 1)?;
                let event = events
                    .next()
                    .ok_or_else(|| internal("Missing YAML mapping value"))??;
                let (value, size) = node(events, event, ctx, depth + 1)?;
                nodes += key_size + size;
                if merge {
                    let items = match value {
                        Value::Array(a) => a,
                        v => vec![v],
                    };
                    for item in items {
                        let Value::Object(fields) = item else {
                            return Err(internal("Cannot merge mappings"));
                        };
                        ctx.merge_keys += fields.len();
                        if ctx.merge_keys > 10_000 {
                            return Err(internal("Total merge keys exceeded limit"));
                        }
                        for (k, v) in fields {
                            object.entry(k).or_insert(v);
                        }
                    }
                } else {
                    let key = property_key(key);
                    if !own.insert(key.clone()) {
                        return Err(internal("Duplicated mapping key"));
                    }
                    object.insert(key, value);
                }
            }
            if kind == Some("set") && !object.values().all(Value::is_null) {
                return Err(internal("Expected null YAML set members"));
            }
            (Value::Object(object), id)
        }
        Event::Alias(id) => {
            let (value, size) = ctx
                .anchors
                .get(&id)
                .ok_or_else(|| internal("Missing or cyclic YAML alias"))?;
            ctx.expanded_nodes += size;
            // Saphyr's default budget protects conversion to a JSON value tree.
            if ctx.expanded_nodes > 100_000 {
                return Err(internal("YAML alias expansion exceeds node limit"));
            }
            return Ok((value.clone(), *size));
        }
        _ => return Err(internal("Expected a YAML value")),
    };
    if id != 0 {
        ctx.anchors.insert(id, (value.clone(), nodes));
    }
    Ok((value, nodes))
}

pub fn load_yaml(text: &str) -> Result<Value, OperationError> {
    let mut events = Parser::new_from_str(text.trim_start_matches('\u{feff}'))
        .map(|result| result.map(|(event, _)| event).map_err(internal));
    let mut ctx = Context::default();
    let mut result = None;
    while let Some(event) = events.next() {
        if let Event::DocumentStart(_) = event? {
            if result.is_some() {
                return Err(internal("Expected a single YAML document"));
            }
            let first = events
                .next()
                .ok_or_else(|| internal("Missing YAML document"))??;
            result = Some(node(&mut events, first, &mut ctx, 0)?.0);
        }
    }
    let mut value = result.unwrap_or(Value::Null);
    js_json::order_keys(&mut value);
    Ok(value)
}
