const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const { finished } = require('node:stream/promises');
const asar = require('@electron/asar');
const { loadRustAddon } = require('../../scripts/load-rust-addon');
const { verifyGdevelop } = require('../../.build/app/src/cli/operations/verify/gdevelop');
const { handleVerify } = require('../../.build/app/src/cli/operations/verify');
const { detectProject } = require('../../.build/app/src/cli/formatDetect');
const { GDevelopService } = require('../../.build/app/src/js/gdevelop/GDevelopService');
const { applyPatches } = require('../../.build/app/src/cli/patcher');
const container = require('../../.build/app/src/core/container');
const { copyTreeWithoutLinks } = require('../../.build/app/src/core/container/fileSystemPolicy');

const engine = loadRustAddon('engine-napi-rs');
const archive = loadRustAddon('container-rs');

function value(raw) {
  const outcome = JSON.parse(raw);
  assert.equal(outcome.ok, true, JSON.stringify(outcome.error));
  return outcome.value;
}

function temp(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'rust-gdevelop-wrapper-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return root;
}

function makeProject(root) {
  fs.mkdirSync(path.join(root, 'gdjs'), { recursive: true });
  fs.mkdirSync(path.join(root, 'native'));
  const project = { layouts: [{ name: 'Room', objects: [
    { type: 'TextObject::Text', name: 'Dialogue', string: 'Hello' },
  ] }] };
  const files = {
    'package.json': '{"name":"game","main":"index.html"}',
    'index.html': '<script src="gdjs/runtime.js"></script><script src="code0.js"></script>',
    'gdjs/runtime.js': '/* protected runtime */',
    'code0.js': 'gdjs.SceneCode.GDDialogueObjects1[0].setString("Keep me");\n',
    'data.js': 'gdjs.projectData = ' + JSON.stringify(project) + ';\ngdjs.runtimeGameOptions = {};\n',
    'native/addon.node': Buffer.from([0, 1, 2, 255]),
  };
  for (const [name, content] of Object.entries(files)) fs.writeFileSync(path.join(root, name), content);
  return files;
}

async function compareOperation(detected, initial, humanSummary, nodeVerify = verifyGdevelop) {
  const expected = structuredClone(initial);
  const stderr = [];
  const write = process.stderr.write;
  process.stderr.write = (chunk) => { stderr.push(String(chunk)); return true; };
  try { await nodeVerify({ schemaVersion: 2, options: { humanSummary } }, detected, expected); }
  finally { process.stderr.write = write; }
  const native = value(engine.gdevelopVerifyOperation(JSON.stringify(detected), JSON.stringify(initial), humanSummary));
  assert.deepEqual(native, { result: expected, stderr: stderr.join('') });
  assert.equal(JSON.stringify(native.result), JSON.stringify(expected));
  return expected;
}

test('Stage 08 GDevelop operation returns Node scores, structured failures, stats and stderr summaries', async (t) => {
  const root = temp(t);
  const project = path.join(root, 'content');
  makeProject(project);
  const detected = { format: 'gdevelop', dataDir: path.join(root, 'data'),
    container: { rootPath: root, type: 'directory', engine: { root: 'content' }, archive: null } };
  const initial = { schemaVersion: 2, operation: 'verify', container: { type: 'directory' },
    engine: { type: 'gdevelop', wrapper: null }, warnings: ['previous'] };
  assert.equal((await compareOperation(detected, initial, true)).validation.issues[0].code, 'GDEVELOP_MANIFEST_MISSING');
  new GDevelopService().extract({ projectRoot: project, experimentalGdevelopCodeStrings: true });
  const success = await compareOperation(detected, initial, false);
  assert.equal(success.ok, true);
  const legacy = await compareOperation({ format: 'gdevelop', dataDir: path.join(project, 'data') },
    { schemaVersion: 1, ok: false }, true);
  assert.equal(legacy.ok, true);
  const manifest = path.join(project, '_Extract', 'manifest.json');
  const entries = JSON.parse(fs.readFileSync(manifest, 'utf8')).entries;
  assert.equal(entries.length, 2);
  detected.container.archive = { invalidEntryCount: 1 };
  initial.runtime = { risk: 'low', asarIntegrity: { status: 'present' }, fuses: { embeddedAsarIntegrityValidation: false } };
  const lowerScore = await compareOperation(detected, initial, true);
  assert.equal(lowerScore.scores.containerIntegrity, 0);
  const file = path.join(project, '_Extract', entries[0].extractFile);
  const before = fs.readFileSync(file);
  fs.appendFileSync(file, 'invalid-hash');
  assert.equal((await compareOperation(detected, initial, true)).validation.issues[0].code, 'GDEVELOP_EXTRACT_HASH_MISMATCH');
  fs.writeFileSync(file, before);
  fs.appendFileSync(path.join(project, 'data.js'), '// changed\n');
  assert.equal((await compareOperation(detected, initial, true)).validation.issues[0].code, 'GDEVELOP_SOURCE_CHANGED');
  fs.writeFileSync(manifest, 'invalid JSON');
  const invalid = await compareOperation(detected, initial, true);
  assert.equal(invalid.validation.issues[0].code, 'GDEVELOP_REINSERTION_FAILED');
  assert.equal(invalid.stats.entries, 0);
});

