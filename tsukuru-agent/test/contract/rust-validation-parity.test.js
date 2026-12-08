const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { loadRustAddon } = require('../../scripts/load-rust-addon.js');
const { calculateVerificationScore } = require('../../.build/app/src/core/validation/scoring.js');
const { matchesProtectedPath } = require('../../.build/app/src/core/validation/protectedPaths.js');
const { snapshotDirectory, diffFileMaps } = require('../../.build/app/src/core/validation/fileMap.js');
const { finalizeValidationReport, issueRegistry } = require('../../.build/app/src/core/validation/reportPolicy.js');

const rust = loadRustAddon('engine-napi-rs');

test('native verification matches rounded components, weighted score and critical overrides', () => {
  for (let i = 0; i < 1000; i++) {
    const input = {
      extractionCoverage: i % 121 - 10,
      mappingIntegrity: i % 11 + 89.5,
      reinsertionValidity: (i * 7) % 101,
      protectedScriptIntegrity: (i * 3) % 101,
      containerIntegrity: i % 101,
      critical: i % 3 === 0 ? ['mapping'] : [],
    };
    assert.deepEqual(JSON.parse(rust.verificationScore(JSON.stringify(input))), calculateVerificationScore(input));
  }
});

test('native issue priorities and locale ordering match the structural report', () => {
  const issues = [...Object.keys(issueRegistry), 'CUSTOM'].flatMap(code =>
    ['가.ks', 'a.ks', 'A.ks', 'ä.ks', 'あ.ks', 'e\u0301.ks', 'é.ks', null].map((file, i) =>
      ({ code, file, severity: 'warning', entryId: i % 2 ? '항목' : '', message: 'message', line: i % 2 })));
  const report = { profile: 'wolf', ok: false, issues };
  assert.deepEqual(JSON.parse(rust.finalizeReport(JSON.stringify(report))), finalizeValidationReport(report));
});

test('native snapshots, mutable text and protected path accounting match Node', t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-rs-filemap-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const names = ['data/text.ks', 'www/js/rmmz_core.js', 'Extensions/a.JS', 'code.js',
    'code0011.js', 'code１２.js', 'preload.TEST.js', 'package.json', 'x.json', '日本語.txt',
    'gdjs/한글/x.js', 'main.js\n', 'Kode1.js', 'Backup/excluded.js'];
  for (const name of names) {
    for (const profiles of [[], ['electron-rpg'], ['gdevelop'], ['gdevelop', 'electron-rpg']]) {
      const winPath = name.replaceAll('/', '\\');
      assert.equal(rust.protectedPath(winPath, profiles), matchesProtectedPath(winPath, profiles));
    }
    if (name.includes('\n')) continue;
    fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
    fs.writeFileSync(path.join(root, name), name);
  }
  const before = snapshotDirectory(root);
  assert.deepEqual(JSON.parse(rust.snapshotDirectory(root, before.length)), before);
  assert.throws(() => rust.snapshotDirectory(root, before.length - 1), /스냅샷 파일 수 제한/);
  fs.writeFileSync(path.join(root, 'code.js'), 'changed');
  fs.unlinkSync(path.join(root, 'x.json'));
  fs.writeFileSync(path.join(root, 'new.yaml'), 'yaml');
  const after = snapshotDirectory(root);
  for (const approved of [[], ['code.js']]) {
    assert.deepEqual(JSON.parse(rust.diffFileMaps(JSON.stringify(before), JSON.stringify(after), approved)),
      diffFileMaps(before, after, new Set(approved)));
  }
});
