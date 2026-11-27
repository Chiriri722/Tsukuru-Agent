# @electron/fuses (D10)

- **Call sites:** `src/core/runtimeDiagnostics.ts` (`getCurrentFuseWire`, `FuseV1Options`, `FuseState`).
- **Used APIs:** Read-only detection of `RunAsNode`, `EnableEmbeddedAsarIntegrityValidation`, and `OnlyLoadAppFromAsar`. Never mutates binaries.
- **Rust replacement:** Dedicated internal pure-Rust binary scanner in `core-runtime-rs` searching for Electron's 32-byte ASCII sentinel (`dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX`), parsing fuse wire version byte, fuse count byte, and per-fuse state bytes (`'0'` disabled, `'1'` enabled, `'r'` removed).
- **Rationale:** Read-only wire inspection is under 60 lines of zero-dependency Rust and avoids introducing any binary-patching library. Verified against real signed and unsigned Electron 43.4.1 binaries in PR-04.
