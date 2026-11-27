# acorn (GDevelop and RPG validation)

- **Call sites:** `src/js/gdevelop/GDevelopCodeProfile.ts:3,88`, `src/js/rpgmv/outputValidation.ts:3,45,76`.
- **Used APIs:** `parse(source, { ecmaVersion: 'latest', sourceType: 'script', allowHashBang: true })` and AST traversal for `CallExpression`/`MemberExpression`/`Literal` string spans.
- **Rust replacement:** `oxc_parser` + `oxc_ast` + `oxc_allocator` + `oxc_span` (`MIT`).
- **Edge cases:** `acorn` reports `node.start` and `node.end` in UTF-16 code units, whereas `oxc_span::Span` uses UTF-8 byte offsets. Build a shared UTF-8 byte to UTF-16 offset lookup table in `gdevelop-rs` (PR-08) so manifest spans match Node identically on Korean, Japanese, and emoji surrogates.
