const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');

const { GuiWorkerExecutor, nativeGuiExecutable } = require('../../.build/app/src/electron/guiWorkerExecutor.js');

const workerPath = path.resolve(__dirname, '..', 'helpers', 'blocking-operation-worker.js');

function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

test('GUI worker keeps the main event loop responsive during synchronous work', async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-gui-worker-'));
  const executor = new GuiWorkerExecutor(workerPath);
  try {
    let timerFired = false;
    setTimeout(() => { timerFired = true; }, 20);
    const result = await executor.run({ root, durationMs: 150 });
    assert.deepEqual(result, { ok: true });
    assert.equal(timerFired, true);
    assert.equal(executor.activeCount(), 0);
    assert.equal(fs.existsSync(path.join(root, '.worker-staging')), false);
  } finally {
    await executor.terminate();
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('GUI worker cancellation is visible inside a blocking loop and cleans staging', async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-gui-worker-cancel-'));
  const executor = new GuiWorkerExecutor(workerPath);
  try {
    let started;
    const ready = new Promise((resolve) => { started = resolve; });
    const operation = executor.run({ root, durationMs: 5000 }, {
      onProgress(percent) { if (percent === 1) started(); },
    });
    await ready;
    assert.equal(executor.cancel(), true);
    await assert.rejects(operation, (error) => error && error.code === 'E_OPERATION_CANCELLED');
    assert.equal(executor.activeCount(), 0);
    assert.equal(fs.existsSync(path.join(root, '.worker-staging')), false);
  } finally {
    await executor.terminate();
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('GUI worker termination waits for staging and child-process cleanup', async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-gui-worker-terminate-'));
  const executor = new GuiWorkerExecutor(workerPath);
  let childPid;
  try {
    let started;
    const ready = new Promise((resolve) => { started = resolve; });
    const operation = executor.run({ root, durationMs: 5000, spawnChild: true }, {
      onProgress(percent) { if (percent === 1) started(); },
    });
    await ready;
    childPid = Number(fs.readFileSync(path.join(root, 'child.pid'), 'utf8'));
    assert.equal(alive(childPid), true);

    const rejected = assert.rejects(operation, (error) => error && error.code === 'E_OPERATION_CANCELLED');
    await executor.terminate();
    await rejected;
    assert.equal(executor.activeCount(), 0);
    assert.equal(fs.existsSync(path.join(root, '.worker-staging')), false);
    assert.equal(alive(childPid), false);
  } finally {
    await executor.terminate();
    if (childPid && alive(childPid)) {
      try { process.kill(childPid, 'SIGKILL'); } catch {}
    }
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('production GUI adapters route long transforms through the worker boundary', () => {
  const appRoot = path.resolve(__dirname, '..', '..');
  const main = fs.readFileSync(path.join(appRoot, 'main.ts'), 'utf8');
  const rpgApply = fs.readFileSync(path.join(appRoot, 'src', 'electron', 'legacy', 'rpgApply.ts'), 'utf8');
  const wolfMain = fs.readFileSync(path.join(appRoot, 'src', 'electron', 'legacy', 'wolfMain.ts'), 'utf8');
  const worker = fs.readFileSync(path.join(appRoot, 'src', 'electron', 'guiOperationWorker.ts'), 'utf8');
  for (const source of [main, rpgApply, wolfMain]) assert.match(source, /runGuiOperation\s*\(/);
  for (const operation of [
    'rpg-extract',
    'rpg-apply',
    'wolf-extract',
    'wolf-apply',
    'change-all-strings',
    'version-port',
  ]) {
    assert.match(worker, new RegExp(`['\"]${operation}['\"]`));
  }
  assert.doesNotMatch(main, /replaceAllStringsAtomic|portVersionTranslationsAtomic/);
  assert.match(worker, /setTrackedProcessObserver/);
  assert.match(worker, /runNativeGuiOperation/);
  assert.doesNotMatch(worker, /new (RpgMakerService|WolfService)/);
});

function nativeWorkspace(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-native-worker-'));
  const executor = new GuiWorkerExecutor(path.resolve(__dirname, '../../.build/app/src/electron/guiOperationWorker.js'));
  t.after(async () => {
    await executor.terminate();
    fs.rmSync(root, { recursive: true, force: true });
  });
  const run = (operation, payload, callbacks) =>
    executor.run({ operation, payload, settings: {}, oPath: root, nativePath: process.execPath }, callbacks);
  return { root, executor, run };
}

test('native GUI worker uses the installed Rust path and relays progress and structured errors', async t => {
  const { root, run } = nativeWorkspace(t);
  assert.equal(nativeGuiExecutable(), path.resolve(__dirname, '../../rust/target/release',
    process.platform === 'win32' ? 'tsukuru-agent-gui.exe' : 'tsukuru-agent-gui'));
  const dir = path.join(root, 'data');
  fs.mkdirSync(dir);
  fs.writeFileSync(path.join(dir, 'Actors.json'), '[null,{"id":1,"name":"Alice"}]');
  fs.writeFileSync(path.join(dir, 'System.json'), '{"gameTitle":"Demo","encryptionKey":""}');
  const children = [];
  const progress = [];
  const result = await run('rpg-extract', { dir }, {
    onChildProcess: (state, pid) => children.push([state, pid]),
    onProgress: value => progress.push(value),
  });
  assert.ok(result.manifestEntries > 0);
  assert.ok(progress.includes(100));
  assert.equal(children.length, 2);
  assert.ok(children[0][1] > 0);
  assert.deepEqual(children, [['spawn', children[0][1]], ['close', children[0][1]]]);
  assert.equal(alive(children[0][1]), false);
  await assert.rejects(run('rpg-extract', { dir }), { code: 'E_EXTRACT_EXISTS' });
});

test('native GUI cancellation stops its Rust child and leaves no partial output', async t => {
  const { root, executor, run } = nativeWorkspace(t);
  const folder = path.join(root, 'data');
  fs.mkdirSync(folder);
  const map = fs.readFileSync(path.resolve(__dirname,
    '../../rust/app-cases/files/rust/record-fixtures/wolf-extracted/Game/data/Map001.mps'));
  for (let i = 0; i < 180; i++) fs.writeFileSync(path.join(folder, 'Map' + i + '.mps'), map);
  let pid;
  const operation = run('wolf-extract', { folder, config: {} }, {
    onChildProcess(state, child) {
      if (state === 'spawn') {
        pid = child;
        executor.cancel();
      }
    },
  });
  await assert.rejects(operation, { code: 'E_OPERATION_CANCELLED' });
  assert.ok(pid && !alive(pid));
  assert.equal(executor.activeCount(), 0);
  assert.equal(fs.readdirSync(folder).length, 180);
  assert.deepEqual(fs.readFileSync(path.join(folder, 'Map0.mps')), map);
});

test('native version port replaces text transactionally and preserves unrelated files', async t => {
  const { root, run } = nativeWorkspace(t);
  const roots = {};
  for (const key of ['oldRoot', 'newRoot', 'translatedRoot']) {
    roots[key] = path.join(root, key);
    fs.mkdirSync(path.join(roots[key], 'Extract'), { recursive: true });
  }
  const textFile = key => path.join(roots[key], 'Extract', 'Actors.txt');
  const binary = path.join(roots.newRoot, 'Extract', 'keep.bin');
  fs.writeFileSync(textFile('oldRoot'), 'hello\nworld\nhello');
  fs.writeFileSync(textFile('translatedRoot'), '안녕\n세계\n다른 번역');
  fs.writeFileSync(textFile('newRoot'), 'new\nhello\nworld');
  fs.writeFileSync(binary, Buffer.from([255, 0]));
  await assert.rejects(run('version-port', roots), /conflicting translations/);
  assert.equal(fs.readFileSync(textFile('newRoot'), 'utf8'), 'new\nhello\nworld');
  fs.writeFileSync(textFile('translatedRoot'), '안녕\n세계\n안녕');
  const result = await run('version-port', roots);
  assert.deepEqual(result, { filesScanned: 1, filesChanged: 1, replacements: 2 });
  assert.equal(fs.readFileSync(textFile('newRoot'), 'utf8'), 'new\n안녕\n세계');
  assert.deepEqual(fs.readFileSync(binary), Buffer.from([255, 0]));
  assert.deepEqual(fs.readdirSync(roots.newRoot), ['Extract']);
});

test('worker rejects an unverified WolfDec path even if the renderer supplied a tool path', async t => {
  const { root, run } = nativeWorkspace(t);
  const folder = path.join(root, 'data');
  fs.mkdirSync(folder);
  const archive = path.join(folder, 'Data.wolf');
  fs.writeFileSync(archive, Buffer.from([1, 2]));
  let requested = 0;
  await assert.rejects(run('wolf-extract', { folder, config: {}, wolfDecPath: process.execPath }, {
    resolveWolfDec: async () => { requested++; return process.execPath; },
  }), { code: 'E_EXTERNAL_BINARY_INTEGRITY' });
  assert.equal(requested, 1);
  assert.deepEqual(fs.readFileSync(archive), Buffer.from([1, 2]));
  assert.deepEqual(fs.readdirSync(folder), ['Data.wolf']);
});
