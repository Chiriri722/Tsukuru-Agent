//! ExternMessage.csv uses encoding-japanese 1.0.30's per-cell AUTO order.
//! Tables for JIS X 0208 and 0212 come from encoding_rs; the legacy table
//! omits duplicate glyphs. Detection behavior derives from encoding-japanese
//! (Copyright 2014-2019 Polygon Planet, see encoding-LICENSE).
use encoding_rs::EUC_JP;

fn ascii_text(b: u8) -> bool {
    matches!(b, 0x09 | 0x0a | 0x0d | 0x20..=0x7e)
}

fn raw_utf8(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)).into_owned()
}

fn ascii_neighbour(bytes: &[u8], start: usize, width: usize) -> bool {
    bytes
        .get(start + width)
        .is_some_and(|b| (1..128).contains(b))
        || start
            .checked_sub(1)
            .and_then(|i| bytes.get(i))
            .is_some_and(|b| (1..128).contains(b))
}

fn is_utf32(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0, 0, 0xfe, 0xff])
        || bytes.starts_with(&[0xff, 0xfe, 0, 0])
        || bytes
            .windows(3)
            .position(|w| w == [0, 0, 0])
            .is_some_and(|i| ascii_neighbour(bytes, i, 3))
}

fn utf16(bytes: &[u8]) -> Option<String> {
    let (little, body) = if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        (true, rest)
    } else if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        (false, rest)
    } else {
        let first_zero = bytes.iter().position(|&b| b == 0)?;
        if !ascii_neighbour(bytes, first_zero, 1) {
            return None;
        }
        (first_zero % 2 == 1, bytes)
    };
    let words = body.chunks(2).filter_map(|pair| {
        let a = pair[0];
        if !little && pair == [0] {
            return None;
        }
        let b = pair.get(1).copied().unwrap_or(0);
        Some(if little {
            u16::from_le_bytes([a, b])
        } else {
            u16::from_be_bytes([a, b])
        })
    });
    let mut result = String::new();
    for c in char::decode_utf16(words) {
        match c {
            Ok(c) => result.push(c),
            // Legacy JS emits three invalid UTF-8 bytes for an isolated surrogate.
            Err(_) => result.push_str("���"),
        }
    }
    if result.starts_with('\u{feff}') {
        result.drain(..3);
    }
    Some(result)
}

fn kana(code: u8) -> char {
    // The JIS escape state can receive any byte; the converter uses the low eight bits.
    char::from_u32(0xff00 + u32::from(code)).unwrap()
}

fn jis_pair(output: &mut String, supplementary: bool, row: u8, col: u8) {
    if !(0x21..=0x7e).contains(&row) || !(0x21..=0x7e).contains(&col) {
        output.push('?');
        return;
    }
    if !supplementary
        && ((row == 0x2d && matches!(col, 0x70..=0x72 | 0x75..=0x77 | 0x7a..=0x7c))
            || (row, col) == (0x7c, 0x7b))
    {
        output.push('?');
        return;
    }
    if supplementary && (row, col) == (0x22, 0x37) {
        output.push_str("\0~");
        return;
    }
    let bytes = [0x8f, row + 0x80, col + 0x80];
    let slice = if supplementary {
        &bytes[..]
    } else {
        &bytes[1..]
    };
    match EUC_JP.decode_without_bom_handling_and_without_replacement(slice) {
        Some(c) => output.push_str(&c),
        None => output.push('?'),
    }
}

fn euc_jp(bytes: &[u8]) -> Option<String> {
    let mut out = String::with_capacity(bytes.len());
    let mut cursor = bytes.iter().copied();
    while let Some(b) = cursor.next() {
        match b {
            0..=127 => out.push(char::from(b)),
            0x8e => {
                let b = cursor.next().filter(|b| (0xa1..=0xdf).contains(b))?;
                out.push(kana(b - 0x40));
            }
            0x8f | 0xa1..=0xfe => {
                let supplementary = b == 0x8f;
                let row = if supplementary {
                    cursor.next().filter(|b| (0xa2..=0xed).contains(b))?
                } else {
                    b
                };
                let col = cursor.next().filter(|b| (0xa1..=0xfe).contains(b))?;
                jis_pair(&mut out, supplementary, row - 0x80, col - 0x80);
            }
            _ => return None,
        }
    }
    Some(out)
}

