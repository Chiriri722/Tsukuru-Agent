use fancy_regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ContractKind {
    #[serde(rename = "request")]
    Request,
    #[serde(rename = "result")]
    Result,
    #[serde(rename = "manifest")]
    Manifest,
    #[serde(rename = "container-provenance")]
    ContainerProvenance,
    #[serde(rename = "engine-options")]
    EngineOptions,
    #[serde(rename = "review")]
    Review,
    #[serde(rename = "rpg-translation-pack")]
    RpgTranslationPack,
}

impl ContractKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ContractKind::Request => "request",
            ContractKind::Result => "result",
            ContractKind::Manifest => "manifest",
            ContractKind::ContainerProvenance => "container-provenance",
            ContractKind::EngineOptions => "engine-options",
            ContractKind::Review => "review",
            ContractKind::RpgTranslationPack => "rpg-translation-pack",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "request" => Some(ContractKind::Request),
            "result" => Some(ContractKind::Result),
            "manifest" => Some(ContractKind::Manifest),
            "container-provenance" => Some(ContractKind::ContainerProvenance),
            "engine-options" => Some(ContractKind::EngineOptions),
            "review" => Some(ContractKind::Review),
            "rpg-translation-pack" => Some(ContractKind::RpgTranslationPack),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContractValidationError {
    pub path: String,
    pub keyword: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContractValidationResult {
    pub ok: bool,
    pub errors: Vec<ContractValidationError>,
}

struct SchemaRegistry {
    by_key: HashMap<String, Value>,
    by_id: HashMap<String, Value>,
}

fn registry() -> &'static SchemaRegistry {
    static REGISTRY: OnceLock<SchemaRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let entries: [(&str, &str); 10] = [
            (
                "request:1",
                include_str!("../../../../src/core/contracts/schemas/v1/request.schema.json"),
            ),
            (
                "request:2",
                include_str!("../../../../src/core/contracts/schemas/v2/request.schema.json"),
            ),
            (
                "result:1",
                include_str!("../../../../src/core/contracts/schemas/v1/result.schema.json"),
            ),
            (
                "result:2",
                include_str!("../../../../src/core/contracts/schemas/v2/result.schema.json"),
            ),
            (
                "manifest:1",
                include_str!("../../../../src/core/contracts/schemas/v1/manifest.schema.json"),
            ),
            (
                "manifest:2",
                include_str!("../../../../src/core/contracts/schemas/v2/manifest.schema.json"),
            ),
            (
                "container-provenance:1",
                include_str!(
                    "../../../../src/core/contracts/schemas/v1/container-provenance.schema.json"
                ),
            ),
            (
                "engine-options:2",
                include_str!(
                    "../../../../src/core/contracts/schemas/v2/engine-options.schema.json"
                ),
            ),
            (
                "review:1",
                include_str!("../../../../src/core/contracts/schemas/v1/review.schema.json"),
            ),
            (
                "rpg-translation-pack:1",
                include_str!(
                    "../../../../src/core/contracts/schemas/v1/rpg-translation-pack.schema.json"
                ),
            ),
        ];

        let mut by_key = HashMap::new();
        let mut by_id = HashMap::new();
        for (key, raw) in entries {
            let parsed: Value = serde_json::from_str(raw)
                .unwrap_or_else(|e| panic!("invalid embedded schema {key}: {e}"));
            if let Some(id) = parsed.get("$id").and_then(Value::as_str) {
                by_id.insert(id.to_string(), parsed.clone());
            }
            by_key.insert(key.to_string(), parsed);
        }
        SchemaRegistry { by_key, by_id }
    })
}

fn regex_matches(pattern: &str, value: &str) -> bool {
    static CACHE: OnceLock<Mutex<HashMap<String, Regex>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().expect("regex cache poisoned");
    let re = guard.entry(pattern.to_string()).or_insert_with(|| {
        Regex::new(pattern).unwrap_or_else(|e| panic!("invalid schema regex {pattern}: {e}"))
    });
    re.is_match(value).unwrap_or(false)
}

fn json_number_as_f64(value: &Value) -> Option<f64> {
    value.as_f64()
}

fn value_equals(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::String(a), Value::String(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => {
            if let (Some(x), Some(y)) = (a.as_i64(), b.as_i64()) {
                x == y
            } else if let (Some(x), Some(y)) = (a.as_u64(), b.as_u64()) {
                x == y
            } else if let (Some(x), Some(y)) = (a.as_f64(), b.as_f64()) {
                x.to_bits() == y.to_bits() || (x == y && x != 0.0)
            } else {
                false
            }
        }
        _ => left == right,
    }
}

fn type_matches(schema_type: &str, value: &Value) -> bool {
    match schema_type {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "number" => value.is_number(),
        "integer" => {
            value.is_i64()
                || value.is_u64()
                || value
                    .as_f64()
                    .is_some_and(|n| n.is_finite() && n.fract() == 0.0)
        }
        _ => false,
    }
}

