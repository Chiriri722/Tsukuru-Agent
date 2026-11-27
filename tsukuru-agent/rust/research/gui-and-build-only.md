# GUI-only and build-only dependencies (D11, D12, D17, D18, D20)

These packages were isolated out of `src/core/` and CLI `src/js/` in `PR-01` and are NOT ported into the Milestone 1 Rust CLI binary:

- `electron-store` (D12): used only by `main.ts` for GUI settings persistence. Stays in Electron GUI.
- `@vitalets/google-translate-api` (D11): used only by `src/electron/legacy/translator.ts`. Stays in Electron GUI.
- `tcp-port-used` (D18): used only by `src/electron/legacy/translator.ts` for legacy local EzTrans bridge checks. Stays in Electron GUI.
- `fast-glob`: used only by `src/electron/legacy/projectConvert.ts`. Stays in Electron GUI (`ignore` + `globset` if ported in Milestone 2).
- `sass` (D17) and `typescript` (D20): dev/build scripts only (`npm run styles`, `scripts/check-complexity.js`, `scripts/check-layer-boundaries.js`). Outside the Rust runtime.
