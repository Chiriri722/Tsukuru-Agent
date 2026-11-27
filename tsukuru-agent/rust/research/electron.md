# electron (D4)

- **Call sites (after PR-01 decoupling):** `main.ts`, `src/electron/*`, `src/electron/legacy/*`, `src/cli/electronMain.ts` (headless Electron wrapper removed in PR-11).
- **Decision:** Keep the interactive desktop GUI in Electron during Milestone 1 (`PR-01` through `PR-11`), wiring `src/electron/guiOperationWorker.ts` to the Rust CLI/core in `PR-11`. Evaluate migrating `src/html/*` to Tauri 2 only as a separate Milestone 2 decision after the pure-Rust CLI is proven stable.
