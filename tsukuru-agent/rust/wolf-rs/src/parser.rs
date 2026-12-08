use crate::metadata::{ByteBuf, Span};

const V2: &[u8; 20] = b"\0\0\0\0\0\0\0\0\0\0WOLFM\0\0\0\0\0";
const V3: &[u8; 20] = b"\0\0\0\0\0\0\0\0\0\0WOLFM\0U\0\0\0";

pub(crate) fn map_version(bytes: &[u8]) -> Option<i32> {
    if bytes.starts_with(V2) {
        Some(2)
    } else if bytes.starts_with(V3) {
        Some(3)
    } else {
        None
    }
}

type ParseResult<T> = Result<T, &'static str>;

pub struct Command {
    pub kind: Option<i32>,
    pub strings: Vec<Span>,
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> ParseResult<&'a [u8]> {
        let start = self.pos;
        self.pos = start.checked_add(len).ok_or("Overflow Pointer Error")?;
        self.data
            .get(start..self.pos)
            .ok_or("Overflow Pointer Error")
    }
    fn byte(&mut self) -> ParseResult<u8> {
        Ok(self.take(1)?[0])
    }
    fn i32(&mut self) -> ParseResult<i32> {
        let s = self.take(4)?;
        Ok(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn count(&mut self) -> ParseResult<usize> {
        self.i32()?.try_into().map_err(|_| "negative Wolf length")
    }
    fn expect(&mut self, value: u8) -> ParseResult<()> {
        if self.byte()? == value {
            Ok(())
        } else {
            Err("ValidationNotEqualError")
        }
    }
    fn string_bytes(&mut self) -> ParseResult<&'a [u8]> {
        let len = self.count()?;
        if len > self.data.len().saturating_sub(self.pos) {
            return Err("Overflow Pointer Error");
        }
        self.take(len)
    }
    fn string(&mut self) -> ParseResult<Span> {
        let pos1 = self.pos;
        let raw = self.string_bytes()?;
        Ok(Span {
            pos1,
            pos2: pos1 + 4,
            pos3: self.pos,
            str: ByteBuf(raw.to_vec()),
            len: raw.len(),
        })
    }
    fn move_route(&mut self) -> ParseResult<()> {
        self.take(6)?;
        for _ in 0..self.count()? {
            self.byte()?;
            let words = self.byte()? as usize;
            self.take(words * 4)?;
            let bytes = self.byte()? as usize;
            self.take(bytes)?;
        }
        Ok(())
    }
    fn command(&mut self, pattern: bool) -> ParseResult<Command> {
        let nargs = self.byte()? as usize;
        let kind = if nargs == 0 {
            None
        } else {
            let code = self.i32()?;
            self.take((nargs - 1) * 4)?;
            Some(code)
        };
        if pattern && !kind.is_some_and(|code| (0..1000).contains(&code)) {
            return Err("invalid command");
        }
        self.byte()?; // indentation
        let count = self.byte()?;
        if pattern && count == 0 {
            return Err("empty command");
        }
        let mut strings = Vec::new();
        for _ in 0..count {
            let s = self.string()?;
            if pattern && s.str.last() != Some(&0) {
                return Err("unterminated pattern");
            }
            strings.push(s);
        }
        match self.byte()? {
            0 => (),
            1 if pattern => (),
            1 => self.move_route()?,
            _ => return Err("ValidationNotAnyOfError"),
        }
        Ok(Command { kind, strings })
    }

    fn page(&mut self, out: &mut Vec<Command>) -> ParseResult<()> {
        self.expect(121)?;
        self.take(4)?; // graphic ID
        self.string_bytes()?;
        self.take(4)?; // graphic properties
        self.take(37)?; // condition type, four flags, four variables and four values
        self.move_route()?;
        for _ in 0..self.count()? {
            out.push(self.command(false)?);
        }
        self.string_bytes()?; // opaque page data, length-prefixed
        self.expect(122)
    }

    fn event(&mut self, out: &mut Vec<Command>) -> ParseResult<()> {
        self.expect(111)?;
        if self.i32()? != 12345 {
            return Err("ValidationNotEqualError");
        }
        self.i32()?; // event ID
        self.string_bytes()?; // event name
        self.take(8)?; // coordinates
        let pages = self.count()?;
        self.string_bytes()?;
        for _ in 0..pages {
            self.page(out)?;
        }
        self.expect(112)
    }
}

pub fn map(data: &[u8], pattern: bool, version: &mut i32) -> ParseResult<Vec<Command>> {
    let mut r = Reader { data, pos: 0 };
    *version = map_version(r.take(20)?).ok_or("Unvalid 1")?;
    r.i32()?;
    if r.byte()? != if *version == 2 { 101 } else { 102 } {
        return Err("Unvalid 2");
    }
    r.string_bytes()?;
    r.i32()?; // tileset ID
    let width = r.count()?;
    let height = r.count()?;
    let events = r.count()?;
    let tile_bytes = width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(12))
        .ok_or("Overflow Pointer Error")?;
    r.take(tile_bytes)?;
    let mut out = Vec::new();
    if pattern {
        // The legacy scanner advances one byte even after a match, but stops at the
        // first failed candidate that has consumed the end of the buffer.
        for offset in r.pos..data.len() {
            r.pos = offset;
            match r.command(true) {
                Ok(cmd) => out.push(cmd),
                Err(_) if r.pos >= data.len() => break,
                Err(_) => (),
            }
        }
    } else {
        for _ in 0..events {
            r.event(&mut out)?;
        }
        r.expect(102)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN_MAP: &[u8] = include_bytes!(
        "../../app-cases/files/rust/record-fixtures/wolf-extracted/Game/data/Map001.mps"
    );

    #[test]
    fn reads_structured_commands_and_rejects_every_truncated_prefix() {
        let mut version = -1;
        let commands = map(KNOWN_MAP, false, &mut version).unwrap();
        assert_eq!(version, 3);
        assert_eq!(commands[0].kind, Some(101));
        let span = &commands[0].strings[0];
        assert_eq!(span.str.as_ref(), &KNOWN_MAP[span.pos2..span.pos3]);
        for end in 0..KNOWN_MAP.len() {
            assert!(map(&KNOWN_MAP[..end], false, &mut version).is_err());
        }
    }
}
