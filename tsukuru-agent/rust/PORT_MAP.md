# Port map: tsukuru-agent

## Stage 11 ownership

| Scope | Runtime and boundary |
| --- | --- |
| CLI entry point and commands | `app/src/main.rs` dispatches directly to `cli-ops-rs` for extract, patch, verify, apply and recover. |
| Engine and policy code | `core-policy-rs`, `core-runtime-rs`, `container-rs`, `rpgmv-rs`, `wolf-rs`, `tyrano-validation-rs` and `gdevelop-rs` link into the native executable. |
| GUI only, intentionally retained | `main.ts`, `main_update.ts`, `src/electron/**`, `src/html/**` and `exfiles/**` belong to Electron. The private `app/src/gui.rs` worker accepts bounded JSON over stdin and reports progress on stderr. |
| Verification and tooling | The TypeScript CLI, `engine-napi-rs`, replay fixtures and `scripts/**` support development, packaging and compatibility checks. The CLI ZIP excludes them. |

The table below is the `rust-anything map` discovery snapshot. Its counter tracks generated
function bridges only. Direct Rust crates and retained GUI code are accounted for above.
Regenerating the snapshot requires keeping this ownership section. The automatic
`app lift` gate remains unresolved. See [HANDOFF.md](HANDOFF.md) for the local checks.

## Bridge inventory

0 of 31 discovery units have a generated function bridge.

### Discovered TypeScript and JavaScript units

In the order `analyze` suggests.

| Unit | Status | Lines | Exports | Readiness |
| --- | --- | ---: | ---: | ---: |
| `src/js/wolf/parser/` | ready | 586 | 4 | 75 |
| `src/utils.ts` | ready | 45 | 1 | 97 |
| `src/js/wolf/extract/` | ready | 245 | 5 | 60 |
| `src/js/libs/` | ready | 244 | 5 | 52 |
| `src/cli/operations/verify/` | ready | 569 | 8 | 64 |
| `src/core/validation/` | ready | 258 | 5 | 61 |
| `src/core/contracts/` | ready | 366 | 4 | 55 |
| `src/lib/enlang/` | ready | 13 | 0 | 100 |
| `main_update.ts` | ready | 59 | 0 | 100 |
| `src/html/config/` | ready | 85 | 0 | 90 |
| `src/html/simple/` | ready | 74 | 0 | 95 |
| `src/js/wolf/` | caution | 143 | 1 | 88 |
| `src/js/wolf/apply/` | caution | 184 | 1 | 86 |
| `src/html/` | ready | 26 | 0 | 100 |
| `src/electron/handlers/` | caution | 101 | 4 | 82 |
| `src/html/wolf/` | ready | 340 | 0 | 79 |
| `src/lib/sweetalert2/` | caution | 1 | 0 | 41 |
| `src/js/tyrano/` | caution | 372 | 1 | 50 |
| `main.ts` | caution | 400 | 1 | 65 |
| `src/html/main/` | ready | 695 | 0 | 62 |
| `src/core/validation/engines/` | caution | 787 | 3 | 38 |
| `src/core/container/adapters/` | caution | 705 | 1 | 30 |
| `src/js/gdevelop/` | caution | 814 | 5 | 27 |
| `scripts/` | blocked | 3831 | 82 | 0 |
| `src/cli/operations/` | caution | 1591 | 8 | 19 |
| `src/core/container/` | caution | 827 | 30 | 15 |
| `src/cli/` | caution | 1189 | 25 | 6 |
| `src/electron/legacy/` | caution | 1319 | 10 | 0 |
| `src/js/rpgmv/` | caution | 2481 | 33 | 0 |
| `src/core/` | caution | 3128 | 85 | 0 |
| `src/electron/` | caution | 1477 | 27 | 0 |

The analyzer excludes this source group from generated bridges.

- `scripts/`: blocked, Uses dynamic code (eval, code built at runtime or computed imports)

Use `rust-anything map . --check` for bridge drift and the packaged executable replay for application behavior.
