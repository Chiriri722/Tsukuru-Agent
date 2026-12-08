const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const { loadRustAddon } = require('../../scripts/load-rust-addon.js');
const { GDevelopService } = require('../../.build/app/src/js/gdevelop/GDevelopService.js');
const { applyPatches } = require('../../.build/app/src/cli/patcher.js');

const native = loadRustAddon('engine-napi-rs');
const original = new GDevelopService();

function value(result) {
  const parsed = JSON.parse(result);
  assert.equal(parsed.ok, true, JSON.stringify(parsed.error));
  return parsed.value;
}

function fixture(t) {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-native-gdevelop-'));
  t.after(() => fs.rmSync(temp, { recursive: true, force: true }));
  const root = path.join(temp, 'game');
  const www = path.join(root, 'www');
  fs.mkdirSync(path.join(www, 'gdjs'), { recursive: true });
  fs.writeFileSync(path.join(www, 'gdjs/runtime.js'), '// preserve');
  fs.mkdirSync(path.join(root, 'empty'));
  const data = '\ufeff// generated\n gdjs.projectData = {"sort":{"2":{"type":"TextObject::Text","string":"two"},' +
    '"1":{"type":"BBText::BBText","text":"one"}},"a/b~":[{"type":"TextObject::Text","string":"対話😀\\n한국"}],' +
    '"fraction":1e-7,"large":1.23e20,"rounded":9007199254740993,"z":-0 }; // } preserve\n';
  const code = '// 日本😀\n' +
    'other.setString("Unapproved text");\n' +
    'gdjs.SceneCode.GDDialogueObjects1[i].setString("Code hello");\n' +
    'gdjs.SceneCode.GDTextObjects0[0].setBBText(\'日本😀\');\n';
  fs.writeFileSync(path.join(www, 'data.js'), data);
  fs.writeFileSync(path.join(www, 'code0.js'), code);
  return { root, temp, www, code, data };
}

for (const experimental of [false, true]) {
  test('GDevelop native workspace round-trips Node patches with experimental=' + experimental, t => {
    const { root, temp, www, code, data } = fixture(t);
    const js = original.extract({ projectRoot: root, experimentalGdevelopCodeStrings: experimental });
    const getManifest = () => JSON.parse(fs.readFileSync(js.manifestPath));
    const expected = getManifest();
    const texts = fs.readFileSync(path.join(js.extractDir, 'gdevelop-text.txt'));
    const report = path.join(js.extractDir, 'gdevelop-code-report.json');
    const diagnostics = experimental ? fs.readFileSync(report) : null;
    assert.deepEqual(value(native.gdevelopExtract(root, true, experimental)), js);
    const manifest = getManifest();
    assert.deepEqual({ ...manifest, createdAt: expected.createdAt }, expected);
    assert.deepEqual(fs.readFileSync(path.join(js.extractDir, 'gdevelop-text.txt')), texts);
    if (experimental) assert.deepEqual(fs.readFileSync(report), diagnostics);
    assert.equal(manifest.entries[0].dataPath, '/sort/1/text');
    const edit = experimental ? 'new "text"\n다시😀' : '번역\nnew';
    applyPatches(js.extractDir, 'gdevelop', manifest.entries.map(e =>
      ({ id: e.id, expectedHash: e.hash, text: edit })));
    const out = path.join(temp, 'native');
    const reference = path.join(temp, 'node');
    if (experimental) {
      assert.equal(JSON.parse(native.gdevelopApply(root, out, false, false)).error.code, 'E_EXPERIMENTAL_FEATURE_DISABLED');
      assert.equal(fs.existsSync(out), false);
    }
    const expectedResult = original.applyToCopy({ projectRoot: root, outputRoot: reference, experimentalGdevelopCodeStrings: experimental });
    const result = value(native.gdevelopApply(root, out, false, experimental));
    assert.deepEqual({ ...result, outputRoot: reference }, expectedResult);
    for (const file of ['data.js', 'code0.js', 'gdjs/runtime.js']) {
      assert.deepEqual(fs.readFileSync(path.join(out, 'www', file)), fs.readFileSync(path.join(reference, 'www', file)));
    }
    assert.ok(fs.statSync(path.join(out, 'empty')).isDirectory());
    assert.equal(fs.existsSync(path.join(out, '_Extract')), false);
    assert.deepEqual(value(native.gdevelopVerify(root)), expectedResult.validation);
    assert.equal(fs.readFileSync(path.join(www, 'code0.js'), 'utf8'), code);
    assert.equal(fs.readFileSync(path.join(www, 'data.js'), 'utf8'), data);
    fs.appendFileSync(path.join(www, experimental ? 'code0.js' : 'data.js'), '\n');
    assert.equal(JSON.parse(native.gdevelopApply(root, out, true, experimental)).error.code, 'E_SOURCE_CHANGED');
    assert.deepEqual(fs.readFileSync(path.join(out, 'www/data.js')), fs.readFileSync(path.join(reference, 'www/data.js')));
  });
}

