# Rust crate research index (PR-02)

This folder records the vetted Rust replacements for every runtime and build dependency flagged by `rust-anything analyze --whole-app` (`D4` through `D20`).

Every crate selected for the Rust CLI workspace must satisfy `GPL-3.0-only` license compatibility (`MIT`, `Apache-2.0`, `Apache-2.0 WITH LLVM-exception`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `MPL-2.0`, `Unicode-3.0`, `Unicode-DFS-2016`, `CC0-1.0`, `Unlicense`, `BSL-1.0`, `GPL-3.0-only`, `GPL-3.0-or-later`, `0BSD`). Enforced by `scripts/check-rust-supply-chain.js`.

| Dependency | Decision | Scope | Rust target | License | Target PR |
| --- | --- | --- | --- | --- | --- |
| `@electron/asar` | D5 | CLI core + container | Bounded pure-Rust ASAR pickle/JSON reader-writer | Internal (GPL-3.0-only) | PR-05 |
| `@electron/fuses` | D10 | CLI core diagnostics | Pure-Rust fuse wire binary scanner (32-byte sentinel) | Internal (GPL-3.0-only) | PR-04 |
| `@msgpack/msgpack` | D8 | Wolf + CLI patcher | `rmp-serde` + `flate2` | MIT / Apache-2.0 | PR-07 |
| `acorn` | D20+ | GDevelop + RPG validation | `oxc_parser` + `oxc_ast` + `oxc_span` | MIT | PR-08 / PR-09 |
| `adm-zip` | D9 | NW.js container | `zip` + `flate2` | MIT / Apache-2.0 | PR-05 |
| `encoding-japanese` | D13 | RPG extract CSV | Legacy detection order with `encoding_rs` | MIT / Apache-2.0 | PR-09 |
| `fast-csv` | D14 | RPG extract CSV | `csv` | MIT / Unlicense | PR-09 |
| `fast-glob` | GUI | GUI projectConvert | Keep in Electron GUI (`ignore` + `globset` if ported later) | MIT / Unlicense | Milestone 2 |
| `fs-extra` | D7 | Shared FS | `std::fs` + `walkdir` + Windows reparse checks | MIT / Unlicense | PR-04 |
| `iconv-lite` | D6 | Encoding + Wolf + Tyrano | `encoding_rs` (Shift_JIS, CP932, UTF-8) | MIT / Apache-2.0 | PR-03 / PR-06 / PR-07 |
| `js-yaml` | D19 | RPG YAML mode | `serde_yaml_ng` or `saphyr` (recorded parity cases) | MIT / Apache-2.0 | PR-09 |
| `original-fs` | D15 | Physical FS outside ASAR | `std::fs` (native binary has no Electron ASAR FS hook) | Rust std | PR-04 |
| `resedit` | D16 | PE `INTEGRITY/ELECTRONASAR` | `pelite` (read-only PE32/PE32+ resource directory) | MIT | PR-04 |
| `electron` | D4 | Desktop GUI shell | Keep in Electron GUI (CLI lifted to pure Rust in PR-11) | N/A (GUI) | PR-11 / Milestone 2 |
| `electron-store` | D12 | GUI settings | Keep in Electron GUI | N/A (GUI) | Milestone 2 |
| `@vitalets/google-translate-api` | D11 | GUI legacy translator | Keep in `src/electron/legacy/` | N/A (GUI) | Milestone 2 |
| `tcp-port-used` | D18 | GUI legacy EzTrans bridge | Keep in `src/electron/legacy/` | N/A (GUI) | Milestone 2 |
| `sass` | D17 | Build script SCSS | Build-time tool only, outside Rust CLI | N/A (build) | Not ported |
| `typescript` | D20 | Build/lint script AST | Build-time tool only (`oxc` if ever needed) | N/A (build) | Not ported |