fn pointer_value<'a>(document: &'a Value, fragment: &str) -> Result<&'a Value, String> {
    if fragment.is_empty() || fragment == "#" {
        return Ok(document);
    }
    let Some(rest) = fragment.strip_prefix("#/") else {
        return Err(format!("unsupported schema reference fragment: {fragment}"));
    };
    let mut current = document;
    for raw in rest.split('/') {
        let key = raw.replace("~1", "/").replace("~0", "~");
        match current {
            Value::Object(map) => {
                current = map
                    .get(&key)
                    .ok_or_else(|| format!("schema reference does not exist: {fragment}"))?;
            }
            Value::Array(arr) => {
                let idx: usize = key
                    .parse()
                    .map_err(|_| format!("schema reference does not exist: {fragment}"))?;
                current = arr
                    .get(idx)
                    .ok_or_else(|| format!("schema reference does not exist: {fragment}"))?;
            }
            _ => return Err(format!("schema reference does not exist: {fragment}")),
        }
    }
    Ok(current)
}

fn resolve_reference<'a>(
    reference: &str,
    current_document: &'a Value,
) -> Result<(&'a Value, &'a Value), String> {
    let (doc_id, fragment) = match reference.find('#') {
        Some(idx) => (&reference[..idx], &reference[idx..]),
        None => (reference, ""),
    };
    let doc = if doc_id.is_empty() {
        current_document
    } else {
        registry()
            .by_id
            .get(doc_id)
            .ok_or_else(|| format!("schema reference document is not registered: {doc_id}"))?
    };
    let schema = pointer_value(doc, fragment)?;
    Ok((schema, doc))
}

fn append_error(
    errors: &mut Vec<ContractValidationError>,
    path: &str,
    keyword: &str,
    message: impl Into<String>,
) {
    errors.push(ContractValidationError {
        path: if path.is_empty() {
            "/".to_string()
        } else {
            path.to_string()
        },
        keyword: keyword.to_string(),
        message: message.into(),
    });
}

fn branch_matches(schema: &Value, value: &Value, document: &Value) -> bool {
    let mut errors = Vec::new();
    validate_node(schema, value, "", &mut errors, document);
    errors.is_empty()
}

fn validate_combinators(
    schema: &Map<String, Value>,
    value: &Value,
    path: &str,
    errors: &mut Vec<ContractValidationError>,
    document: &Value,
) {
    if let Some(Value::Array(all_of)) = schema.get("allOf") {
        for branch in all_of {
            validate_node(branch, value, path, errors, document);
        }
    }
    if let Some(Value::Array(any_of)) = schema.get("anyOf") {
        if !any_of
            .iter()
            .any(|branch| branch_matches(branch, value, document))
        {
            append_error(
                errors,
                path,
                "anyOf",
                "must match at least one allowed contract branch",
            );
        }
    }
    if let Some(Value::Array(one_of)) = schema.get("oneOf") {
        let matches = one_of
            .iter()
            .filter(|branch| branch_matches(branch, value, document))
            .count();
        if matches != 1 {
            append_error(
                errors,
                path,
                "oneOf",
                "must match exactly one allowed contract branch",
            );
        }
    }
    if let Some(not_branch) = schema.get("not") {
        if branch_matches(not_branch, value, document) {
            append_error(errors, path, "not", "matches a forbidden contract branch");
        }
    }
    if let Some(if_branch) = schema.get("if") {
        let selected = if branch_matches(if_branch, value, document) {
            schema.get("then")
        } else {
            schema.get("else")
        };
        if let Some(target) = selected {
            validate_node(target, value, path, errors, document);
        }
    }
}

fn validate_object(
    schema: &Map<String, Value>,
    value: &Map<String, Value>,
    path: &str,
    errors: &mut Vec<ContractValidationError>,
    document: &Value,
) {
    if let Some(Value::Array(required)) = schema.get("required") {
        for prop in required {
            if let Some(name) = prop.as_str() {
                if !value.contains_key(name) {
                    append_error(errors, &format!("{path}/{name}"), "required", "is required");
                }
            }
        }
    }
    let properties = schema.get("properties").and_then(Value::as_object);
    for (prop, prop_value) in value {
        let prop_path = format!("{path}/{prop}");
        if let Some(prop_schema) = properties.and_then(|p| p.get(prop)) {
            validate_node(prop_schema, prop_value, &prop_path, errors, document);
        } else if matches!(schema.get("additionalProperties"), Some(Value::Bool(false))) {
            append_error(
                errors,
                &prop_path,
                "additionalProperties",
                "is not an allowed property",
            );
        } else if let Some(add_schema @ Value::Object(_)) = schema.get("additionalProperties") {
            validate_node(add_schema, prop_value, &prop_path, errors, document);
        }
    }
    if let Some(min_props) = schema.get("minProperties").and_then(json_number_as_f64) {
        if (value.len() as f64) < min_props {
            append_error(
                errors,
                path,
                "minProperties",
                format!("must contain at least {} properties", format_num(min_props)),
            );
        }
    }
}

