# Port rules

Behavior the port must keep exactly, learned from corrections. Every agent prompt rust-anything writes includes these rules. Edit them by hand, or add one with `rust-anything rules --add`.

- Use only GPL-3.0-compatible Rust crates (MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, MPL-2.0, Unicode-3.0, GPL-3.0-only).
- Keep CLI stdout strictly to one final JSON object matching schemaVersion v1/v2 contracts; write all progress and diagnostic logs to stderr.
- Never mutate original game files or archives in place; validate and stage atomically before publishing and roll back on error or cancellation.
- Never bypass Electron ASAR integrity fuses, Authenticode signature checks, or protected-script guards (GDevelop code*.js, Tyrano Config.tjs, RPG plugins).
- Preserve Shift_JIS/CP932 and UTF-8 round-trip fidelity; reject unrepresentable characters with E_ENCODING_UNREPRESENTABLE instead of lossy conversion.
- Preserve JSON object key order using serde_json preserve_order (indexmap with shift_remove) and match JS UTF-16 AST span offsets for GDevelop code profiles.
- Use --allocator rusty_alloc on Windows builds so crates compile without requiring a C compiler on PATH.
