const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const iconv = require('iconv-lite');
const { createHash } = require('node:crypto');
const { applyPatches } = require('../../.build/app/src/cli/patcher.js');
const { loadRustAddon } = require('../../scripts/load-rust-addon.js');
const { TyranoService } = require('../../.build/app/src/js/tyrano/TyranoService.js');
const { inspectTyranoProject } = require('../../.build/app/src/core/validator.js');

const rust = loadRustAddon('engine-napi-rs');
const node = new TyranoService();

function value(result) {
  const parsed = JSON.parse(result);
  assert.equal(parsed.ok, true, JSON.stringify(parsed.error));
  return parsed.value;
}

function fixture(t) {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-native-tyrano-'));
  t.after(() => fs.rmSync(temp, { recursive: true, force: true }));
  const root = path.join(temp, 'game');
  fs.mkdirSync(path.join(root, 'data/scenario'), { recursive: true });
  return { root, temp };
}

test('native Tyrano extraction, translated output and dry-run validation match the Node engine', t => {
  const { root, temp } = fixture(t);
  const scenario = path.join(root, 'data/scenario');
  const utf8 = '\ufeff*start\r\n; comment\r\n 日本😀 [ruby text="]"]　おはよう[p]\r\n[iscript]\r\nanything["]"]\r\n[endscript]\r\n';
  fs.writeFileSync(path.join(scenario, 'first.ks'), utf8);
  fs.writeFileSync(path.join(scenario, 'second.ks'), iconv.encode('おはよう[r]\n', 'shift_jis'));
  fs.mkdirSync(path.join(scenario, 'nested'));
  fs.writeFileSync(path.join(scenario, 'nested/.KS'), 'Nested text');
  fs.writeFileSync(path.join(root, 'Config.tjs'), '/*[*/ f("]");');
  fs.mkdirSync(path.join(root, 'empty'));
  const original = node.extract({ projectRoot: root });
  function manifest() {
    return JSON.parse(fs.readFileSync(original.manifestPath, 'utf8'));
  }
  const expected = manifest();
  const extracted = value(rust.tyranoExtract(root, true));
  assert.deepEqual(extracted, original);
  const actual = manifest();
  assert.deepEqual({ ...actual, createdAt: expected.createdAt }, expected);
  const entry = actual.entries[0];
  assert.deepEqual(applyPatches(extracted.extractDir, 'tyrano', [
    { id: entry.id, expectedHash: entry.hash, text: '한국어😀' },
  ]), { patched: 1, files: 1 });
  const expectedOut = path.join(temp, 'js');
  const nativeOut = path.join(temp, 'rust');
  const js = node.applyToCopy({ projectRoot: root, outputRoot: expectedOut });
  const rs = value(rust.tyranoApply(root, nativeOut, false));
  assert.deepEqual({ ...rs, outputRoot: expectedOut }, js);
  for (const rel of ['data/scenario/first.ks', 'data/scenario/second.ks', 'data/scenario/nested/.KS', 'Config.tjs']) {
    assert.deepEqual(fs.readFileSync(path.join(nativeOut, rel)), fs.readFileSync(path.join(expectedOut, rel)));
  }
  assert.ok(fs.statSync(path.join(nativeOut, 'empty')).isDirectory());
  assert.equal(fs.existsSync(path.join(nativeOut, 'data/_Extract')), false);
  assert.deepEqual(value(rust.tyranoVerify(root)), node.verifyWorkspace(root));
  assert.equal(fs.readFileSync(path.join(scenario, 'first.ks'), 'utf8'), utf8);
  fs.appendFileSync(path.join(scenario, 'first.ks'), 'new');
  assert.equal(JSON.parse(rust.tyranoApply(root, nativeOut, true)).error.code, 'E_SOURCE_CHANGED');
  assert.equal(fs.readFileSync(path.join(scenario, 'first.ks'), 'utf8'), utf8 + 'new');
  assert.deepEqual(fs.readFileSync(path.join(nativeOut, 'data/scenario/first.ks')),
    fs.readFileSync(path.join(expectedOut, 'data/scenario/first.ks')));
});

test('native Tyrano reports KS and TJS diagnostics at matching UTF-16 offsets', t => {
  const { root } = fixture(t);
  fs.writeFileSync(path.join(root, 'data/scenario/bad.ks'), '😀[macro]\n[if x="]"]\n [endmacro]\n日本[unclosed');
  fs.writeFileSync(path.join(root, 'Config.tjs'), '😀] "{\n( /*xx');
  fs.writeFileSync(path.join(root, 'data/scenario/unknown.ks'), Buffer.from([0x81]));
  assert.deepEqual(value(rust.tyranoInspect(root)), inspectTyranoProject(root));
});