test('diagnostic-only scripts survive healthy translations and legacy mappings abort before publication', t => {
  const { root, temp, www, code } = fixture(t);
  const broken = 'var x = ;';
  const unsupported = 'var escaped = "\\uD800";\ngdjs.SceneCode.GDTextObjects0[i].setString("Old dialogue");';
  fs.writeFileSync(path.join(www, 'code1.js'), unsupported);
  fs.writeFileSync(path.join(www, 'code2.js'), broken);
  fs.writeFileSync(path.join(www, 'code0.js'), '\ufeff' + code);
  const legacy = original.extract({ projectRoot: root, experimentalGdevelopCodeStrings: true });
  const oldReport = JSON.parse(fs.readFileSync(path.join(legacy.extractDir, 'gdevelop-code-report.json')));
  assert.deepEqual(oldReport.parseErrors.map(e => e.file), ['www/code2.js']);
  const oldManifest = JSON.parse(fs.readFileSync(legacy.manifestPath));
  assert.ok(oldManifest.entries.some(e => e.sourceFile === 'www/code1.js'));
  const out = path.join(temp, 'out');
  fs.mkdirSync(out);
  fs.writeFileSync(path.join(out, 'existing'), 'prior');
  const denied = JSON.parse(native.gdevelopApply(root, out, true, true));
  assert.equal(denied.error.code, 'E_MAPPING_CORRUPT');
  assert.equal(denied.error.details.file, 'www/code1.js');
  assert.equal(fs.readFileSync(path.join(out, 'existing'), 'utf8'), 'prior');

  const extracted = value(native.gdevelopExtract(root, true, true));
  const diagnostics = JSON.parse(fs.readFileSync(path.join(extracted.extractDir, 'gdevelop-code-report.json')));
  assert.deepEqual(diagnostics.parseErrors.map(e => e.file), ['www/code1.js', 'www/code2.js']);
  assert.match(diagnostics.parseErrors[0].message, /unpaired UTF-16 surrogate/i);
  const manifest = JSON.parse(fs.readFileSync(extracted.manifestPath));
  assert.equal(manifest.entries.some(e => ['www/code1.js', 'www/code2.js'].includes(e.sourceFile)), false);
  applyPatches(extracted.extractDir, 'gdevelop', manifest.entries.map(e =>
    ({ id: e.id, expectedHash: e.hash, text: '번역😀' })));
  const result = value(native.gdevelopApply(root, out, true, true));
  assert.deepEqual(result.approvedCodeFiles, ['www/code0.js']);
  assert.deepEqual(value(native.gdevelopVerify(root)), result.validation);
  assert.equal(fs.readFileSync(path.join(out, 'www/code1.js'), 'utf8'), unsupported);
  assert.equal(fs.readFileSync(path.join(out, 'www/code2.js'), 'utf8'), broken);
  const output = fs.readFileSync(path.join(out, 'www/code0.js'), 'utf8');
  assert.ok(output.startsWith('\ufeff// 日本😀'));
  assert.match(output, /번역😀/);
  assert.match(fs.readFileSync(path.join(out, 'www/data.js'), 'utf8'), /번역😀/);
  assert.equal(fs.readFileSync(path.join(www, 'code0.js'), 'utf8'), '\ufeff' + code);
});
