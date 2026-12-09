//! JSON used in game files follows ECMAScript number formatting and property enumeration.
use serde_json::{Map, Value};

fn array_index(key: &str) -> Option<u32> {
    if key.is_empty() || key.starts_with('+') || (key.len() > 1 && key.starts_with('0')) {
        return None;
    }
    key.parse::<u32>().ok().filter(|&index| index != u32::MAX)
}

pub fn order_keys(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if map.keys().any(|key| array_index(key).is_some()) {
                let mut entries: Vec<_> = std::mem::take(map).into_iter().collect();
                entries.sort_by_key(|(key, _)| array_index(key).unwrap_or(u32::MAX));
                map.extend(entries);
            }
            map.values_mut().for_each(order_keys);
        }
        Value::Array(items) => items.iter_mut().for_each(order_keys),
        _ => {}
    }
}

pub fn parse(text: &str) -> Result<Value, serde_json::Error> {
    let mut value = serde_json::from_str(text)?;
    order_keys(&mut value);
    Ok(value)
}

pub fn js_text(value: Option<&Value>) -> String {
    match value {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(_)) => "[object Object]".into(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                if item.is_null() {
                    String::new()
                } else {
                    js_text(Some(item))
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(value) => stringify(value),
    }
}

pub fn stringify(value: &Value) -> String {
    pretty(value, 0)
}

pub fn pretty(value: &Value, indent: usize) -> String {
    let mut out = String::new();
    write_value(value, indent.min(10), 0, &mut out);
    out
}

fn next_line(out: &mut String, indent: usize, depth: usize) {
    if indent > 0 {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', indent * depth));
    }
}

fn write_object(map: &Map<String, Value>, indent: usize, depth: usize, out: &mut String) {
    out.push('{');
    let mut first = true;
    let mut write_field = |key: &String, value: &Value| {
        if !first {
            out.push(',');
        }
        first = false;
        next_line(out, indent, depth + 1);
        out.push_str(&serde_json::to_string(key).expect("a JSON key is a string"));
        out.push_str(if indent > 0 { ": " } else { ":" });
        write_value(value, indent, depth + 1, out);
    };
    if map.keys().any(|key| array_index(key).is_some()) {
        let mut fields: Vec<_> = map.iter().collect();
        fields.sort_by_key(|(key, _)| array_index(key).unwrap_or(u32::MAX));
        for (key, value) in fields {
            write_field(key, value);
        }
    } else {
        for (key, value) in map {
            write_field(key, value);
        }
    }
    if !map.is_empty() {
        next_line(out, indent, depth);
    }
    out.push('}');
}

fn write_value(value: &Value, indent: usize, depth: usize, out: &mut String) {
    match value {
        Value::Object(map) => write_object(map, indent, depth, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                next_line(out, indent, depth + 1);
                write_value(item, indent, depth + 1, out);
            }
            if !items.is_empty() {
                next_line(out, indent, depth);
            }
            out.push(']');
        }
        Value::Number(n) => {
            let number = n.as_f64().expect("a JSON number is finite");
            out.push_str(ryu_js::Buffer::new().format_finite(number));
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_keys_js_numbers_and_indentation_match_json_stringify() {
        let value: Value =
            serde_json::from_str(r#"{"z":[1e-6,1e-7],"10":-0.0,"2":9007199254740993,"01":{}}"#)
                .unwrap();
        assert_eq!(
            stringify(&value),
            r#"{"2":9007199254740992,"10":0,"z":[0.000001,1e-7],"01":{}}"#
        );
        assert_eq!(pretty(&value, 2), "{\n  \"2\": 9007199254740992,\n  \"10\": 0,\n  \"z\": [\n    0.000001,\n    1e-7\n  ],\n  \"01\": {}\n}");
        assert_eq!(
            parse(&stringify(&value))
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .next()
                .unwrap(),
            "2"
        );
    }
}
