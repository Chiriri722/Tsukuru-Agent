const assert = require('node:assert/strict');
const test = require('node:test');
const { createHash } = require('node:crypto');
const node = require('../../.build/app/src/js/gdevelop/GDevelopCodeProfile');
const { loadRustAddon } = require('../../scripts/load-rust-addon');
const rust = loadRustAddon('engine-napi-rs');

test('generated text AST decisions, candidate order and UTF-16 spans match Acorn', () => {
  const receiver = 'gdjs.場面.GDDialogueObjects1[i]';
  for (const source of [
    '"use strict"; const x = { "hello key": "두 단어" };',
    '#!/usr/bin/node\n// 🎮\n' + receiver + '.setString("日\\u672c語😀");',
    receiver + '.setBBText(("山の🌿"));' + receiver + '.setString("https://example.com/a");',
    'const head = "😀"; object[GDTextObjects2][i].setString("B B", "C C");',
    receiver + '?.setString?.("🧀 두 단어");',
    '({["prefix name"]: a = "fallback text"} = obj);',
    'import("asset.json");' + receiver + '.setString(" \uFEFF ");',
    'globalThis.untrusted() || ' + receiver + '.setString("Shown text");',
    'const tpl = `nested ${p("word word")}`; other.setString("wrong context");',
    receiver + '["setString"]("Not approved");' + receiver + '.setString("A"+"B");',
    receiver + '.setString("\\x48i\\n\\"quoted\\"");' + receiver + '.setBBText("BB");',
  ]) {
    assert.deepEqual(rust.analyzeGDevelopCodeSource(source, 'code0.js'), node.analyzeGDevelopCodeSource(source, 'code0.js'), source);
  }
});

test('translated literals preserve quote style, outer bytes, newlines and surrogate spans', () => {
  const file = 'code.js';
  const source = '/* 😀 */ o.GDOneObjects1[i].setString("日本 文"); o.GDTwoObjects2[i].setBBText(\'둘째 줄\');';
  const replacements = node.analyzeGDevelopCodeSource(source, file).safeCandidates.map(candidate => ({
    ...candidate, replacement: '따옴표\'"\\\n\t\u2028🧀', sourceHash: createHash('sha256').update(candidate.value).digest('hex'),
  }));
  assert.equal(rust.rewriteGDevelopCodeSource(source, replacements), node.rewriteGDevelopCodeSource(source, replacements));
  assert.throws(() => rust.rewriteGDevelopCodeSource(source, [replacements[0], replacements[0]]), /범위/);
  assert.throws(() => rust.rewriteGDevelopCodeSource(source, [{...replacements[0], sourceHash:'0'.repeat(64)}]), /해시/);
});

test('an unpaired surrogate blocks its entire file and other files remain editable', t => {
  const fs = require('node:fs');
  const path = require('node:path');
  const os = require('node:os');
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'gdevelop-surrogate-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const healthy = 'o.GDTextObjects1[i].setString("正常 😀");';
  const project = 'code0.js';
  for (const protectedDir of ['GDJS', 'extensions']) {
    fs.mkdirSync(path.join(root, protectedDir));
    fs.writeFileSync(path.join(root, protectedDir, 'code2.js'), healthy);
  }
  fs.writeFileSync(path.join(root, 'code1.js'), '// \\uDEAD\n' + healthy);
  for (const invalid of ['"\\uD800";', 'const unrelated = "\\uDC00";', 'const tpl = `prefix \\uDBFF`;', 'const t = `a${x}b\\u{DD12}`;']) {
    const source = healthy + '\n' + invalid;
    fs.writeFileSync(path.join(root, project), source);
    const report = rust.analyzeGDevelopCodeProject(root);
    assert.deepEqual(report.safeCandidates.map(c => c.file), ['code1.js']);
    assert.equal(report.parseErrors.length, 1);
    assert.equal(report.parseErrors[0].file, project);
    assert.match(report.parseErrors[0].message, /[Uu]npaired UTF-16 surrogate.*code0\.js.*\(2:\d+\)/);
    const candidate = node.analyzeGDevelopCodeSource(source, project).safeCandidates[0];
    const replacement = { ...candidate, replacement: '말풍선', sourceHash: createHash('sha256').update(candidate.value).digest('hex') };
    assert.throws(() => rust.rewriteGDevelopCodeSource(source, [replacement]), /[Uu]npaired UTF-16 surrogate/);
  }
  const paired = '"\\uD83D\\uDE00"; /* \\uDEAD */ ' + healthy;
  assert.deepEqual(rust.analyzeGDevelopCodeSource(paired, project), node.analyzeGDevelopCodeSource(paired, project));
});

test('invalid script, regex and lexical trivia remain ineligible for edits', () => {
  for (const source of ['return "abc"', 'let x = ;', '/* missing end', '"string missing end',
    'const a =', 'a\u0085b', 'a+\u0085b', 'class A {', 'import.meta.url', 'export const x=0']) {
    let expected;
    try { node.analyzeGDevelopCodeSource(source, 'code.js'); } catch (e) { expected = e.message; }
    assert.ok(expected);
    assert.throws(() => rust.analyzeGDevelopCodeSource(source, 'code.js'),
      error => error instanceof SyntaxError && error.message === expected, source);
  }
});
