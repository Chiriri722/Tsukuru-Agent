const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const zlib = require('node:zlib');
const iconv = require('iconv-lite');
const { encode } = require('@msgpack/msgpack');
const { loadRustAddon } = require('../../scripts/load-rust-addon.js');
const { inspectWolfBinaryMappings } = require('../../.build/app/src/core/validator.js');
const { createOperationContext, withOperationContext } = require('../../.build/app/src/core/context.js');
const { CapturingProgressSink, CapturingLogger } = require('../../.build/app/src/core/sinks.js');
const { wolfAppyier } = require('../../.build/app/src/js/wolf/apply/applyWolf.js');

const native = loadRustAddon('engine-napi-rs');

function workspace(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'wolf-rust-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return root;
}

function prefixed(bytes) {
  const prefix = Buffer.alloc(4);
  prefix.writeUInt32LE(bytes.length);
  return Buffer.concat([prefix, bytes]);
}

function hash(text) {
  return crypto.createHash('sha256').update(text).digest('hex');
}

test('wolf-rs inspects UTF-8 and CP932 mappings, hashes, offsets and ordered diagnostics like Node', (t) => {
  const root = workspace(t);
  const sourceFile = 'Map001.mps';
  const samples = [
    ['utf8', Buffer.from('こんにちは\\n\0')],
    ['shift_jis', iconv.encode('表\\字\0', 'shift_jis')],
    ['shift_jis', Buffer.from([0x81, 0xad, 0xff, 0xfe, 0])],
    ['unknown', Buffer.from([0xff, 0])],
  ];
  fs.writeFileSync(path.join(root, sourceFile), Buffer.concat(samples.map(([, bytes]) => prefixed(bytes))));
  let offset = 0;
  const entries = samples.map(([encoding, bytes], index) => {
    const payload = bytes.subarray(0, -1);
    const decoded = encoding === 'shift_jis' ? iconv.decode(payload, encoding) : payload.toString('utf8');
    const wolf = { pos1: offset, pos2: offset + 4, pos3: offset + 4 + bytes.length, len: bytes.length };
    offset = wolf.pos3;
    return { id: 'item' + index, sourceFile, encoding, nullTerminated: true,
      hash: hash(decoded.replaceAll('\\', '\\\\')).toUpperCase(), wolf };
  });
  const good = { entries };
  const inspect = (manifest) => JSON.parse(native.inspectWolfBinaryMappings(root, JSON.stringify(manifest)));
  assert.deepEqual(inspect(good), inspectWolfBinaryMappings(root, good));
  assert.equal(inspect(good).validEntries, entries.length);
  for (const manifest of [null, {}, { entries: [...entries, null,
    { ...entries[0], id: 'outside', sourceFile: '../missing.mps' },
    { ...entries[0], id: 'offset', wolf: { ...entries[0].wolf, pos3: offset + 1 } },
    { ...entries[0], id: 'prefix', wolf: { ...entries[0].wolf, pos3: 5, len: 1 } },
  ] }]) {
    assert.deepEqual(inspect(manifest), inspectWolfBinaryMappings(root, manifest));
  }
});

function applyFixture(root, fields = ['日\0', 'long unchanged bytes\0', 'tail'].map(text => Buffer.from(text))) {
  const data = path.join(root, 'data');
  const extract = path.join(data, '_Extract');
  fs.mkdirSync(path.join(extract, 'Texts'), { recursive: true });
  const source = path.join(data, 'Map001.mps');
  const bytes = Buffer.concat(fields.map(prefixed));
  const metadata = { ext: [], cache: { [source]: bytes }, meta: { ver: 3 } };
  let pos1 = 0;
  for (const [i, str] of fields.entries()) {
    const pos2 = pos1 + 4, pos3 = pos2 + str.length;
    metadata.ext.push({ sourceFile: source, extractFile: 'map', endsWithNull: i < 2,
      codeStr: '101', textLineNumber: [i], str: { pos1, pos2, pos3, str, len: str.length } });
    pos1 = pos3;
  }
  const save = () => fs.writeFileSync(path.join(extract, '.extracteddata'), zlib.deflateSync(encode(metadata)));
  save();
  fs.writeFileSync(source, bytes);
  fs.writeFileSync(path.join(extract, 'Texts/map.txt'), '한국어😀\\\\n\n短\n끝');
  const copies = ['node', 'rust'].map(name => {
    const dir = path.join(root, name);
    fs.mkdirSync(dir);
    fs.copyFileSync(source, path.join(dir, 'Map001.mps'));
    return dir;
  });
  return { data, extract, source, bytes, metadata, save, copies };
}

