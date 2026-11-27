# encoding-japanese (D13)

- **Call sites:** `src/js/rpgmv/extract.ts:163` (`encoding.convert(bf, 'UTF8', 'AUTO')` for `ExternMessage.csv`).
- **Rust replacement:** `chardetng` (`Apache-2.0` OR `MIT`) for automatic Japanese/UTF-8/Shift_JIS/EUC-JP detection combined with `encoding_rs` (`Apache-2.0` OR `MIT`) for decoding to UTF-8.
- **Notes:** See `iconv-lite.md` for shared Shift_JIS round-trip guarantees. Record golden CSV fixtures with UTF-8, Shift_JIS, and EUC-JP samples in PR-09.
