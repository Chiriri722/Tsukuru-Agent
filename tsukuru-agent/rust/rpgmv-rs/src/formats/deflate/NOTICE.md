# RPG mapping compression

The mapping encoder is an altered source distribution of `zlib-bitexact-rs` 0.131.1 at commit `ee337f437fe149edbeb3f4d15ea7ab4b7b3719cf`. Its bit writer, Huffman trees and lazy match search implement stock zlib 1.3.1. [Upstream Rust source](https://github.com/danifunker/zlib-bitexact-rs/tree/ee337f437fe149edbeb3f4d15ea7ab4b7b3719cf)

Tsukuru selects the level-6 configuration, inserts four-byte little-endian words into the Chromium ANZAC++ dictionary, refills that dictionary at window boundaries, and wraps the resulting DEFLATE stream with its RFC 1950 header and Adler-32 checksum. These changes reproduce the compressed `.extracteddata` bytes that enter Node-generated compact-pack checksums. The reference is the Chromium zlib implementation bundled with Node v24.14.0. [Compression engine](https://github.com/nodejs/node/blob/v24.14.0/deps/zlib/deflate.c) · [Dictionary insertion](https://github.com/nodejs/node/blob/v24.14.0/deps/zlib/contrib/optimizations/insert_string.h)

The accompanying license file contains the original BSD-3-Clause and zlib terms and the Chromium BSD notice. Preserve it in binary distributions containing this module. [License notices](LICENSE)
