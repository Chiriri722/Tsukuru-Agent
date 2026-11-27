# fs-extra (D7) and original-fs (D15)

- **Call sites:** `src/js/rpgmv/fileCrypto.ts`, `src/js/wolf/extract/decrypter.ts`, `src/core/physicalFs.ts`, `src/js/libs/preprocess.ts`, `src/electron/legacy/projectConvert.ts`.
- **Used APIs:** Recursive directory copy/cleanup (`removeSync`, `emptyDirSync`, `readdirSync`) and bypassing Electron's patched ASAR `fs` via `original-fs`.
- **Rust replacement:** `std::fs` + `walkdir` (`MIT` OR `Unlicense`) + Win32 reparse-point/junction checks via `windows-sys` (`MIT` OR `Apache-2.0`).
- **Rationale:** A standalone Rust binary has no Electron ASAR `fs` monkey-patch, so `std::fs` always operates directly on physical files (`original-fs` becomes a no-op). Symlinks and Windows junctions are checked explicitly via `std::fs::symlink_metadata` and `FILE_ATTRIBUTE_REPARSE_POINT`.
