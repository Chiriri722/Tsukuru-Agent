# adm-zip (D9)

- **Call sites:** `src/core/container/adapters/nwjs.ts` (`inspectNwArchive`, extract, repack), `src/core/container/nwjsAppendedZip.ts`.
- **Used APIs:** Entry iteration, Unix external file attribute symlink detection (`(attr >>> 16) & 0xf000 === 0xa000`), bounded extraction size limits, deterministic entry ordering and fixed DOS timestamps on repack, and PE-appended ZIP slice reading/writing.
- **Rust replacement:** `zip = { default-features = false, features = ["deflate"] }` (`MIT`, pure-Rust `flate2` backend) + `flate2 = { default-features = false, features = ["rust_backend"] }` (`MIT` / `Apache-2.0`). Never enable default `zip` features because `bzip2` pulls `libbz2-rs-sys` (`bzip2-1.0.6`, outside the GPL-3.0 allowlist) and `zstd` pulls `zstd-sys` (which invokes `cc` on Windows).
- **Edge cases:** Reject ZIP64 and split archives in PE-appended mode, strip extra NTFS fields on deterministic repack, and sort entries by UTF-8 path with fixed `2020-01-01 00:00:00` DOS timestamps.