fn format_num(n: f64) -> String {
    if n.fract() == 0.0 && n >= i64::MIN as f64 && n <= i64::MAX as f64 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn validate_node(
    schema: &Value,
    value: &Value,
    path: &str,
    errors: &mut Vec<ContractValidationError>,
    document: &Value,
) {
    match schema {
        Value::Bool(true) => return,
        Value::Bool(false) => {
            append_error(errors, path, "falseSchema", "is not allowed");
            return;
        }
        Value::Object(obj) => {
            if let Some(Value::String(reference)) = obj.get("$ref") {
                match resolve_reference(reference, document) {
                    Ok((target, target_doc)) => {
                        validate_node(target, value, path, errors, target_doc);
                    }
                    Err(msg) => append_error(errors, path, "$ref", msg),
                }
                return;
            }

            validate_combinators(obj, value, path, errors, document);

            if let Some(const_val) = obj.get("const") {
                if !value_equals(value, const_val) {
                    let serialized = serde_json::to_string(const_val).unwrap_or_default();
                    append_error(errors, path, "const", format!("must equal {serialized}"));
                }
            }

            if let Some(Value::Array(enum_vals)) = obj.get("enum") {
                if !enum_vals
                    .iter()
                    .any(|candidate| value_equals(candidate, value))
                {
                    append_error(errors, path, "enum", "is not one of the allowed values");
                }
            }

            if let Some(type_val) = obj.get("type") {
                let allowed: Vec<&str> = match type_val {
                    Value::String(s) => vec![s.as_str()],
                    Value::Array(arr) => arr.iter().filter_map(Value::as_str).collect(),
                    _ => Vec::new(),
                };
                if !allowed.iter().any(|t| type_matches(t, value)) {
                    append_error(
                        errors,
                        path,
                        "type",
                        format!("must be {}", allowed.join(" or ")),
                    );
                    return;
                }
            }

            if let Some(s) = value.as_str() {
                let len = s.encode_utf16().count() as f64;
                if let Some(min_len) = obj.get("minLength").and_then(json_number_as_f64) {
                    if len < min_len {
                        append_error(
                            errors,
                            path,
                            "minLength",
                            format!("must contain at least {} characters", format_num(min_len)),
                        );
                    }
                }
                if let Some(max_len) = obj.get("maxLength").and_then(json_number_as_f64) {
                    if len > max_len {
                        append_error(
                            errors,
                            path,
                            "maxLength",
                            format!("must contain no more than {} characters", format_num(max_len)),
                        );
                    }
                }
                if let Some(Value::String(pattern)) = obj.get("pattern") {
                    if !regex_matches(pattern, s) {
                        append_error(errors, path, "pattern", format!("must match {pattern}"));
                    }
                }
            }

            if let Some(num) = json_number_as_f64(value) {
                if let Some(minimum) = obj.get("minimum").and_then(json_number_as_f64) {
                    if num < minimum {
                        append_error(
                            errors,
                            path,
                            "minimum",
                            format!("must be at least {}", format_num(minimum)),
                        );
                    }
                }
                if let Some(maximum) = obj.get("maximum").and_then(json_number_as_f64) {
                    if num > maximum {
                        append_error(
                            errors,
                            path,
                            "maximum",
                            format!("must be no more than {}", format_num(maximum)),
                        );
                    }
                }
            }

            if let Some(arr) = value.as_array() {
                let len = arr.len() as f64;
                if let Some(min_items) = obj.get("minItems").and_then(json_number_as_f64) {
                    if len < min_items {
                        append_error(
                            errors,
                            path,
                            "minItems",
                            format!("must contain at least {} items", format_num(min_items)),
                        );
                    }
                }
                if let Some(max_items) = obj.get("maxItems").and_then(json_number_as_f64) {
                    if len > max_items {
                        append_error(
                            errors,
                            path,
                            "maxItems",
                            format!("must contain no more than {} items", format_num(max_items)),
                        );
                    }
                }
                if let Some(items_schema) = obj.get("items") {
                    for (idx, item) in arr.iter().enumerate() {
                        validate_node(items_schema, item, &format!("{path}/{idx}"), errors, document);
                    }
                }
            }

            if let Some(val_obj) = value.as_object() {
                validate_object(obj, val_obj, path, errors, document);
            }
        }
        _ => {}
    }
}

pub fn validate_contract(
    kind: ContractKind,
    version: i64,
    value: &Value,
) -> ContractValidationResult {
    let key = format!("{}:{version}", kind.as_str());
    let Some(schema) = registry().by_key.get(&key) else {
        return ContractValidationResult {
            ok: false,
            errors: vec![ContractValidationError {
                path: "/schemaVersion".to_string(),
                keyword: "supportedVersion".to_string(),
                message: format!("unsupported {} schema version: {version}", kind.as_str()),
            }],
        };
    };
    let mut errors = Vec::new();
    validate_node(schema, value, "", &mut errors, schema);
    ContractValidationResult {
        ok: errors.is_empty(),
        errors,
    }
}
