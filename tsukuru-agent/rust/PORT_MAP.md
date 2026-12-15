# Port map: tsukuru-agent

0 of 30 units have a Rust port.

## Ports

None yet: `rust-anything bridge` starts one.

## Whole app

| Glue | Runs |
| --- | --- |
| `rust/app/src/units/cli_ops.rs` | Rust, handing some cases to the original |

## Not ported yet

In the order `analyze` suggests.

| Unit | Status | Lines | Exports | Readiness |
| --- | --- | ---: | ---: | ---: |
| `src/js/wolf/parser/` | ready | 586 | 4 | 75 |
| `src/utils.ts` | ready | 45 | 1 | 98 |
| `src/js/wolf/extract/` | ready | 245 | 4 | 61 |
| `src/js/libs/` | ready | 244 | 5 | 52 |
| `src/cli/operations/verify/` | ready | 569 | 8 | 64 |
| `src/core/validation/` | ready | 258 | 5 | 61 |
| `src/core/contracts/` | ready | 366 | 4 | 55 |
| `src/lib/enlang/` | ready | 13 | 0 | 100 |
| `main_update.ts` | ready | 59 | 0 | 100 |
| `src/html/config/` | ready | 85 | 0 | 90 |
| `src/html/simple/` | ready | 36 | 0 | 100 |
| `src/js/wolf/` | caution | 143 | 1 | 87 |
| `src/js/wolf/apply/` | caution | 184 | 1 | 86 |
| `src/electron/handlers/` | caution | 101 | 4 | 82 |
| `src/html/wolf/` | ready | 373 | 0 | 76 |
| `src/lib/sweetalert2/` | caution | 1 | 0 | 41 |
| `src/js/tyrano/` | caution | 372 | 1 | 50 |
| `main.ts` | caution | 396 | 1 | 65 |
| `src/html/main/` | ready | 728 | 0 | 60 |
| `src/core/validation/engines/` | caution | 787 | 3 | 38 |
| `src/core/container/adapters/` | caution | 705 | 1 | 30 |
| `src/js/gdevelop/` | caution | 814 | 5 | 27 |
| `scripts/` | blocked | 3521 | 71 | 0 |
| `src/cli/operations/` | caution | 1591 | 8 | 19 |
| `src/core/container/` | caution | 827 | 30 | 15 |
| `src/cli/` | caution | 1189 | 25 | 6 |
| `src/electron/legacy/` | caution | 1315 | 9 | 0 |
| `src/js/rpgmv/` | caution | 2481 | 33 | 0 |
| `src/core/` | caution | 3128 | 85 | 0 |
| `src/electron/` | caution | 1166 | 21 | 1 |

1 of these units has no port on purpose (1 blocked, 0 kept in the original), so 29 units are left to port:

- `scripts/`: blocked, Uses dynamic code (eval, code built at runtime or computed imports)

Regenerate with `rust-anything map --write`. Commit this file: when the original changes upstream, the next map marks every port whose recording it outdated.