fn is_sjis(bytes: &[u8]) -> bool {
    // The JS detector skips high-valued opening bytes before checking the subsequent trail bytes.
    let mut cursor = bytes.iter().copied().skip_while(|b| *b > 0x80);
    while let Some(b) = cursor.next() {
        if b <= 0x80 || (0xa1..=0xdf).contains(&b) {
            continue;
        }
        if b == 0xa0 || b > 0xef || !matches!(cursor.next(), Some(0x40..=0x7e | 0x80..=0xfc)) {
            return false;
        }
    }
    true
}

fn shift_jis(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut cursor = bytes.iter().copied();
    while let Some(b) = cursor.next() {
        match b {
            0..=0x7f => out.push(char::from(b)),
            0xa1..=0xdf => out.push(kana(b - 0x40)),
            _ => {
                let trail = cursor.next().unwrap_or(0);
                let lead = match b {
                    0x81..=0x9f => b - 0x81,
                    0xe0..=0xef => b - 0xc1,
                    _ => {
                        out.push('?');
                        continue;
                    }
                };
                let row = 0x21 + lead * 2 + u8::from(trail >= 0x9f);
                let column = trail.wrapping_sub(match trail {
                    0..=0x7e => 0x1f,
                    0x7f..=0x9e => 0x20,
                    _ => 0x7e,
                });
                jis_pair(&mut out, false, row, column);
            }
        }
    }
    out
}

fn is_jis(bytes: &[u8]) -> bool {
    for w in bytes.windows(3) {
        if !w[0].is_ascii() {
            return false;
        }
        if matches!(
            w,
            [0x1b, b'$', b'(' | b'@' | b'B']
                | [0x1b, b'&', b'@']
                | [0x1b, b'(', b'B' | b'I' | b'J']
        ) {
            return true;
        }
    }
    false
}

fn jis(mut bytes: &[u8]) -> String {
    #[derive(Clone, Copy)]
    enum Mode {
        Roman,
        Kana,
        Standard,
        Supplementary,
    }
    let mut mode = Mode::Roman;
    let mut raw = Vec::with_capacity(bytes.len());
    while let Some((&b, rest)) = bytes.split_first() {
        bytes = rest;
        if b == 0x1b {
            let (next, skip) = match bytes {
                [b'$', b'B' | b'@', ..] => (Mode::Standard, 2),
                [b'(', b'I', ..] => (Mode::Kana, 2),
                [b'$', b'(', b'D', ..] => (Mode::Supplementary, 3),
                _ => (Mode::Roman, 2),
            };
            mode = next;
            bytes = bytes.get(skip..).unwrap_or_default();
            continue;
        }
        match mode {
            Mode::Roman => raw.push(b),
            Mode::Kana => raw.extend_from_slice(
                kana(b.wrapping_add(0x40))
                    .encode_utf8(&mut [0; 4])
                    .as_bytes(),
            ),
            Mode::Standard | Mode::Supplementary => {
                let mut character = String::new();
                let (&col, rest) = bytes.split_first().unwrap_or((&0, &[][..]));
                bytes = rest;
                jis_pair(&mut character, matches!(mode, Mode::Supplementary), b, col);
                raw.extend_from_slice(character.as_bytes());
            }
        }
    }
    raw_utf8(&raw)
}

pub fn decode_external_text(bytes: &[u8]) -> String {
    if bytes.iter().all(|&b| b.is_ascii() && b != 0 && b != 0x1b) {
        return raw_utf8(bytes);
    }
    if is_utf32(bytes) {
        return raw_utf8(bytes);
    }
    if let Some(value) = utf16(bytes) {
        return value;
    }
    if bytes.iter().any(|&b| b <= 7 || b == 0xff) {
        return raw_utf8(bytes);
    }
    if bytes.contains(&0x1b) && is_jis(bytes) {
        return jis(bytes);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        if bytes.iter().all(|&b| !b.is_ascii() || ascii_text(b)) {
            return text.strip_prefix('\u{feff}').unwrap_or(text).to_owned();
        }
    }
    if let Some(text) = euc_jp(bytes) {
        return text;
    }
    if is_sjis(bytes) {
        return shift_jis(bytes);
    }
    bytes.iter().copied().map(char::from).collect()
}
