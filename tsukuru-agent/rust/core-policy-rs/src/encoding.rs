use crate::types::{error_codes, OperationError};
use encoding_rs::{SHIFT_JIS, UTF_16BE, UTF_16LE, UTF_8};
use serde_json::json;

pub fn decode_encoding(buffer: &[u8], wolf_ver: u32) -> String {
    if wolf_ver == 2 {
        let (cow, _, _) = SHIFT_JIS.decode(buffer);
        cow.into_owned()
    } else {
        String::from_utf8_lossy(buffer).into_owned()
    }
}

pub fn decode_with_bom(buffer: &[u8], fallback_shift_jis: bool) -> (String, &'static str) {
    if buffer.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let (cow, _, _) = UTF_8.decode(&buffer[3..]);
        return (cow.into_owned(), "utf8");
    }
    if buffer.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = UTF_16LE.decode(&buffer[2..]);
        return (cow.into_owned(), "utf16le");
    }
    if buffer.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, _) = UTF_16BE.decode(&buffer[2..]);
        return (cow.into_owned(), "utf16be");
    }
    if let Ok(utf8) = std::str::from_utf8(buffer) {
        return (utf8.to_string(), "utf8");
    }
    if fallback_shift_jis {
        let (cow, _, _) = SHIFT_JIS.decode(buffer);
        return (cow.into_owned(), "shift_jis");
    }
    (String::from_utf8_lossy(buffer).into_owned(), "utf8")
}

/// Encode text to Shift_JIS without lossy substitution.
/// Rejects any character unrepresentable in Shift_JIS with `E_ENCODING_UNREPRESENTABLE`.
pub fn encode_shift_jis_strict(text: &str) -> Result<Vec<u8>, OperationError> {
    let (cow, _, had_unmappable) = SHIFT_JIS.encode(text);
    if had_unmappable {
        return Err(OperationError::new(
            error_codes::ENCODING_UNREPRESENTABLE,
            "Shift_JIS로 표현할 수 없는 문자가 포함되어 있습니다",
            Some(json!({ "encoding": "shift_jis" })),
        ));
    }
    Ok(cow.into_owned())
}

pub fn encode_text_strict(text: &str, encoding: &str) -> Result<Vec<u8>, OperationError> {
    match encoding.to_ascii_lowercase().as_str() {
        "utf8" | "utf-8" => Ok(text.as_bytes().to_vec()),
        "shift_jis" | "shift-jis" | "sjis" | "cp932" => encode_shift_jis_strict(text),
        other => Err(OperationError::new(
            error_codes::ENCODING_UNREPRESENTABLE,
            format!("지원하지 않는 인코딩입니다: {other}"),
            Some(json!({ "encoding": encoding })),
        )),
    }
}
