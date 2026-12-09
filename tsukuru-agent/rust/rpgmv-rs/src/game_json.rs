use core_policy_rs::types::{error_codes, OperationError};
use serde_json::json;

fn escaped_unit(bytes: &[u8], index: usize) -> Option<u16> {
    let escape = bytes.get(index..index + 6)?;
    if !escape.starts_with(b"\\u") || !escape[2..].iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    u16::from_str_radix(std::str::from_utf8(&escape[2..]).ok()?, 16).ok()
}

/// Locate an unpaired UTF-16 escape inside a JSON string, including property names.
/// The scanner skips escaped backslashes and treats an adjacent surrogate pair as one scalar.
pub(crate) fn surrogate_error(file_name: &str, bytes: &[u8]) -> Option<OperationError> {
    surrogate_error_in(file_name, bytes, 0..bytes.len())
}

pub(crate) fn surrogate_error_in(
    file_name: &str,
    document: &[u8],
    range: std::ops::Range<usize>,
) -> Option<OperationError> {
    let bytes = document.get(..range.end)?;
    if !bytes.get(range.start..)?.contains(&b'\\') {
        return None;
    }
    let mut in_string = false;
    let mut index = range.start;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                in_string = !in_string;
                index += 1;
            }
            b'\\' if in_string => {
                let Some(unit) = escaped_unit(bytes, index) else {
                    index += 2;
                    continue;
                };
                if (0xd800..=0xdbff).contains(&unit)
                    && escaped_unit(bytes, index + 6)
                        .is_some_and(|next| (0xdc00..=0xdfff).contains(&next))
                {
                    index += 12;
                } else if (0xd800..=0xdfff).contains(&unit) {
                    let mut line = 1;
                    let mut line_start = 0;
                    for (offset, &byte) in bytes[..index].iter().enumerate() {
                        if byte == b'\r' || byte == b'\n' {
                            if byte == b'\r' || offset == 0 || bytes[offset - 1] != b'\r' {
                                line += 1;
                            }
                            line_start = offset + 1;
                        }
                    }
                    let column = String::from_utf8_lossy(&bytes[line_start..index])
                        .encode_utf16()
                        .count()
                        + 1;
                    let code_unit = format!("U+{unit:04X}");
                    return Some(OperationError::new(error_codes::MAPPING_CORRUPT,
                        format!("{file_name}의 {line}행 {column}열에 짝이 없는 UTF-16 surrogate {code_unit}가 있습니다"),
                        Some(json!({"fileName":file_name,"cause":"UNPAIRED_UTF16_SURROGATE","line":line,"column":column,"codeUnit":code_unit}))));
                } else {
                    index += 6;
                }
            }
            _ => index += 1,
        }
    }
    None
}
