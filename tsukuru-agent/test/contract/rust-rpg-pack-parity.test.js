const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const { buildRustAddon } = require('../../scripts/load-rust-addon');

test('large compact MV packs can be patched and reconnected by either engine', t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-rpg-cross-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const project = path.join(root, 'game');
  const data = path.join(project, 'www', 'data');
  fs.mkdirSync(data, { recursive: true });
  fs.mkdirSync(path.join(project, 'www', 'js'));
  fs.writeFileSync(path.join(project, 'package.json'), '{"main":"www/index.html"}');
  fs.writeFileSync(path.join(project, 'www/index.html'), '<html></html>');
  fs.writeFileSync(path.join(project, 'www/js/rpg_core.js'), '// synthetic runtime');
  const actors = [null, ...Array.from({ length: 1000 }, (_, i) => ({
    id: i + 1, name: '英雄 ' + i, profile: 'Original dialogue ' + i + ' 🎮',
  }))];
  fs.writeFileSync(path.join(data, 'Actors.json'), JSON.stringify(actors));
  fs.writeFileSync(path.join(data, 'System.json'), '{"gameTitle":"Test","encryptionKey":""}');

  const cli = require.resolve('../../.build/app/src/cli/main.js');
  const hook = require.resolve('../../scripts/verify-native-rpg-replay');
  const addon = buildRustAddon('engine-napi-rs');
  const preload = path.join(root, 'native.cjs');
  fs.writeFileSync(preload,
    `require(${JSON.stringify(hook)}).installEngine(require(${JSON.stringify(addon)}), () => {});\n`);
  function invoke(runtime, operation, projectPath, extra = {}) {
    const request = { schemaVersion: 2, operation, projectPath, format: 'auto', profile: 'standard',
      options: {}, patches: [], ...extra };
    const args = [...(runtime === 'rust' ? ['--require', preload] : []), cli, 'run', '--request', '-'];
    const result = spawnSync(process.execPath, args, {
      input: JSON.stringify(request), encoding: 'utf8', windowsHide: true, timeout: 90000,
    });
    assert.equal(result.status, 0, result.stdout || result.stderr || String(result.error));
    const report = JSON.parse(result.stdout);
    assert.equal(report.ok, true, JSON.stringify(report.error));
    return report;
  }

  const packs = {};
  for (const engine of ['node', 'rust']) {
    packs[engine] = path.join(root, engine + '-pack');
    invoke(engine, 'extract', project, { outputPath: packs[engine], options: { translationPack: true } });
  }
  for (const file of ['.extracteddata', '.tsukuru-rpg-pack.json', 'Backup/Actors.json', 'Extract/Actors.txt']) {
    assert.deepEqual(fs.readFileSync(path.join(packs.node, file)), fs.readFileSync(path.join(packs.rust, file)), file);
  }
  for (const [engine, pack] of [['rust', packs.node], ['node', packs.rust]]) {
    const manifest = JSON.parse(fs.readFileSync(path.join(pack, 'Extract/manifest.json')));
    const entry = manifest.entries.find(row => row.id === 'Actors.json#1.name');
    assert.ok(entry);
    invoke(engine, 'patch', pack, { patches: [{ id: entry.id, expectedHash: entry.hash, text: '용사' }] });
    const output = path.join(root, engine + '-output');
    invoke(engine, 'apply', pack, { outputPath: output, options: { containerSourcePath: project } });
    const saved = JSON.parse(fs.readFileSync(path.join(output, 'www/data/Actors.json')));
    assert.equal(saved[1].name, '용사');
    assert.deepEqual(saved.slice(2), actors.slice(2));
    assert.deepEqual(JSON.parse(fs.readFileSync(path.join(data, 'Actors.json'))), actors);
  }
});