test('wolf-rs applies Node metadata to copies with adjacent growth, shrink, escaped slash and optional terminators', async (t) => {
  const { data, source, bytes, copies: [jsDir, rsDir] } = applyFixture(workspace(t));
  const context = createOperationContext(new CapturingProgressSink(), new CapturingLogger());
  const js = await withOperationContext(context, () => wolfAppyier({ from: data, to: jsDir }));
  const rs = JSON.parse(native.applyWolfToCopy(data, rsDir));
  assert.deepEqual(rs, js);
  assert.equal(rs.applied, 3);
  assert.deepEqual(fs.readFileSync(path.join(rsDir, 'Map001.mps')), fs.readFileSync(path.join(jsDir, 'Map001.mps')));
  assert.deepEqual(fs.readFileSync(source), bytes);
});

test('Wolf v2 copy-only edits preserve CP932, untouched vendor bytes and reject unrepresentable text atomically', (t) => {
  const alias = Buffer.from([0xee, 0xef, 0]); // a second CP932 encoding of U+2170
  const fields = [iconv.encode('こんにちは\0', 'shift_jis'), alias, Buffer.from('ascii')];
  const { source, bytes, data, extract, copies: [badOutput, goodOutput], metadata, save } =
    applyFixture(workspace(t), fields);
  metadata.meta.ver = 2;
  save();
  const textPath = path.join(extract, 'Texts/map.txt');
  const lines = ['東京', iconv.decode(alias.subarray(0, -1), 'shift_jis'), '普通'];
  assert.notDeepEqual(iconv.encode(lines[1] + '\0', 'shift_jis'), alias);
  fs.writeFileSync(textPath, lines.join('\n'));
  assert.deepEqual(JSON.parse(native.applyWolfToCopy(data, goodOutput)), { applied: 3, skipped: [] });
  assert.deepEqual(fs.readFileSync(path.join(goodOutput, 'Map001.mps')),
    Buffer.concat([iconv.encode('東京\0', 'shift_jis'), alias, iconv.encode('普通', 'shift_jis')].map(prefixed)));
  lines[2] = '日本😀';
  fs.writeFileSync(textPath, lines.join('\n'));
  assert.throws(() => native.applyWolfToCopy(data, badOutput), { code: 'E_ENCODING_UNREPRESENTABLE' });
  assert.deepEqual(fs.readFileSync(path.join(badOutput, 'Map001.mps')), bytes);
  assert.deepEqual(fs.readFileSync(source), bytes);
});

test('wolf-rs protects overlapping records, embedded NULs and the original game', (t) => {
  const { data, bytes, source, extract, copies: [, output], metadata, save } = applyFixture(workspace(t));
  metadata.ext.push(metadata.ext[0]);
  save();
  assert.throws(() => native.applyWolfToCopy(data, output), { code: 'E_MAPPING_CORRUPT' });
  metadata.ext.pop();
  save();
  fs.writeFileSync(path.join(extract, 'Texts/map.txt'), 'valid\nsecond\nnot\0text');
  assert.throws(() => native.applyWolfToCopy(data, output), { code: 'E_MAPPING_CORRUPT' });
  assert.throws(() => native.applyWolfToCopy(data, data), { code: 'E_OUTPUT_CONFLICT' });
  assert.deepEqual(fs.readFileSync(path.join(output, 'Map001.mps')), bytes);
  assert.deepEqual(fs.readFileSync(source), bytes);
});

test('wolf-rs retains Node skip reasons and original spans when the cached length or bytes disagree', async (t) => {
  const { data, bytes, source, copies: [jsDir, rsDir], metadata, save } = applyFixture(workspace(t));
  const first = metadata.ext[0].str;
  first.len -= 1;
  first.pos3 -= 1;
  first.str = first.str.subarray(0, -1);
  metadata.ext[1].str.str = Buffer.alloc(metadata.ext[1].str.len, 65);
  save();
  const context = createOperationContext(new CapturingProgressSink(), new CapturingLogger());
  const js = await withOperationContext(context, () => wolfAppyier({ from: data, to: jsDir }));
  assert.equal(js.applied, 1);
  assert.equal(js.skipped.length, 2);
  assert.deepEqual(JSON.parse(native.applyWolfToCopy(data, rsDir)), js);
  assert.deepEqual(fs.readFileSync(path.join(rsDir, 'Map001.mps')), fs.readFileSync(path.join(jsDir, 'Map001.mps')));
  assert.deepEqual(fs.readFileSync(source), bytes);
});

test('wolf-rs rejects stale snapshots and incomplete mappings without publishing earlier edits', (t) => {
  const { data, bytes, source, copies: [, dir], metadata, save } = applyFixture(workspace(t));
  const output = path.join(dir, 'Map001.mps');
  metadata.ext[2].textLineNumber[0] = 99;
  save();
  assert.throws(() => native.applyWolfToCopy(data, dir), { code: 'E_MAPPING_CORRUPT' });
  assert.deepEqual(fs.readFileSync(output), bytes);
  metadata.ext[2].textLineNumber[0] = 2;
  save();
  fs.appendFileSync(source, 'changed');
  assert.throws(() => native.applyWolfToCopy(data, dir), { code: 'E_SOURCE_CHANGED' });
  assert.deepEqual(fs.readFileSync(output), bytes);
});
