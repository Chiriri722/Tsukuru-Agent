# original-fs (D15)

- **Call sites:** `src/core/physicalFs.ts:5`.
- **Rust replacement:** `std::fs` (Rust standard library).
- **Rationale:** `original-fs` only exists to bypass Electron's virtual ASAR filesystem hook when running inside an Electron process. Once lifted to native Rust, `std::fs` accesses the physical OS filesystem directly.
