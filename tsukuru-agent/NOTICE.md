# NOTICE — Tsukuru agent (Tsukuru Extractor Headless CLI 개조)

## 원저작물 / Original Work

- **Tsukuru Extractor (mvextractor)** 2.3.0
- Upstream: https://github.com/gramedcart/tsukuru_extractor (원 저장소: https://github.com/gramedcart/mvextractor)
- Original author: Sziya
- License: **GNU General Public License v3.0** (저장소 루트의 `LICENSE` 전문 참조)

이 프로젝트는 위 원저작물의 수정본(modified version)이며, GPLv3 조건에 따라
동일한 라이선스로 배포된다. 기존 `package.json`의 `"license": "MIT"` 표기는
저장소의 `LICENSE`(GPLv3)와 불일치했으므로 GPLv3로 정정했다.

## 수정 사실 및 변경일 / Notices of Modification

- **변경일**: 2026-08-02
- **수정자**: Tsukuru agent 작업(계획서: "Tsukuru Extractor Headless CLI 개조 계획")
- **주요 수정 내용**:
  1. RPG MV/MZ 추출·적용 로직을 UI 비의존 `RpgMakerService`로 분리 (`src/js/rpgmv/RpgMakerService.ts`)
  2. Wolf 추출·적용 로직을 UI 비의존 `WolfService`로 분리 (`src/js/wolf/WolfService.ts`)
  3. 전역 상태를 작업 Context(`src/core/context.ts`)로 이관, 진행률·로그·오류를 `ProgressSink`/`Logger`/`OperationError`로 추상화 (`src/core/types.ts`)
  4. Headless CLI 추가: `tsukuru-agent run --request <file|->` (`src/cli/`), verify/extract/patch/apply 작업
  5. `Extract/manifest.json` 및 `Extract/_Extract` 매니페스트·SHA-256 검증·원자적 쓰기 추가 (`src/core/manifest*.ts`, `src/core/atomic.ts`)
  6. 기존 GUI는 동일 서비스 계층을 호출하는 adapter로 재배선 (`src/electron/guiContext.ts`, `main.ts`, `apply.ts`, `src/js/wolf/main.ts`)
  7. 알려진 원본 결함 정정: `apply`의 `.Completed` 오타 로직, wolf apply의 msgpack Buffer/Uint8Array 문제(세부 내용은 작업 문서 notes.md 참조)

2026-12-15에 독립 실행형 CLI와 Electron GUI의 번역 작업에 Rust 엔진을 연결했다.

## 소스 제공 / Source Availability

