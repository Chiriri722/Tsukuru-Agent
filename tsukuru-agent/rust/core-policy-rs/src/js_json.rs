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

/// Recover the current container and whether the last complete string was an object key.
/// serde_json groups several different truncated inputs under one EOF error.
fn context(prefix: &str) -> (Option<u8>, bool) {
    let mut parents = Vec::new();
    let mut string = false;
    let mut was_key = false;
    let mut previous = None;
    let mut bytes = prefix.bytes();
    while let Some(byte) = bytes.next() {
        if string {
            match byte {
                b'\\' => {
                    bytes.next();
                }
                b'"' => {
                    string = false;
                    previous = Some(byte);
                }
                _ => {}
            }
        } else {
            match byte {
                b'"' => {
                    was_key =
                        parents.last() == Some(&b'{') && matches!(previous, Some(b'{' | b','));
                    string = true;
                }
                b'{' | b'[' => parents.push(byte),
                b'}' | b']' => {
                    parents.pop();
                }
                b' ' | b'\t' | b'\r' | b'\n' => continue,
                _ => {}
            }
            previous = Some(byte);
        }
    }
    (parents.pop(), was_key)
}

pub fn syntax_error(text: &str, error: &serde_json::Error) -> String {
    // V8 reports positions in UTF-16 code units. serde_json columns count bytes.
    let line_start: usize = text
        .split_inclusive('\n')
        .take(error.line().saturating_sub(1))
        .map(str::len)
        .sum();
    let mut byte = if error.is_eof() {
        text.len()
    } else {
        (line_start + error.column().saturating_sub(1)).min(text.len())
    };
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    let description = error.to_string();
    let description = description
        .split(" at line ")
        .next()
        .unwrap_or(&description);
    let mut kind = description;
    if matches!(kind, "EOF while parsing a string" | "invalid escape") {
        let prefix = &text[..byte];
        if let Some((slash, _)) = prefix.rmatch_indices("\\u").next() {
            let escaped = prefix[..slash]
                .bytes()
                .rev()
                .take_while(|b| *b == b'\\')
                .count()
                % 2
                != 0;
            if !escaped && byte - slash <= 6 {
                let start = slash + 2;
                let digits = text.as_bytes()[start..]
                    .iter()
                    .take(4)
                    .take_while(|b| b.is_ascii_hexdigit())
                    .count();
                if digits < 4 {
                    byte = start + digits;
                    kind = "invalid unicode escape";
                }
            }
        }
    }
    let prefix = &text[..byte];
    let prior = prefix
        .trim_end_matches([' ', '\t', '\r', '\n'])
        .chars()
        .next_back();
    let positional = match kind {
        "key must be a string" | "EOF while parsing an object" if prior == Some('{') => {
            Some("Expected property name or '}'")
        }
        "key must be a string"
        | "trailing comma"
        | "EOF while parsing an object"
        | "EOF while parsing a value"
            if prior == Some(',') && context(prefix).0 == Some(b'{') =>
        {
            Some("Expected double-quoted property name")
        }
        "expected `:`" => Some("Expected ':' after property name"),
        "EOF while parsing an object" if prior == Some('"') && context(prefix).1 => {
            Some("Expected ':' after property name")
        }
        "expected `,` or `]`" | "EOF while parsing a list"
            if prior != Some('[') && prior != Some(',') =>
        {
            Some("Expected ',' or ']' after array element")
        }
        "expected `,` or `}`" | "EOF while parsing an object" => {
            Some("Expected ',' or '}' after property value")
        }
        "invalid number" | "EOF while parsing a value" if prefix.ends_with('.') => {
            Some("Unterminated fractional number")
        }
        "invalid number" | "EOF while parsing a value"
            if prefix.trim_end_matches(['+', '-']).ends_with(['e', 'E']) =>
        {
            Some("Exponent part is missing a number")
        }
        "invalid number" | "EOF while parsing a value" if prefix.ends_with('-') => {
            Some("No number after minus sign")
        }
        "invalid number" if prior == Some('0') => Some("Unexpected number"),
        "invalid unicode escape" => Some("Bad Unicode escape"),
        "EOF while parsing a string"
            if prefix.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 0 =>
        {
            Some("Unterminated string")
        }
        "invalid escape" => Some("Bad escaped character"),
        "control character (\\u0000-\\u001F) found while parsing a string" => {
            Some("Bad control character in string literal")
        }
        "trailing characters" => Some("Unexpected non-whitespace character after JSON"),
        _ => None,
    };
    if let Some(label) = positional {
        let units = prefix.encode_utf16().count();
        let lines = prefix.replace("\r\n", "\n").replace('\r', "\n");
        let line = lines.bytes().filter(|b| *b == b'\n').count() + 1;
        let col = lines
            .rsplit('\n')
            .next()
            .unwrap_or("")
            .encode_utf16()
            .count()
            + 1;
        let where_ = if kind == "trailing characters" {
            ""
        } else {
            " in JSON"
        };
        return format!(
            "SyntaxError: {label}{where_} at position {units} (line {line} column {col})"
        );
    }
    let Some(token) = text[byte..].chars().next() else {
        return "SyntaxError: Unexpected end of JSON input".into();
    };
    if matches!(text, "undefined" | "NaN" | "Infinity" | "[object Object]") {
        return format!("SyntaxError: \"{text}\" is not valid JSON");
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let pos = prefix.encode_utf16().count();
    let (lo, hi) = if units.len() <= 20 {
        (0, units.len())
    } else {
        (pos.saturating_sub(10), (pos + 10).min(units.len()))
    };
    let preview = String::from_utf16_lossy(&units[lo..hi]);
    format!(
        "SyntaxError: Unexpected token '{token}', {}\"{preview}\"{} is not valid JSON",
        if lo > 0 { "..." } else { "" },
        if hi < units.len() { "..." } else { "" }
    )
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
