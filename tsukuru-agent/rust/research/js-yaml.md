# js-yaml (D19)

- **Call sites:** `src/js/rpgmv/fileCrypto.ts:16` (`yaml.load`), `src/js/rpgmv/RpgMakerService.ts:307,412` (`yaml.dump`, `yaml.load`).
- **Rust replacement:** `serde_yaml_ng` (`MIT`) or `saphyr` (`MIT` OR `Apache-2.0`).
- **Edge cases:** `rust-anything` flags `js-yaml` as partial fit because comment/layout-preserving YAML rewrites differ. In `Tsukuru Agent`, `useYaml` serializes freshly parsed RPG Maker JSON objects via `yaml.dump(data)` and reads them back via `yaml.load`, without requiring comment preservation. Record golden `yaml.dump`/`yaml.load` edge cases (multiline strings, nulls, special keys) in PR-09.
