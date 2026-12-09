use super::scalar::ambiguous;
use core_policy_rs::{js_json, types::OperationError};
use serde_json::Value;
use std::fmt::Write;

fn printable(c: char) -> bool {
    matches!(c as u32,0x20..=0x7e|0xa1..=0xd7ff|0xe000..=0xfffd|0x10000..=0x10ffff)
        && !matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}')
}

fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\0' => out.push_str("\\0"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\x1b' => out.push_str("\\e"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{85}' => out.push_str("\\N"),
            '\u{a0}' => out.push_str("\\_"),
            '\u{2028}' => out.push_str("\\L"),
            '\u{2029}' => out.push_str("\\P"),
            _ if printable(c) => out.push(c),
            _ if (c as u32) <= 0xff => {
                let _ = write!(out, "\\x{:02X}", c as u32);
            }
            _ => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
        }
    }
    out.push('"');
    out
}

fn folded_line(line: &str, width: usize) -> String {
    if line.starts_with(' ') {
        return line.to_owned();
    }
    let mut out = String::new();
    let mut start = 0;
    let mut start_units = 0;
    let mut units = 0;
    let mut prior = None;
    for (byte, c) in line.char_indices() {
        if c == ' '
            && line
                .as_bytes()
                .get(byte + 1)
                .is_some_and(|next| *next != b' ')
        {
            if units - start_units > width {
                let (cut, cut_units) = prior
                    .filter(|(pos, _)| *pos > start)
                    .unwrap_or((byte, units));
                out.push_str(&line[start..cut]);
                out.push('\n');
                start = cut + 1;
                start_units = cut_units + 1;
            }
            prior = Some((byte, units));
        }
        units += c.len_utf16();
    }
    if units - start_units > width {
        if let Some((cut, _)) = prior.filter(|(pos, _)| *pos > start) {
            out.push_str(&line[start..cut]);
            out.push('\n');
            start = cut + 1;
        }
    }
    out.push_str(&line[start..]);
    out
}

fn folded(text: &str, width: usize) -> String {
    let mut result = String::new();
    let mut prev_nonindented = false;
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            result.push('\n');
        }
        if line.is_empty() {
            continue;
        }
        let nonindented = !line.starts_with(' ');
        if nonindented && prev_nonindented {
            result.push('\n');
        }
        result.push_str(&folded_line(line, width));
        prev_nonindented = nonindented;
    }
    result
}

fn scalar(s: &str, level: usize, key: bool) -> String {
    if s.is_empty() {
        return "''".into();
    }
    if s.chars().any(|c| !printable(c) && (key || c != '\n')) {
        return quoted(s);
    }
    let indent = 2 * level.max(1);
    let width = 80usize.saturating_sub(indent).max(40);
    let fold = !key
        && s.split('\n')
            .any(|line| !line.starts_with(' ') && line.encode_utf16().count() > width);
    if !key && (s.contains('\n') || fold) {
        let body = if fold { folded(s, width) } else { s.to_owned() };
        let chomp = if s == "\n" || s.ends_with("\n\n") {
            "+"
        } else if s.ends_with('\n') {
            ""
        } else {
            "-"
        };
        let explicit = if s.trim_start_matches('\n').starts_with(' ') {
            "2"
        } else {
            ""
        };
        let mut out = format!("{}{explicit}{chomp}\n", if fold { '>' } else { '|' });
        let padding = " ".repeat(indent);
        for line in body.split_inclusive('\n') {
            if line != "\n" {
                out.push_str(&padding);
            }
            out.push_str(line);
        }
        if body.ends_with('\n') {
            out.pop();
        }
        return out;
    }
    let starts_bad =
        s.starts_with(|c: char| c == ' ' || "-?:,[]{}#&*!|=>'\"%@".contains(c) || c as u32 == 96);
    if starts_bad || s.ends_with([' ', ':']) || s.contains(": ") || s.contains(" #") || ambiguous(s)
    {
        format!("'{}'", s.replace('\'', "''"))
    } else {
        s.to_owned()
    }
}

fn render(value: &Value, level: usize, compact: bool, out: &mut String) {
    let separator = |i: usize, out: &mut String| {
        if i > 0 || !compact {
            out.push('\n');
            out.push_str(&" ".repeat(level * 2));
        }
    };
    match value {
        Value::Array(items) if !items.is_empty() => {
            for (i, item) in items.iter().enumerate() {
                separator(i, out);
                out.push_str("- ");
                render(item, level + 1, true, out);
            }
        }
        Value::Object(items) if !items.is_empty() => {
            for (i, (key, v)) in items.iter().enumerate() {
                separator(i, out);
                let k = scalar(key, level + 1, true);
                let explicit = k.encode_utf16().count() > 1024;
                if explicit {
                    out.push_str("? ");
                }
                out.push_str(&k);
                if explicit {
                    out.push('\n');
                    out.push_str(&" ".repeat(level * 2));
                }
                out.push(':');
                let collection = v.as_array().is_some_and(|a| !a.is_empty())
                    || v.as_object().is_some_and(|m| !m.is_empty());
                if !collection || explicit {
                    out.push(' ');
                }
                render(v, level + 1, explicit, out);
            }
        }
        Value::String(s) => out.push_str(&scalar(s, level, false)),
        Value::Number(n) => {
            let raw = js_json::stringify(value);
            let f = n.as_f64().unwrap_or(0.0);
            if f == 0.0 && f.is_sign_negative() {
                out.push_str("-0.0");
            } else if f.fract() != 0.0 && raw.contains('e') && !raw.contains('.') {
                out.push_str(&raw.replace('e', ".e"));
            } else {
                out.push_str(&raw);
            }
        }
        _ => out.push_str(&js_json::stringify(value)),
    }
}

pub fn dump_yaml(value: &Value) -> Result<String, OperationError> {
    let mut data = value.clone();
    js_json::order_keys(&mut data);
    let mut text = String::new();
    render(&data, 0, true, &mut text);
    text.push('\n');
    Ok(text)
}