test('native Tyrano rejects unrepresentable replacements without publishing a partial output', t => {
  const { root, temp } = fixture(t);
  const file = path.join(root, 'data/scenario/sjis.ks');
  const bytes = iconv.encode('日本語', 'shift_jis');
  fs.writeFileSync(file, bytes);
  const report = value(rust.tyranoExtract(root, false));
  const manifest = JSON.parse(fs.readFileSync(report.manifestPath));
  const entry = manifest.entries[0];
  applyPatches(report.extractDir, 'tyrano', [{ id: entry.id, expectedHash: entry.hash, text: '한글' }]);
  const output = path.join(temp, 'output');
  assert.equal(JSON.parse(rust.tyranoApply(root, output, false)).error.code, 'E_ENCODING_UNREPRESENTABLE');
  assert.equal(fs.existsSync(output), false);
  assert.deepEqual(fs.readFileSync(file), bytes);
});

test('native Tyrano preserves independent line endings and CP932 extension bytes', t => {
  const { root, temp } = fixture(t);
  const file = path.join(root, 'data/scenario/mixed.ks');
  const cp932 = path.join(root, 'data/scenario/cp932.ks');
  const original = '一行目\n二行目\r\n三行目\n';
  const canonicalPairs = [];
  for (let lead = 0x81; lead <= 0xfc; lead++) {
    if (lead > 0x9f && lead < 0xe0) continue;
    for (let trail = 0x40; trail <= 0xfc; trail++) {
      const pair = Buffer.from([lead, trail]);
      const decoded = iconv.decode(pair, 'shift_jis');
      if (decoded.length === 1 && iconv.encode(decoded, 'shift_jis').equals(pair)) canonicalPairs.push(pair);
    }
  }
  const extension = Buffer.concat([Buffer.from('A'), ...canonicalPairs, Buffer.from([0x80, 0xa6, 13, 10])]);
  fs.writeFileSync(file, original);
  fs.writeFileSync(cp932, extension);
  const extracted = value(rust.tyranoExtract(root, false));
  const manifest = JSON.parse(fs.readFileSync(extracted.manifestPath));
  assert.equal(fs.readFileSync(path.join(extracted.extractDir, 'scenario/cp932.ks.txt'), 'utf8'),
    iconv.decode(extension, 'shift_jis').trimEnd());
  const entry = manifest.entries.find(e => e.sourceFile.endsWith('/mixed.ks') && e.tyrano.line === 2);
  applyPatches(extracted.extractDir, 'tyrano', [{ id: entry.id, expectedHash: entry.hash, text: '第三行' }]);
  const output = path.join(temp, 'output');
  value(rust.tyranoApply(root, output, false));
  assert.equal(fs.readFileSync(path.join(output, 'data/scenario/mixed.ks'), 'utf8'), original.replace('三行目', '第三行'));
  assert.deepEqual(fs.readFileSync(path.join(output, 'data/scenario/cp932.ks')), extension);
  assert.equal(fs.readFileSync(file, 'utf8'), original);
  assert.deepEqual(value(rust.tyranoInspect(root)), inspectTyranoProject(root));
});

test('native Tyrano accepts only dialogue coordinates and linked workspaces cannot publish', t => {
  const { root, temp } = fixture(t);
  const script = 'Hello\n[iscript]\nscript\n[endscript]\n';
  const scenario = path.join(root, 'data/scenario/script.ks');
  const config = path.join(root, 'Config.tjs');
  const output = path.join(temp, 'output');
  fs.writeFileSync(scenario, script);
  fs.writeFileSync(config, 'config');
  const extracted = value(rust.tyranoExtract(root, false));
  const original = fs.readFileSync(extracted.manifestPath, 'utf8');
  const manifest = JSON.parse(original);
  const entry = manifest.entries[0];
  entry.tyrano = { line: 2, start: 0, end: 6, sourceHash: createHash('sha256').update('script').digest('hex') };
  fs.writeFileSync(extracted.manifestPath, JSON.stringify(manifest));
  assert.equal(JSON.parse(rust.tyranoApply(root, output, false)).error.code, 'E_MAPPING_CORRUPT');
  entry.sourceFile = 'Config.tjs';
  fs.writeFileSync(extracted.manifestPath, JSON.stringify(manifest));
  assert.equal(JSON.parse(rust.tyranoApply(root, output, false)).error.code, 'E_MAPPING_CORRUPT');
  assert.equal(fs.existsSync(output), false);
  assert.equal(fs.readFileSync(scenario, 'utf8'), script);
  assert.equal(fs.readFileSync(config, 'utf8'), 'config');
  fs.writeFileSync(extracted.manifestPath, original);
  const outside = path.join(temp, 'outside');
  fs.mkdirSync(outside);
  const link = path.join(root, 'linked-assets');
  try {
    fs.symlinkSync(outside, link, process.platform === 'win32' ? 'junction' : 'dir');
  } catch (error) {
    if (error.code === 'EPERM' || error.code === 'EACCES') { t.diagnostic('directory link creation unavailable'); return; }
    throw error;
  }
  assert.deepEqual(value(rust.tyranoInspect(root)), inspectTyranoProject(root));
  assert.equal(JSON.parse(rust.tyranoApply(root, output, false)).error.code, 'E_VERIFY_FAILED');
  assert.equal(fs.existsSync(output), false);
});
