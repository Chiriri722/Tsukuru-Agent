# resedit (D16)

- **Call sites:** `src/core/runtimeDiagnostics.ts:138-142` (`NtExecutable.from`, `NtExecutableResource.from` reading `INTEGRITY` / `ELECTRONASAR` UTF-8 JSON resource).
- **Used APIs:** Strictly read-only PE32/PE32+ resource lookup ignoring Authenticode certificate table (`ignoreCert: true`). Never writes or modifies executables.
- **Rust replacement:** `pelite` (`MIT`), zero-copy pure-Rust PE32/PE32+ parser with resource directory traversal (`pe.resources()?.find_resource(...)`).
- **Edge cases:** Strip optional UTF-8 BOM (`\u{FEFF}`) and trailing NUL bytes (`\0`) before JSON parsing; handle both PE32 and PE32+ executables identically to `runtimeDiagnostics.ts`.
