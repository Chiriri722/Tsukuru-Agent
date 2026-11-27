# @msgpack/msgpack (D8)

- **Call sites:** `src/js/wolf/extract/wolfExtData.ts`, `src/cli/patcher.ts`.
- **Used APIs:** `encode` and `decode` combined with Node `zlib.deflateSync` and `zlib.inflateSync` for Wolf `_Extract/.extracteddata`.
- **Rust replacement:** `rmp-serde` (`MIT` / `Apache-2.0`) + `flate2` (`MIT` / `Apache-2.0`, zlib backend).
- **Edge cases:** Preserve binary `Uint8Array` (`serde_bytes::ByteBuf`) encoding for `str.str` and `cache` values so Node-produced and Rust-produced `.extracteddata` files interoperate seamlessly.
