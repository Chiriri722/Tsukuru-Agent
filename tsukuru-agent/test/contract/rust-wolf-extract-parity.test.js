const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const zlib = require('node:zlib');
const iconv = require('iconv-lite');
const { decode } = require('@msgpack/msgpack');
const { loadRustAddon } = require('../../scripts/load-rust-addon');
const { WolfService } = require('../../.build/app/src/js/wolf/WolfService');
const { createOperationContext } = require('../../.build/app/src/core/context');
const { CapturingLogger, CapturingProgressSink } = require('../../.build/app/src/core/sinks');

const rust = loadRustAddon('engine-napi-rs');
const fixture = fs.readFileSync(path.join(__dirname,
  '../../rust/app-cases/files/rust/record-fixtures/wolf-extracted/Game/data/Map001.mps'));

function sample(version, message, code = 101) {
  const previous = Buffer.from('こんにちは\0');
  const start = fixture.indexOf(previous);
  assert.ok(start > 11);
  const body = Buffer.concat([iconv.encode(message, version === 2 ? 'cp932' : 'utf8'), Buffer.from([0])]);
  const head = Buffer.from(fixture.subarray(0, start));
  head[16] = version === 2 ? 0 : 85;
  head[24] = version === 2 ? 101 : 102;
  head.writeInt32LE(code, start - 10);
  head.writeInt32LE(body.length, start - 4);
  return Buffer.concat([head, body, fixture.subarray(start + previous.length)]);
}

function readWorkspace(dir) {
  const manifest = JSON.parse(fs.readFileSync(path.join(dir, 'manifest.json')));
  delete manifest.createdAt;
  const textDir = path.join(dir, 'Texts');
  return {
    manifest,
    texts: Object.fromEntries(fs.readdirSync(textDir).map(name =>
      [name, fs.readFileSync(path.join(textDir, name), 'utf8')])),
    packed: zlib.inflateSync(fs.readFileSync(path.join(dir, '.extracteddata'))),
  };
}

test('Wolf native extraction matches Node text, manifest and MessagePack and feeds Node apply', async t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'wolf-rust-extract-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const data = path.join(root, 'data');
  fs.mkdirSync(data);
  const service = new WolfService(createOperationContext(new CapturingProgressSink(), new CapturingLogger()));
  const map = path.join(data, '日本語.mps');
  for (const version of [2, 3]) {
    const bytes = sample(version, 'あ\\V[1]\n第二行', 101);
    fs.writeFileSync(map, bytes);
    fs.writeFileSync(path.join(data, 'external.mps'), sample(version, '外部', 122));
    for (const config of [{ force: true }, { force: true, extBuran: true }, { force: true, extPattern: true, extAll: true }]) {
      const node = await service.extract({ folder: data, config });
      const expected = readWorkspace(node.extractDir);
      const native = rust.extractWolf(data, config);
      assert.deepEqual(native, node);
      assert.deepEqual(readWorkspace(native.extractDir), expected);
      assert.deepEqual(fs.readFileSync(map), bytes);
      if (!config.extPattern) {
        const metadata = decode(expected.packed);
        assert.ok(metadata.ext.some(e => e.sourceFile === map));
        assert.deepEqual(Buffer.from(metadata.cache[map]), bytes);
      }
    }
  }
  rust.extractWolf(data, { force: true });
  const textPath = path.join(data, '_Extract/Texts/map.txt');
  fs.writeFileSync(textPath, fs.readFileSync(textPath, 'utf8').replace('第二行', '번역'));
  const copy = path.join(root, 'output');
  fs.cpSync(data, copy, { recursive: true });
  const applied = await service.applyToCopy({ dataDir: data, targetDir: copy });
  assert.equal(applied.appliedEntries, 1);
  assert.ok(fs.readFileSync(path.join(copy, '日本語.mps')).includes(Buffer.from('번역\0')));
});

test('Wolf native headless extraction preserves encrypted-only input and existing workspace', t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'wolf-rust-encrypted-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const game = path.join(root, 'Game');
  fs.mkdirSync(game);
  const encrypted = path.join(game, 'Data.wolf');
  fs.writeFileSync(encrypted, 'opaque');
  const report = rust.extractWolf(game, {});
  assert.equal(report.extractedEntries, 0);
  assert.equal(fs.readFileSync(encrypted, 'utf8'), 'opaque');
  assert.throws(() => rust.extractWolf(game, {}), { code: 'E_EXTRACT_EXISTS' });
});

test('Wolf pattern extraction finds nonstandard events and skips truncated maps', async t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'wolf-rust-pattern-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const data = path.join(root, 'data');
  fs.mkdirSync(data);
  const command = Buffer.from([1, 150, 0, 0, 0, 0, 1, 4, 0, 0, 0, 65, 66, 67, 0, 0]);
  const event = fixture.indexOf(Buffer.from([111, 57, 48, 0, 0]));
  assert.ok(event > 0);
  fs.writeFileSync(path.join(data, 'pattern.mps'), Buffer.concat([fixture.subarray(0, event), command]));
  fs.writeFileSync(path.join(data, 'truncated.mps'), fixture.subarray(0, 30));
  const config = { force: true, extBuran: true, extPattern: true };
  const service = new WolfService(createOperationContext(new CapturingProgressSink(), new CapturingLogger()));
  const node = await service.extract({ folder: data, config });
  assert.equal(node.extractedEntries, 1);
  const expected = readWorkspace(node.extractDir);
  assert.equal(expected.texts['external.txt'], '--- 150-0 ---\nABC');
  const native = rust.extractWolf(data, config);
  assert.deepEqual(readWorkspace(native.extractDir), expected);
});

test('Mixed Wolf map versions use each file header to decode, validate and encode its replacement', t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'wolf-rust-mixed-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const data = path.join(root, 'data');
  fs.mkdirSync(data);
  fs.writeFileSync(path.join(data, 'A-v2.mps'), sample(2, '旧文字'));
  fs.writeFileSync(path.join(data, 'B-v3.mps'), sample(3, '이전 문장'));
  const report = rust.extractWolf(data, {});
  const workspace = readWorkspace(report.extractDir);
  assert.equal(workspace.texts['map.txt'], '--- 101-0 ---\n旧文字\n--- 101-0 ---\n이전 문장');
  assert.deepEqual(workspace.manifest.entries.map(e => e.encoding), ['shift_jis', 'utf8']);
  assert.equal(decode(workspace.packed).meta.ver, 3);
  fs.writeFileSync(path.join(report.extractDir, 'Texts/map.txt'),
    workspace.texts['map.txt'].replace('旧文字', '新しい').replace('이전 문장', '새 문장'));
  const target = path.join(root, 'target');
  fs.cpSync(data, target, { recursive: true });
  assert.deepEqual(JSON.parse(rust.applyWolfToCopy(data, target)), { applied: 2, skipped: [] });
  assert.deepEqual(fs.readFileSync(path.join(target, 'A-v2.mps')), sample(2, '新しい'));
  assert.deepEqual(fs.readFileSync(path.join(target, 'B-v3.mps')), sample(3, '새 문장'));
});
