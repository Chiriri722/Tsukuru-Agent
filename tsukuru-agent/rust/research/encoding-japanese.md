# encoding-japanese (D13)

- **Call sites:** `src/js/rpgmv/extract.ts:163` (`encoding.convert(bf, 'UTF8', 'AUTO')` for `ExternMessage.csv`).
- Stage 09 reproduces the original per-cell detection order and uses `encoding_rs` for character conversion. A statistical detector selected different encodings on ambiguous Shift_JIS/EUC-JP cells. The legacy duplicate-glyph mappings, BOM-less UTF-16, and byte fallback are covered by Node parity checks in `test/contract/rust-rpg-formats.test.js`.
