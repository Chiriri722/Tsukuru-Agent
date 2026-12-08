use core_policy_rs::types::{error_codes, OperationError};
use encoding_rs::SHIFT_JIS;
use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;

pub(crate) fn file_suffix(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.rsplit_once('.'))
        .map_or("", |(_, suffix)| suffix)
}

pub(crate) struct Decoded<'a> {
    pub text: Cow<'a, str>,
    pub encoding: &'static str,
}

pub(crate) fn decode(bytes: &[u8]) -> Decoded<'_> {
    if let Some(bytes) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return Decoded {
            text: String::from_utf8_lossy(bytes),
            encoding: "utf8",
        };
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Decoded {
            text: Cow::Borrowed(text),
            encoding: "utf8",
        };
    }
    let (text, _) = SHIFT_JIS.decode_without_bom_handling(bytes);
    let (encoded, _, errors) = SHIFT_JIS.encode(&text);
    let exact = !errors && encoded.as_ref() == bytes;
    Decoded {
        text,
        encoding: if exact { "shift_jis" } else { "unknown" },
    }
}

pub(crate) fn encode(text: String, encoding: &str, file: &str) -> Result<Vec<u8>, OperationError> {
    if encoding == "utf8" {
        return Ok(text.into_bytes());
    }
    let (bytes, _, errors) = SHIFT_JIS.encode(&text);
    if errors || SHIFT_JIS.decode_without_bom_handling(&bytes).0 != text {
        return Err(OperationError::new(
            error_codes::ENCODING_UNREPRESENTABLE,
            format!("번역문을 Shift_JIS로 손실 없이 표현할 수 없습니다: {file}"),
            None,
        ));
    }
    Ok(bytes.into_owned())
}

// ECMAScript whitespace includes BOM and excludes NEL.
pub(crate) fn js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

pub(crate) fn lines(text: &str) -> impl Iterator<Item = &str> {
    // A final CR without a newline is part of its line in /\r?\n/.
    let mut parts = text.split('\n').peekable();
    std::iter::from_fn(move || {
        let line = parts.next()?;
        Some(if parts.peek().is_some() {
            line.strip_suffix('\r').unwrap_or(line)
        } else {
            line
        })
    })
}

/// End byte offset (exclusive) of a bracketed tag. ASCII syntax bytes never occur inside a multibyte UTF-8 character.
pub(crate) fn tag_end(line: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    let mut escaped = false;
    for (i, &b) in line.as_bytes()[start + 1..].iter().enumerate() {
        if escaped {
            escaped = false;
        } else if b == b'\\' {
            escaped = true;
        } else if let Some(delimiter) = quote {
            if b == delimiter {
                quote = None;
            }
        } else if b == b'\'' || b == b'"' {
            quote = Some(b);
        } else if b == b']' {
            return Some(start + 2 + i);
        }
    }
    None
}

// Script markers use a simple "[ tag \b ... ]" expression in the original,
// even when their trailing attributes contain quotes.
fn marker_end(text: &str, name: &str) -> Option<usize> {
    let body = text.strip_prefix('[')?.trim_start_matches(js_space);
    if !body.get(..name.len())?.eq_ignore_ascii_case(name) {
        return None;
    }
    let rest = &body[name.len()..];
    if rest.starts_with(|c: char| c == '_' || c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(text.len() - rest.len() + rest.find(']')? + 1)
}

pub(crate) fn ends_script(line: &str) -> bool {
    line.match_indices('[')
        .any(|(i, _)| marker_end(&line[i..], "endscript").is_some())
}

#[derive(Debug)]
pub(crate) struct Segment {
    pub line: usize,
    pub start: usize,
    pub end: usize,
    pub bytes: Range<usize>,
}

pub(crate) fn segments(text: &str) -> Vec<Segment> {
    let mut output = Vec::new();
    let mut in_script = false;
    for (index, line) in lines(text).enumerate() {
        if in_script {
            in_script = !ends_script(line);
            continue;
        }
        let trimmed = line.trim_matches(js_space);
        if trimmed.is_empty() || trimmed.starts_with([';', '*', '@']) {
            continue;
        }
        if marker_end(trimmed, "iscript") == Some(trimmed.len()) {
            in_script = true;
            continue;
        }
        let base = line.as_ptr() as usize - text.as_ptr() as usize;
        let mut cursor = 0;
        let mut units = 0;
        loop {
            let visible_end = line[cursor..]
                .find('[')
                .map_or(line.len(), |pos| cursor + pos);
            let raw = &line[cursor..visible_end];
            let content = raw.trim_matches(js_space);
            if !content.is_empty() {
                let leading = raw.len() - raw.trim_start_matches(js_space).len();
                let start = units + raw[..leading].encode_utf16().count();
                let byte = base + cursor + leading;
                output.push(Segment {
                    line: index,
                    start,
                    end: start + content.encode_utf16().count(),
                    bytes: byte..byte + content.len(),
                });
            }
            if visible_end == line.len() {
                break;
            }
            let Some(after) = tag_end(line, visible_end) else {
                break;
            };
            units += line[cursor..after].encode_utf16().count();
            cursor = after;
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogue_ranges_use_utf16_columns_and_original_byte_offsets() {
        let script = "日本😀[ruby text=\"]\"]こんにちは\r\n[ ISCRIPT ]\nx\n[endscript]\n\t次 ";
        let found = segments(script);
        assert_eq!(
            found
                .iter()
                .map(|s| &script[s.bytes.clone()])
                .collect::<Vec<_>>(),
            ["日本😀", "こんにちは", "次"]
        );
        assert_eq!((found[0].line, found[0].start, found[0].end), (0, 0, 4));
        assert_eq!(found[2].line, 4);
    }
}
