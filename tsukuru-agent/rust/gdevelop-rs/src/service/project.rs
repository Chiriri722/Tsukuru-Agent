use super::{error, OpResult};
use core_policy_rs::js_json;
use core_policy_rs::types::{error_codes as err, OperationError};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::sync::LazyLock;

pub(super) struct Script<'a> {
    prefix: &'a str,
    suffix: &'a str,
    pub data: Value,
}

impl<'a> Script<'a> {
    pub fn parse(source: &'a str) -> OpResult<Self> {
        static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
            // JS \b uses ASCII word characters; JS \s includes BOM but excludes NEL.
            Regex::new(
                r"(?-u:\b)gdjs\.projectData[\s\u{feff}&&[^\u{85}]]*=[\s\u{feff}&&[^\u{85}]]*",
            )
            .expect("literal assignment regex")
        });
        let start = ASSIGNMENT
            .find(source)
            .ok_or_else(|| {
                error(
                    err::VERIFY_FAILED,
                    "GDevelop data.js에서 gdjs.projectData 할당을 찾지 못했습니다",
                )
            })?
            .end();
        if source.as_bytes().get(start) != Some(&b'{') {
            return Err(error(
                err::VERIFY_FAILED,
                "GDevelop gdjs.projectData가 JSON 객체가 아닙니다",
            ));
        }
        let end = object_end(source, start).ok_or_else(|| {
            error(
                err::VERIFY_FAILED,
                "GDevelop data.js의 projectData JSON 범위가 닫히지 않았습니다",
            )
        })?;
        let data = js_json::parse(&source[start..end]).map_err(|parse| {
            OperationError::new(
                err::VERIFY_FAILED,
                "GDevelop gdjs.projectData JSON 파싱에 실패했습니다",
                Some(json!({"error":format!("SyntaxError: {parse}")})),
            )
        })?;
        Ok(Self {
            prefix: &source[..start],
            suffix: &source[end..],
            data,
        })
    }

    pub fn render(&self) -> OpResult<String> {
        Ok(format!(
            "{}{}{}",
            self.prefix,
            js_json::stringify(&self.data),
            self.suffix
        ))
    }
}

fn object_end(source: &str, start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for (i, &b) in source.as_bytes()[start..].iter().enumerate() {
        if quoted {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                quoted = false;
            }
        } else {
            match b {
                b'"' => quoted = true,
                b'{' => depth += 1,
                b'}' => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(start + i + 1);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

pub(super) struct Candidate<'a> {
    pub pointer: String,
    pub object_type: &'a str,
    pub field: &'static str,
    pub text: &'a str,
}

pub(super) fn text_field(object_type: &str) -> Option<&'static str> {
    match object_type {
        "TextObject::Text" => Some("string"),
        "BBText::BBText" => Some("text"),
        _ => None,
    }
}

pub(super) fn collect<'a>(value: &'a Value, path: &mut String, out: &mut Vec<Candidate<'a>>) {
    let parent_len = path.len();
    match value {
        Value::Object(object) => {
            if let Some(object_type) = value["type"].as_str() {
                if let Some((field, text)) = text_field(object_type).and_then(|field| {
                    object
                        .get(field)?
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(|text| (field, text))
                }) {
                    out.push(Candidate {
                        pointer: format!("{path}/{field}"),
                        object_type,
                        field,
                        text,
                    });
                }
            }
            for (key, child) in object {
                path.push('/');
                path.push_str(&key.replace('~', "~0").replace('/', "~1"));
                collect(child, path, out);
                path.truncate(parent_len);
            }
        }
        Value::Array(items) => {
            for (idx, child) in items.iter().enumerate() {
                path.push('/');
                path.push_str(&idx.to_string());
                collect(child, path, out);
                path.truncate(parent_len);
            }
        }
        _ => {}
    }
}

fn decode_part(part: &str) -> OpResult<String> {
    let mut chars = part.chars();
    let mut key = String::new();
    while let Some(c) = chars.next() {
        if c != '~' {
            key.push(c);
            continue;
        }
        match chars.next() {
            Some('0') => key.push('~'),
            Some('1') => key.push('/'),
            _ => {
                return Err(OperationError::new(
                    err::MAPPING_CORRUPT,
                    "GDevelop JSON Pointer escape가 올바르지 않습니다",
                    Some(json!({"value":part})),
                ))
            }
        }
    }
    Ok(key)
}

pub(super) fn target<'a>(
    data: &'a mut Value,
    pointer: &str,
) -> OpResult<(&'a mut Map<String, Value>, String)> {
    let invalid = |message: &str| {
        OperationError::new(
            err::MAPPING_CORRUPT,
            message,
            Some(json!({"pointer":pointer})),
        )
    };
    let parts = pointer
        .strip_prefix('/')
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("GDevelop JSON Pointer가 올바르지 않습니다"))?;
    let mut parts = parts
        .split('/')
        .map(decode_part)
        .collect::<OpResult<Vec<_>>>()?;
    if parts
        .iter()
        .any(|s| matches!(s.as_str(), "__proto__" | "prototype" | "constructor"))
    {
        return Err(invalid("GDevelop JSON Pointer에 금지된 속성이 있습니다"));
    }
    let key = parts
        .pop()
        .ok_or_else(|| invalid("GDevelop JSON Pointer가 올바르지 않습니다"))?;
    let mut current = data;
    for part in parts {
        current = match current {
            Value::Array(items) => {
                if !part.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(invalid(
                        "GDevelop JSON Pointer 배열 인덱스가 올바르지 않습니다",
                    ));
                }
                part.parse::<usize>()
                    .ok()
                    .and_then(|idx| items.get_mut(idx))
                    .ok_or_else(|| {
                        invalid("GDevelop JSON Pointer 배열 인덱스가 올바르지 않습니다")
                    })?
            }
            Value::Object(map) => map
                .get_mut(&part)
                .ok_or_else(|| invalid("GDevelop JSON Pointer 대상을 찾지 못했습니다"))?,
            _ => return Err(invalid("GDevelop JSON Pointer 대상을 찾지 못했습니다")),
        }
    }
    let map = current
        .as_object_mut()
        .ok_or_else(|| invalid("GDevelop JSON Pointer 부모가 객체가 아닙니다"))?;
    if !map.contains_key(&key) {
        return Err(invalid("GDevelop JSON Pointer 필드를 찾지 못했습니다"));
    }
    Ok((map, key))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_ecmascript_numbers_and_object_enumeration() {
        let script = Script::parse("/*前*/ gdjs.projectData\u{feff} = {\"5\":\"five\",\"name\":-0.0,\"1\":1e-6,\"a\":9007199254740993,\"f\":1.3e21};\n").unwrap();
        assert_eq!(script.render().unwrap(),"/*前*/ gdjs.projectData\u{feff} = {\"1\":0.000001,\"5\":\"five\",\"name\":0,\"a\":9007199254740992,\"f\":1.3e+21};\n");
    }
}
