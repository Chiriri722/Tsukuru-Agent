# fast-csv (D14)

- **Call sites:** `src/js/rpgmv/extract.ts:3,156,186` (`parseFile`, `writeToPath` for `ExternMessage.csv`).
- **Rust replacement:** `csv` (`MIT` OR `Unlicense`).
- **Edge cases:** Match `test/integration/rpg-translation-validation.test.js` coverage for whitespace before quoted fields (`trim(csv::Trim::None)` vs exact `fast-csv` quoting semantics) and record differential test cases in PR-09.
