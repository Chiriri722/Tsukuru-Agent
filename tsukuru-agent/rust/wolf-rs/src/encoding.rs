use core_policy_rs::types::{error_codes, OperationError};
use encoding_rs::SHIFT_JIS;
use serde_json::json;

/// Wolf v2 uses the same CP932 table and invalid-sequence recovery as iconv-lite.
pub fn decode_wolf_bytes(bytes: &[u8], version: i32) -> String {
    if version != 2 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    if !bytes.contains(&0xf9) {
        if let Some(text) = SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes) {
            return text.into_owned();
        }
    }
    let mut text = String::with_capacity(bytes.len());
    let mut pos = 0;
    while let Some(&byte) = bytes.get(pos) {
        match byte {
            0..=0x80 => text.push(char::from(byte)),
            0xa1..=0xdf => text.push(
                char::from_u32(0xff61 + u32::from(byte - 0xa1))
                    .unwrap_or(char::REPLACEMENT_CHARACTER),
            ),
            _ => {
                if let Some(pair) = bytes.get(pos..pos + 2) {
                    // iconv-lite's user-defined table ends at F9 40.
                    if byte != 0xf9 || pair[1] == 0x40 {
                        if let Some(decoded) =
                            SHIFT_JIS.decode_without_bom_handling_and_without_replacement(pair)
                        {
                            text.push_str(&decoded);
                            pos += 2;
                            continue;
                        }
                    }
                }
                // iconv-lite retries the trail as a fresh character on a bad pair.
                text.push(char::REPLACEMENT_CHARACTER);
            }
        }
        pos += 1;
    }
    text
}

pub(crate) fn encode_replacement(
    text: &str,
    original: &[u8],
    version: i32,
) -> Result<Vec<u8>, OperationError> {
    if decode_wolf_bytes(original, version) == text {
        // Several byte sequences can display the same glyph, including vendor aliases.
        return Ok(original.to_vec());
    }
    if version != 2 {
        return Ok(text.as_bytes().to_vec());
    }
    let (encoded, _, had_errors) = SHIFT_JIS.encode(text);
    if had_errors || decode_wolf_bytes(&encoded, version) != text {
        return Err(OperationError::new(
            error_codes::ENCODING_UNREPRESENTABLE,
            "Shift_JIS로 표현할 수 없는 문자가 포함되어 있습니다",
            Some(json!({"encoding":"shift_jis"})),
        ));
    }
    Ok(encoded.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cp932_uses_original_vendor_bytes_and_retries_unmapped_trails() {
        assert_eq!(decode_wolf_bytes(&[0x81, 0xad], 2), "�ｭ");
        assert_eq!(decode_wolf_bytes(&[0xf9, 0x41], 2), "�A");
        assert_eq!(
            encode_replacement("ⅰ", &[0xee, 0xef], 2).unwrap(),
            [0xee, 0xef]
        );
        assert_eq!(encode_replacement("表", b"old", 2).unwrap(), [0x95, 0x5c]);
        assert_eq!(
            encode_replacement("☃", b"old", 2).unwrap_err().code,
            error_codes::ENCODING_UNREPRESENTABLE
        );
    }
}