for (const wrapper of ['electron-asar', 'nwjs-zip', 'nwjs-dir', 'nwjs-pe-zip']) {
  test('Stage 08 native GDevelop round-trip through ' + wrapper, async (t) => {
    const root = temp(t);
    let game;
    if (wrapper === 'electron-asar') {
      game = path.join(root, 'input');
      const app = path.join(root, 'asar-source');
      makeProject(app);
      fs.mkdirSync(path.join(game, 'resources'), { recursive: true });
      fs.writeFileSync(path.join(game, 'resources', 'outside.dat'), 'external asset');
      const stream = await asar.createPackageWithOptions(app, path.join(game, 'resources/app.asar'), { unpack: '*.node' });
      if (!stream.writableFinished) await finished(stream);
      fs.writeFileSync(path.join(game, 'resources/app.asar.unpacked/sidecar.dat'), 'additional resource');
    } else {
      game = path.resolve(__dirname, '../../rust/app-cases/files/rust/record-fixtures', wrapper);
    }
    const info = value(archive.inspectContainerJson(game, null));
    assert.equal(info.engine.type, 'gdevelop');
    const raw = detectProject(game);
    const initial = { engine: raw.container.engine, container: { type: raw.container.type } };
    if (wrapper === 'electron-asar') {
      // Raw Electron verify reports archive/runtime status before there is an extracted workspace.
      await handleVerify({ schemaVersion: 2, options: {} }, raw, initial);
      assert.equal(initial.error.code, 'E_VERIFY_FAILED');
      assert.equal(initial.stats.entries, info.archive.fileCount);
      assert.equal(initial.validation, undefined);
    } else {
      const rawResult = await compareOperation(raw, initial, false, handleVerify);
      assert.equal(rawResult.validation.issues[0].code, 'GDEVELOP_MANIFEST_MISSING');
    }
    const working = path.join(root, 'working');
    value(archive.extractContainerJson(JSON.stringify(info), working));
    const originalCode = fs.readFileSync(path.join(working, 'code0.js'));
    const protectedRuntime = fs.readFileSync(path.join(working, 'gdjs/runtime.js'));
    const optsIn = wrapper === 'electron-asar';
    value(engine.gdevelopExtract(working, false, optsIn));
    const extract = path.join(working, '_Extract');
    const manifest = JSON.parse(fs.readFileSync(path.join(extract, 'manifest.json'), 'utf8'));
    const entries = manifest.entries;
    assert.ok(entries.some(e => e.gdevelop.kind === 'project-data'));
    assert.equal(entries.some(e => e.gdevelop.kind === 'code-literal'), optsIn);
    const patches = entries.map((entry) => ({ id: entry.id, expectedHash: entry.hash,
      text: entry.gdevelop.kind === 'project-data' ? '번역된 데이터' : 'コード 번역' }));
    applyPatches(extract, 'gdevelop', patches);
    const detected = detectProject(working);
    assert.equal(detected.container.type, 'directory');
    const op = await compareOperation(detected,
      { engine: detected.container.engine, container: { type: detected.container.type } }, true, handleVerify);
    assert.equal(op.ok, true);
    const nativeOutput = path.join(root, 'native-output'), nodeOutput = path.join(root, 'node-output');
    const native = value(engine.gdevelopApply(working, nativeOutput, false, optsIn));
    const node = new GDevelopService().applyToCopy({ projectRoot: working, outputRoot: nodeOutput,
      force: false, experimentalGdevelopCodeStrings: optsIn });
    assert.deepEqual(native.validation, node.validation);
    for (const file of info.archive.fileEntries) {
      assert.deepEqual(fs.readFileSync(path.join(nativeOutput, file)), fs.readFileSync(path.join(nodeOutput, file)), file);
    }
    const outRoot = path.join(root, 'round-trip');
    fs.mkdirSync(outRoot);
    const archiveName = wrapper === 'electron-asar' ? 'resources/app.asar'
      : wrapper === 'nwjs-pe-zip' ? 'Game.exe' : 'package.nw';
    const repacked = path.join(outRoot, archiveName);
    if (wrapper === 'electron-asar') {
      copyTreeWithoutLinks(game, outRoot, { filter: file => file !== info.archivePath && file !== info.unpackedPath });
    } else {
      value(archive.copyExternalResourcesJson(JSON.stringify(info), outRoot));
    }
    value(archive.packContainerJson(JSON.stringify(info), nativeOutput, repacked));
    if (wrapper === 'electron-asar') {
      const generated = new Set(info.archive.unpackedEntries.map(file => path.join(info.unpackedPath, file)));
      copyTreeWithoutLinks(info.unpackedPath, repacked + '.unpacked', { filter: file => !generated.has(file) });
    }
    const checked = await container.verifyContainerOutput(repacked, info.archive.fileEntries);
    assert.equal(checked.engine.type, 'gdevelop');
    assert.equal(checked.archive.invalidEntryCount, 0);
    const readback = path.join(root, 'readback');
    await container.extractContainer(checked, readback);
    assert.deepEqual(fs.readFileSync(path.join(readback, 'data.js')), fs.readFileSync(path.join(nodeOutput, 'data.js')));
    assert.deepEqual(fs.readFileSync(path.join(readback, 'gdjs/runtime.js')), protectedRuntime);
    const code = fs.readFileSync(path.join(readback, 'code0.js'));
    assert.deepEqual(code, fs.readFileSync(path.join(nodeOutput, 'code0.js')));
    if (!optsIn) assert.deepEqual(code, originalCode);
    if (wrapper === 'electron-asar') {
      assert.deepEqual(fs.readFileSync(repacked + '.unpacked/native/addon.node'), Buffer.from([0, 1, 2, 255]));
      assert.equal(fs.readFileSync(repacked + '.unpacked/sidecar.dat', 'utf8'), 'additional resource');
      assert.equal(fs.readFileSync(path.join(outRoot, 'resources/outside.dat'), 'utf8'), 'external asset');
    }
    if (wrapper === 'nwjs-pe-zip') {
      assert.equal(checked.archive.appendedZip.prefixSha256, info.archive.appendedZip.prefixSha256);
    }
    assert.equal(value(archive.inspectContainerJson(game, null)).archive.sha256, info.archive.sha256);
  });
}
