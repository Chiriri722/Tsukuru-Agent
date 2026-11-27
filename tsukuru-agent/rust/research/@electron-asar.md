# @electron/asar (D5)

- **Call sites:** `src/core/container/adapters/asar.ts`, `src/core/electronProfileProbe.ts`, `src/core/rpgTranslationPack.ts`, `src/core/runtimeDiagnostics.ts`, `src/cli/operations/apply.ts`.
- **Used APIs:** `getRawHeader`, `listPackage`, `statFile`, `extractFile`, `createPackageWithOptions`, header JSON SHA-256 (`calculateAsarHeaderSha256`).
- **Rust replacement:** Dedicated internal bounded module in `container-rs` (pure Rust, GPL-3.0-only) reading and writing Chromium Pickle headers (`u32` payload size + `u32` JSON string length + 4-byte aligned JSON tree + concatenated file payloads) using `serde_json` (`preserve_order`) and `sha2`.
- **Rationale:** `@electron/asar` format is simple and stable, whereas external crates often skip `app.asar.unpacked` size checks, symlink rejection, malformed-entry counting (`invalidEntryCount`), and `experimentalMalformedAsarRepack` valid-entry subset filtering. Implementing the bounded reader/writer directly guarantees exact security parity.
