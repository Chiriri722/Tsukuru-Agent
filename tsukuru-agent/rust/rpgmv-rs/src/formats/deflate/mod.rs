//! Node's pinned Chromium zlib encodes compact RPG metadata with the default level (6).
//! The compressed bytes enter recorded pack hashes. See NOTICE.md for the upstream sources.
#![forbid(unsafe_code)]

mod bitwriter;
mod encoder;
mod longest_match;
mod trees;

pub(super) fn compress(input: &[u8]) -> Vec<u8> {
    let raw = encoder::encode(input);
    let mut framed = Vec::with_capacity(raw.len() + 6);
    // RFC 1950 header: DEFLATE with a 32 KiB window, default compression, no dictionary.
    framed.extend_from_slice(&[0x78, 0x9c]);
    framed.extend_from_slice(&raw);
    framed.extend_from_slice(&adler2::adler32_slice(input).to_be_bytes());
    framed
}