수정본 소스와 빌드 스크립트는 [Tsukuru Agent 저장소](https://github.com/Chiriri722/Tsukuru-Agent)의
`tsukuru-agent` 디렉터리에서 관리한다.

## 의존성 고지 / Third-Party Dependencies

배포물의 `THIRD-PARTY-NOTICES`에 각 패키지의 라이선스와 저작권 고지 전문을 수록했다.
아래 목록은 `package-lock.json`의 직접·간접 런타임 의존성과 `rust/Cargo.lock`의 모든 외부
크레이트를 포함한다. Electron GUI용 의존성과 빌드·다른 플랫폼용 크레이트도 목록에 포함한다.
독립 실행형 CLI ZIP에는 Node.js와 Electron 런타임을 포함하지 않는다.

<!-- generated-license-index -->

### npm runtime

| Package | Declared license |
| --- | --- |
| `@electron/asar@3.4.1` | `MIT` |
| `@electron/fuses@1.8.0` | `MIT` |
| `@fast-csv/format@4.3.5` | `MIT` |
| `@fast-csv/parse@4.3.6` | `MIT` |
| `@msgpack/msgpack@2.8.0` | `ISC` |
| `@nodelib/fs.scandir@2.1.5` | `MIT` |
| `@nodelib/fs.stat@2.0.5` | `MIT` |
| `@nodelib/fs.walk@1.2.8` | `MIT` |
| `@types/http-errors@1.8.2` | `MIT` |
| `@types/node@14.18.63` | `MIT` |
| `@vitalets/google-translate-api@9.2.1` | `MIT` |
| `acorn@8.18.0` | `MIT` |
| `adm-zip@0.6.0` | `MIT` |
| `ajv-formats@2.1.1` | `MIT` |
| `ajv@8.20.0` | `MIT` |
| `ansi-styles@4.3.0` | `MIT` |
| `argparse@2.0.1` | `Python-2.0` |
| `at-least-node@1.0.0` | `ISC` |
| `atomically@1.7.0` | `MIT` |
| `balanced-match@1.0.2` | `MIT` |
| `brace-expansion@1.1.18` | `MIT` |
| `braces@3.0.3` | `MIT` |
| `chalk@4.1.2` | `MIT` |
| `color-convert@2.0.1` | `MIT` |
| `color-name@1.1.4` | `MIT` |
| `commander@5.1.0` | `MIT` |
| `concat-map@0.0.1` | `MIT` |
| `conf@10.2.0` | `MIT` |
| `debounce-fn@4.0.0` | `MIT` |
| `debug@4.3.1` | `MIT` |
| `deep-is@0.1.4` | `MIT` |
| `depd@2.0.0` | `MIT` |
| `dot-prop@6.0.1` | `MIT` |
| `electron-store@8.2.0` | `MIT` |
| `encoding-japanese@1.0.30` | `MIT` |
| `env-paths@2.2.1` | `MIT` |
| `fast-csv@4.3.6` | `MIT` |
| `fast-deep-equal@3.1.3` | `MIT` |
| `fast-glob@3.3.3` | `MIT` |
| `fast-uri@3.1.5` | `BSD-3-Clause` |
| `fastq@1.20.1` | `ISC` |
| `fill-range@7.1.1` | `MIT` |
| `find-up@3.0.0` | `MIT` |
| `fs-extra@10.1.0` | `MIT` |
| `fs-extra@9.1.0` | `MIT` |
| `fs.realpath@1.0.0` | `ISC` |
| `glob-parent@5.1.2` | `ISC` |
| `glob@7.2.3` | `ISC` |
| `graceful-fs@4.2.11` | `ISC` |
| `has-flag@4.0.0` | `MIT` |
| `http-errors@2.0.1` | `MIT` |
| `iconv-lite@0.6.3` | `MIT` |
| `inflight@1.0.6` | `ISC` |
| `inherits@2.0.4` | `ISC` |
| `ip-regex@2.1.0` | `MIT` |
| `is-extglob@2.1.1` | `MIT` |
| `is-glob@4.0.3` | `MIT` |
| `is-number@7.0.0` | `MIT` |
| `is-obj@2.0.0` | `MIT` |
| `is-url@1.2.4` | `MIT` |
| `is2@2.0.1` | `MIT` |
| `js-yaml@4.3.1` | `MIT` |
| `json-schema-traverse@1.0.0` | `MIT` |
| `json-schema-typed@7.0.3` | `BSD-2-Clause` |
| `jsonfile@6.2.1` | `MIT` |
| `locate-path@3.0.0` | `MIT` |
| `lodash.escaperegexp@4.1.2` | `MIT` |
| `lodash.groupby@4.6.0` | `MIT` |
| `lodash.isboolean@3.0.3` | `MIT` |
| `lodash.isequal@4.5.0` | `MIT` |
| `lodash.isfunction@3.0.9` | `MIT` |
| `lodash.isnil@4.0.0` | `MIT` |
| `lodash.isundefined@3.0.1` | `MIT` |
| `lodash.uniq@4.5.0` | `MIT` |
| `merge2@1.4.1` | `MIT` |
| `micromatch@4.0.8` | `MIT` |
| `mimic-fn@2.1.0` | `MIT` |
| `mimic-fn@3.1.0` | `MIT` |
| `minimatch@3.1.5` | `ISC` |
| `minimist@1.2.8` | `MIT` |
| `ms@2.1.2` | `MIT` |
| `node-fetch@2.7.0` | `MIT` |
| `once@1.4.0` | `ISC` |
| `onetime@5.1.2` | `MIT` |
| `p-limit@2.3.0` | `MIT` |
| `p-locate@3.0.0` | `MIT` |
| `p-try@2.2.0` | `MIT` |
| `path-exists@3.0.0` | `MIT` |
| `path-is-absolute@1.0.1` | `MIT` |
| `pe-library@0.4.1` | `MIT` |
| `picomatch@2.3.2` | `MIT` |
| `pkg-up@3.1.0` | `MIT` |
| `queue-microtask@1.2.3` | `MIT` |
| `require-from-string@2.0.2` | `MIT` |
| `resedit@1.7.2` | `MIT` |
| `reusify@1.1.0` | `MIT` |
| `run-parallel@1.2.0` | `MIT` |
| `safer-buffer@2.1.2` | `MIT` |
| `semver@7.8.5` | `ISC` |
| `setprototypeof@1.2.0` | `ISC` |
| `statuses@2.0.2` | `MIT` |
| `supports-color@7.2.0` | `MIT` |
| `tcp-port-used@1.0.3` | `MIT` |
| `to-regex-range@5.0.1` | `MIT` |
| `toidentifier@1.0.1` | `MIT` |
| `tr46@0.0.3` | `MIT` |
| `type-fest@2.19.0` | `(MIT OR CC0-1.0)` |
| `universalify@2.0.1` | `MIT` |
| `webidl-conversions@3.0.1` | `BSD-2-Clause` |
| `whatwg-url@5.0.0` | `MIT` |
| `wrappy@1.0.2` | `ISC` |

### Rust workspace

| Package | Declared license |
| --- | --- |
| `adler2@2.0.1` | `0BSD OR MIT OR Apache-2.0` |
| `aho-corasick@1.1.5` | `Unlicense OR MIT` |
| `allocator-api2@0.2.21` | `MIT OR Apache-2.0` |
| `android_system_properties@0.1.6` | `MIT OR Apache-2.0` |
| `arbitrary@1.5.0` | `MIT OR Apache-2.0` |
| `arraydeque@0.5.1` | `MIT OR Apache-2.0` |
| `autocfg@1.5.1` | `Apache-2.0 OR MIT` |
| `bit-set@0.8.0` | `Apache-2.0 OR MIT` |
| `bit-vec@0.8.0` | `Apache-2.0 OR MIT` |
| `bitflags@2.13.2` | `MIT OR Apache-2.0` |
| `block-buffer@0.10.4` | `MIT OR Apache-2.0` |
| `bumpalo@3.20.4` | `MIT OR Apache-2.0` |
| `bytecount@0.6.9` | `Apache-2.0 OR MIT` |
| `castaway@0.2.4` | `MIT` |
| `cc@1.11.3` | `MIT OR Apache-2.0` |
| `cfg-if@1.0.5` | `MIT OR Apache-2.0` |
| `chrono@0.4.45` | `MIT OR Apache-2.0` |
| `compact_str@0.10.0` | `MIT` |
| `convert_case@0.6.0` | `MIT` |
| `core-foundation-sys@0.8.7` | `MIT OR Apache-2.0` |
| `core_detect@1.0.0` | `MIT OR Apache-2.0` |
| `cow-utils@0.1.3` | `MIT` |
| `cpufeatures@0.2.17` | `MIT OR Apache-2.0` |
| `crc32fast@1.5.6` | `MIT OR Apache-2.0` |
| `crossbeam-utils@0.8.23` | `MIT OR Apache-2.0` |
| `crypto-common@0.1.7` | `MIT OR Apache-2.0` |
| `csv@1.4.0` | `Unlicense OR MIT` |
| `csv-core@0.1.13` | `Unlicense OR MIT` |
| `ctor@0.2.9` | `Apache-2.0 OR MIT` |
| `dataview@1.1.0` | `MIT` |
| `derive_arbitrary@1.5.0` | `MIT OR Apache-2.0` |
| `derive_pod@0.1.3` | `MIT` |
| `digest@0.10.7` | `MIT OR Apache-2.0` |
| `displaydoc@0.2.7` | `MIT OR Apache-2.0` |
| `either@1.19.0` | `MIT OR Apache-2.0` |
| `encoding_rs@0.8.44` | `(Apache-2.0 OR MIT) AND BSD-3-Clause` |
| `equivalent@1.0.3` | `Apache-2.0 OR MIT` |
| `errno@0.3.15` | `MIT OR Apache-2.0` |
| `fancy-regex@0.14.0` | `MIT` |
| `fastrand@2.5.0` | `Apache-2.0 OR MIT` |
| `find-msvc-tools@0.1.15` | `MIT OR Apache-2.0` |
| `flate2@1.1.11` | `MIT OR Apache-2.0` |
| `foldhash@0.2.0` | `Zlib` |
| `futures-core@0.3.34` | `MIT OR Apache-2.0` |
| `futures-task@0.3.34` | `MIT OR Apache-2.0` |
| `futures-util@0.3.34` | `MIT OR Apache-2.0` |
| `generic-array@0.14.7` | `MIT` |
| `getrandom@0.4.3` | `MIT OR Apache-2.0` |
| `hashbrown@0.17.2` | `MIT OR Apache-2.0` |
| `iana-time-zone@0.1.65` | `MIT OR Apache-2.0` |
| `iana-time-zone-haiku@0.1.2` | `MIT OR Apache-2.0` |
| `icu_collator@2.4.1` | `Unicode-3.0` |
| `icu_collator_data@2.4.0` | `Unicode-3.0` |
| `icu_collections@2.4.0` | `Unicode-3.0` |
| `icu_locale_core@2.4.0` | `Unicode-3.0` |
| `icu_locale_fallback@2.4.0` | `Unicode-3.0` |
| `icu_locale_fallback_data@2.4.0` | `Unicode-3.0` |
| `icu_normalizer@2.4.0` | `Unicode-3.0` |
| `icu_normalizer_data@2.4.0` | `Unicode-3.0` |
| `icu_properties@2.4.0` | `Unicode-3.0` |
| `icu_properties_data@2.4.0` | `Unicode-3.0` |
| `icu_provider@2.4.0` | `Unicode-3.0` |
| `icu_segmenter@2.4.0` | `Unicode-3.0` |
| `icu_segmenter_data@2.4.0` | `Unicode-3.0` |
| `indexmap@2.14.2` | `Apache-2.0 OR MIT` |
| `itertools@0.15.0` | `MIT OR Apache-2.0` |
| `itoa@1.0.19` | `MIT OR Apache-2.0` |
| `js-sys@0.3.107` | `MIT OR Apache-2.0` |
| `libc@0.2.191` | `MIT OR Apache-2.0` |
| `libloading@0.8.9` | `ISC` |
| `linux-raw-sys@0.12.1` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `litemap@0.8.3` | `Unicode-3.0` |
| `log@0.4.35` | `MIT OR Apache-2.0` |
| `memchr@2.8.3` | `Unlicense OR MIT` |
| `miniz_oxide@0.9.1` | `MIT OR Zlib OR Apache-2.0` |
| `multiversion_no_op@1.0.0` | `Apache-2.0 OR MIT` |
| `napi@2.16.17` | `MIT` |
| `napi-build@2.7.0` | `MIT` |
| `napi-derive@2.16.13` | `MIT` |
| `napi-derive-backend@1.0.75` | `MIT` |
| `napi-sys@2.4.0` | `MIT` |
| `no-std-compat@0.4.1` | `MIT` |
| `nonmax@0.5.5` | `MIT OR Apache-2.0` |
| `num-bigint@0.5.1` | `MIT OR Apache-2.0` |
| `num-integer@0.1.47` | `MIT OR Apache-2.0` |
| `num-traits@0.2.19` | `MIT OR Apache-2.0` |
| `once_cell@1.21.4` | `MIT OR Apache-2.0` |
| `oxc_allocator@0.158.0` | `MIT` |
| `oxc_ast@0.158.0` | `MIT` |
| `oxc_ast_macros@0.158.0` | `MIT` |
| `oxc_ast_visit@0.158.0` | `MIT` |
| `oxc_data_structures@0.158.0` | `MIT` |
| `oxc_diagnostics@0.158.0` | `MIT` |
| `oxc_ecmascript@0.158.0` | `MIT` |
| `oxc_estree@0.158.0` | `MIT` |
| `oxc_index@5.0.1` | `MIT` |
| `oxc_parser@0.158.0` | `MIT` |
| `oxc_regular_expression@0.158.0` | `MIT` |
| `oxc_semantic@0.158.0` | `MIT` |
| `oxc_span@0.158.0` | `MIT` |
| `oxc_str@0.158.0` | `MIT` |
| `oxc_syntax@0.158.0` | `MIT` |
| `pelite@0.10.0` | `MIT` |
| `pelite-macros@0.1.1` | `MIT` |
| `percent-encoding@2.3.2` | `MIT OR Apache-2.0` |
| `phf@0.14.0` | `MIT` |
| `phf_generator@0.14.0` | `MIT` |
| `phf_macros@0.14.0` | `MIT` |
| `phf_shared@0.14.0` | `MIT` |
| `pin-project-lite@0.2.18` | `Apache-2.0 OR MIT` |
| `potential_utf@0.1.6` | `Unicode-3.0` |
| `proc-macro2@1.0.107` | `MIT OR Apache-2.0` |
| `quote@1.0.47` | `MIT OR Apache-2.0` |
| `r-efi@6.0.0` | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` |
| `regex@1.13.2` | `MIT OR Apache-2.0` |
| `regex-automata@0.4.19` | `MIT OR Apache-2.0` |
| `regex-syntax@0.8.12` | `MIT OR Apache-2.0` |
| `rmp@0.8.15` | `MIT` |
| `rmp-serde@1.3.1` | `MIT` |
| `rustc-hash@2.1.4` | `Apache-2.0 OR MIT` |
| `rustix@1.1.6` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| `rustversion@1.0.23` | `MIT OR Apache-2.0` |
| `ryu@1.0.23` | `Apache-2.0 OR BSL-1.0` |
| `ryu-js@1.0.4` | `Apache-2.0 OR BSL-1.0` |
| `saphyr-parser@0.4.1` | `MIT OR Apache-2.0` |
| `scopeguard@1.2.0` | `MIT OR Apache-2.0` |
| `self_cell@1.3.0` | `Apache-2.0 OR GPL-2.0-only` |
| `semver@1.0.28` | `MIT OR Apache-2.0` |
| `seq-macro@0.3.6` | `MIT OR Apache-2.0` |
| `serde@1.0.229` | `MIT OR Apache-2.0` |
| `serde_core@1.0.229` | `MIT OR Apache-2.0` |
| `serde_derive@1.0.229` | `MIT OR Apache-2.0` |
| `serde_json@1.0.154` | `MIT OR Apache-2.0` |
| `sha2@0.10.9` | `MIT OR Apache-2.0` |
| `shlex@2.0.1` | `MIT OR Apache-2.0` |
| `simd-adler32@0.3.10` | `MIT` |
| `simdutf8@0.1.5` | `MIT OR Apache-2.0` |
| `siphasher@1.0.4` | `MIT OR Apache-2.0` |
| `slab@0.4.12` | `MIT` |
| `smallvec@1.16.6` | `MIT OR Apache-2.0` |
| `smawk@0.3.3` | `MIT` |
| `stable_deref_trait@1.2.1` | `MIT OR Apache-2.0` |
| `static_assertions@1.1.0` | `MIT OR Apache-2.0` |
| `syn@2.0.119` | `MIT OR Apache-2.0` |
| `syn@3.0.10` | `MIT OR Apache-2.0` |
| `synstructure@0.14.0` | `MIT` |
| `sys-locale@0.3.2` | `MIT OR Apache-2.0` |
| `tempfile@3.27.0` | `MIT OR Apache-2.0` |
| `textwrap@0.16.4` | `MIT` |
| `thiserror@2.0.21` | `MIT OR Apache-2.0` |
| `thiserror-impl@2.0.21` | `MIT OR Apache-2.0` |
| `tinystr@0.8.5` | `Unicode-3.0` |
| `tinyvec@1.13.3` | `Zlib OR Apache-2.0 OR MIT` |
| `typenum@1.20.1` | `MIT OR Apache-2.0` |
| `unicode-id-start@1.5.0` | `(MIT OR Apache-2.0) AND Unicode-3.0` |
| `unicode-ident@1.0.27` | `(MIT OR Apache-2.0) AND Unicode-3.0` |
| `unicode-normalization@0.1.26` | `(MIT OR Apache-2.0) AND Unicode-3.0` |
| `unicode-segmentation@1.13.3` | `MIT OR Apache-2.0` |
| `unicode-width@0.2.3` | `MIT OR Apache-2.0` |
| `utf16_iter@1.1.0` | `Apache-2.0 OR MIT` |
| `utf8_iter@1.1.0` | `Apache-2.0 OR MIT` |
| `utf_types@1.0.0` | `Apache-2.0 OR MIT` |
| `uuid@1.29.3` | `Apache-2.0 OR MIT` |
| `version_check@0.9.5` | `MIT OR Apache-2.0` |
| `wasm-bindgen@0.2.130` | `MIT OR Apache-2.0` |
| `wasm-bindgen-macro@0.2.130` | `MIT OR Apache-2.0` |
| `wasm-bindgen-macro-support@0.2.130` | `MIT OR Apache-2.0` |
| `wasm-bindgen-shared@0.2.130` | `MIT OR Apache-2.0` |
| `winapi@0.3.9` | `MIT OR Apache-2.0` |
| `winapi-i686-pc-windows-gnu@0.4.0` | `MIT OR Apache-2.0` |
| `winapi-x86_64-pc-windows-gnu@0.4.0` | `MIT OR Apache-2.0` |
| `windows-core@0.62.2` | `MIT OR Apache-2.0` |
| `windows-implement@0.60.2` | `MIT OR Apache-2.0` |
| `windows-interface@0.59.3` | `MIT OR Apache-2.0` |
| `windows-link@0.2.1` | `MIT OR Apache-2.0` |
| `windows-result@0.4.1` | `MIT OR Apache-2.0` |
| `windows-strings@0.5.1` | `MIT OR Apache-2.0` |
| `windows-sys@0.61.2` | `MIT OR Apache-2.0` |
| `write16@1.0.0` | `Apache-2.0 OR MIT` |
| `writeable@0.6.4` | `Unicode-3.0` |
| `yoke@0.8.4` | `Unicode-3.0` |
| `yoke-derive@0.8.4` | `Unicode-3.0` |
| `zerofrom@0.1.8` | `Unicode-3.0` |
| `zerofrom-derive@0.1.8` | `Unicode-3.0` |
| `zerotrie@0.2.5` | `Unicode-3.0` |
| `zerovec@0.11.9` | `Unicode-3.0` |
| `zerovec-derive@0.11.7` | `Unicode-3.0` |
| `zip@2.6.1` | `MIT` |
| `zlib-rs@0.6.9` | `Zlib` |
| `zmij@1.0.23` | `MIT` |
| `zmij_ecma@1.0.23` | `MIT` |
| `zopfli@0.8.4` | `Apache-2.0` |

<!-- /generated-license-index -->
