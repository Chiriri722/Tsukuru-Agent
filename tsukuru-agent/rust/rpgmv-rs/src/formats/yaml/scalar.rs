use super::internal;
use chrono::{Duration, NaiveDate, SecondsFormat};
use core_policy_rs::types::OperationError;
use regex::Regex;
use serde_json::{json, Value};
use std::sync::LazyLock;

static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[+-]?[0-9]+(?:\.[0-9]*)?(?:[eE][+-]?[0-9]+)?|\.[0-9]+(?:[eE][+-]?[0-9]+)?)$")
        .expect("js-yaml number pattern")
});
static DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([0-9]{4})-([0-9]{1,2})-([0-9]{1,2})(?:(?:[Tt]|[ \t]+)([0-9]{1,2}):([0-9]{2}):([0-9]{2})(?:\.([0-9]*))?(?:[ \t]*(Z|([+-])([0-9]{1,2})(?::([0-9]{2}))?))?)?$").expect("js-yaml timestamp pattern")
});

fn date(text: &str) -> Option<String> {
    let m = DATE.captures(text)?;
    if m.get(4).is_none() && text.len() != 10 {
        return None;
    }
    let int = |i| {
        m.get(i)
            .and_then(|n| n.as_str().parse::<i64>().ok())
            .unwrap_or(0)
    };
    let year = int(1) + if int(1) < 100 { 1900 } else { 0 };
    let month = int(2) - 1;
    let tz_minutes = if m.get(9).is_some_and(|s| s.as_str() == "-") {
        -1
    } else {
        1
    } * (int(10) * 60 + int(11));
    let ms = m
        .get(7)
        .map(|s| {
            format!("{:0<3}", s.as_str().chars().take(3).collect::<String>())
                .parse::<i64>()
                .unwrap_or(0)
        })
        .unwrap_or(0);
    let base = NaiveDate::from_ymd_opt(
        (year + month.div_euclid(12)) as i32,
        month.rem_euclid(12) as u32 + 1,
        1,
    )?
    .and_hms_opt(0, 0, 0)?;
    Some(
        (base
            + Duration::days(int(3) - 1)
            + Duration::hours(int(4))
            + Duration::minutes(int(5) - tz_minutes)
            + Duration::seconds(int(6))
            + Duration::milliseconds(ms))
        .and_utc()
        .to_rfc3339_opts(SecondsFormat::Millis, true),
    )
}

fn number(s: &str) -> Option<Value> {
    let digits = s.trim_start_matches(['+', '-']);
    let sign = if s.starts_with('-') { -1.0 } else { 1.0 };
    for (prefix, base) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(rest) = digits.strip_prefix(prefix) {
            if rest.is_empty() || s.strip_prefix(['+', '-']).unwrap_or(s) != digits {
                return None;
            }
            let mut value = 0f64;
            for c in rest.chars() {
                value = value * (base as f64) + f64::from(c.to_digit(base)?);
            }
            return value.is_finite().then(|| json!(value * sign));
        }
    }
    if NUMBER.is_match(s) {
        let n = s.parse::<f64>().ok()?;
        return n.is_finite().then(|| json!(n));
    }
    None
}

pub(super) fn implicit(s: &str) -> Option<Value> {
    match s {
        "~" | "" | "null" | "Null" | "NULL" => Some(Value::Null),
        "true" | "True" | "TRUE" => Some(Value::Bool(true)),
        "false" | "False" | "FALSE" => Some(Value::Bool(false)),
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" | "-.inf" | "-.Inf" | "-.INF"
        | ".nan" | ".NaN" | ".NAN" => Some(Value::Null),
        _ => number(s).or_else(|| date(s).map(Value::String)),
    }
}

fn binary(s: &str) -> Option<Value> {
    let mut bytes = Vec::new();
    let mut bits = 0u32;
    let mut digits = 0usize;
    let mut padding = 0usize;
    for b in s.bytes() {
        let digit = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                padding += 1;
                continue;
            }
            b'\r' | b'\n' => continue,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(digit);
        digits += 1;
        if digits.is_multiple_of(4) {
            bytes.extend_from_slice(&bits.to_be_bytes()[1..]);
        }
    }
    if !(digits + padding).is_multiple_of(4) {
        return None;
    }
    match digits % 4 {
        0 if digits == 0 => bytes.extend_from_slice(&[0, 0, 0]),
        2 => bytes.push((bits >> 4) as u8),
        3 => bytes.extend_from_slice(&[(bits >> 10) as u8, (bits >> 2) as u8]),
        _ => {}
    }
    // JSON.stringify(Uint8Array) emits an object with numeric keys.
    Some(Value::Object(
        bytes
            .into_iter()
            .enumerate()
            .map(|(i, b)| (i.to_string(), Value::from(b)))
            .collect(),
    ))
}

pub(super) fn explicit(s: &str, tag: &str, empty_node: bool) -> Result<Value, OperationError> {
    let unknown = || internal(format!("Invalid !!{tag} YAML scalar"));
    match tag {
        "!" if empty_node => Ok(Value::Null),
        "str" | "!" => Ok(Value::String(s.to_owned())),
        "merge" if empty_node => Ok(Value::Null),
        "merge" if s == "<<" => Ok(Value::String(s.to_owned())),
        "map" | "set" if empty_node => Ok(json!({})),
        "seq" | "pairs" | "omap" if empty_node => Ok(json!([])),
        "binary" if !empty_node => binary(s).ok_or_else(unknown),
        "timestamp" => date(s).map(Value::String).ok_or_else(unknown),
        "bool" => implicit(s).filter(Value::is_boolean).ok_or_else(unknown),
        "null" if empty_node || matches!(s, "~" | "null" | "Null" | "NULL") => Ok(Value::Null),
        "int" => {
            let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
            if ["0x", "0b", "0o"]
                .into_iter()
                .any(|prefix| digits.starts_with(prefix))
                || digits.bytes().all(|b| b.is_ascii_digit())
            {
                number(s).ok_or_else(unknown)
            } else {
                Err(unknown())
            }
        }
        "float" if NUMBER.is_match(s) || s.contains('.') => implicit(s)
            .filter(|v| v.is_number() || v.is_null())
            .ok_or_else(unknown),
        _ => Err(unknown()),
    }
}

pub(super) fn ambiguous(s: &str) -> bool {
    static BASE60: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[+-]?[0-9_]+(?::[0-9_]+)+(?:\.[0-9_]*)?$").expect("legacy time syntax")
    });
    matches!(
        s,
        "<<" | "y"
            | "Y"
            | "yes"
            | "Yes"
            | "YES"
            | "on"
            | "On"
            | "ON"
            | "n"
            | "N"
            | "no"
            | "No"
            | "NO"
            | "off"
            | "Off"
            | "OFF"
    ) || implicit(s).is_some()
        || BASE60.is_match(s)
}
