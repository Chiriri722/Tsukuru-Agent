# iconv-lite (D6) and encoding-japanese (D13)

- **Call sites:** `src/core/encoding.ts`, `src/core/validation/engines/wolf.ts`, `src/core/validation/engines/tyrano.ts`, `src/js/rpgmv/edtool.ts`, `src/js/tyrano/TyranoService.ts`, `src/js/rpgmv/extract.ts`.
- **Used APIs:** Shift_JIS/CP932 and UTF-8 encode/decode with unrepresentable character detection (`E_ENCODING_UNREPRESENTABLE`), plus `encoding.convert(buf, 'UTF8', 'AUTO')` in `extract.ts`.
- **Rust replacement:** `encoding_rs` (`Apache-2.0` OR `MIT`) + `chardetng` (`Apache-2.0` OR `MIT`).
- **Edge cases:** `encoding_rs::SHIFT_JIS.encode(text)` returns `had_errors: true` whenever a character cannot be represented in Shift_JIS/Windows-31J (such as Hangul or emoji). Surface that exact boolean as `E_ENCODING_UNREPRESENTABLE` without writing lossy replacement bytes.
