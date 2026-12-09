use crate::outcome;
use core_policy_rs::{
    js_json,
    types::{error_codes, OperationError},
};
use napi::bindgen_prelude::Buffer;
use napi_derive::napi;
use rpgmv_rs::formats;
use serde_json::{json, Value};
use std::path::Path;

#[napi(js_name = "rpgLoadYaml")]
pub fn load_yaml(text: String) -> String {
    outcome(formats::load_yaml(&text))
}

#[napi(js_name = "rpgDumpYaml")]
pub fn dump_yaml(input: String) -> String {
    outcome(
        js_json::parse(&input)
            .map_err(|e| OperationError::new(error_codes::REQUEST_INVALID, e.to_string(), None))
            .and_then(|value| formats::dump_yaml(&value))
            .map(Value::String),
    )
}

#[napi(js_name = "rpgDecodeExternalText")]
pub fn decode_text(bytes: Buffer) -> String {
    formats::decode_external_text(&bytes)
}

#[napi(js_name = "rpgReadMapping")]
pub fn read_mapping(file: String) -> String {
    outcome(formats::read_mapping_file(Path::new(&file)))
}

#[napi(js_name = "rpgSerializeMapping")]
pub fn serialize_mapping(input: String) -> napi::Result<Buffer> {
    let data = js_json::parse(&input).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    formats::serialize_mapping(&data)
        .map(Buffer::from)
        .map_err(|e| napi::Error::from_reason(e.message))
}

#[napi(js_name = "rpgWriteMapping")]
pub fn write_mapping(dir: String, input: String) -> String {
    outcome(
        js_json::parse(&input)
            .map_err(|e| OperationError::new(error_codes::REQUEST_INVALID, e.to_string(), None))
            .and_then(|v| formats::write_mapping(Path::new(&dir), &v))
            .map(|_| Value::Null),
    )
}

#[napi(js_name = "rpgDecryptDir")]
pub fn decrypt_dir(data: String, kind: String, out: Option<String>) -> String {
    outcome(
        formats::decrypt_dir(Path::new(&data), &kind, out.as_deref().map(Path::new))
            .map(|_| Value::Null),
    )
}

#[napi(js_name = "rpgEncryptDir")]
pub fn encrypt_dir(data: String, kind: String, instant_apply: bool, out: Option<String>) -> String {
    outcome(
        formats::encrypt_dir(
            Path::new(&data),
            &kind,
            instant_apply,
            out.as_deref().map(Path::new),
        )
        .map(|_| Value::Null),
    )
}

#[napi(js_name = "rpgInstallFont")]
pub fn install_font(data: String, source: String) -> String {
    outcome(formats::install_font(Path::new(&data), Path::new(&source)).map(|path| json!(path)))
}

#[napi(js_name = "rpgChangeFontSize")]
pub fn change_size(data: String, size: f64) -> String {
    outcome(formats::change_font_size(Path::new(&data), size).map(|path| json!(path)))
}

#[napi(js_name = "rpgThemes")]
pub fn themes() -> String {
    outcome(Ok(formats::themes()))
}
