const assert = require('node:assert/strict');
const fs = require('original-fs');
const os = require('node:os');
const path = require('node:path');
const { appRoot, createCli, fixtures } = require('./nativeCli');

function prepareGames(root) {
  const rpg = path.join(root, 'RPG Maker MV/data');
  const wolf = path.join(root, 'Wolf RPG/data');
  const cancel = path.join(root, 'Wolf RPG cancel/data');
  for (const dir of [rpg, wolf, cancel]) fs.mkdirSync(dir, { recursive: true });
  const actor = JSON.stringify([null, { id: 1, name: '勇者' }]);
  fs.writeFileSync(path.join(rpg, 'Actors.json'), actor);
  fs.writeFileSync(path.join(rpg, 'System.json'), '{"gameTitle":"Demo","encryptionKey":""}');
  const map = fs.readFileSync(path.join(fixtures, 'wolf-extracted/Game/data/Map001.mps'));
  fs.writeFileSync(path.join(wolf, 'Map001.mps'), map);
  const names = Array.from({ length: 512 }, (_, i) => 'Map' + String(i + 1).padStart(3, '0') + '.mps');
  for (const name of names) fs.writeFileSync(path.join(cancel, name), map);
  return { rpg, wolf, cancel, actor, map, names };
}

function createSmoke(stageRoot, settings, waitFor) {
  const { GuiWorkerExecutor, nativeGuiExecutable } = require(path.join(stageRoot, 'src/electron/guiWorkerExecutor.js'));
  const { publicErrorMessage } = require(path.join(stageRoot, 'src/core/publicError.js'));
  const { guiOperationCancellation } = require(path.join(stageRoot, 'src/electron/operationCancellation.js'));
  const executor = new GuiWorkerExecutor(path.join(stageRoot, 'src/electron/guiOperationWorker.js'));
  const binary = path.basename(nativeGuiExecutable());
  assert.match(binary, /^tsukuru-agent-gui(?:\.exe)?$/);
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-electron-'));
  const games = prepareGames(root);
  const cli = createCli(root);
  const summary = { binary, operations: [] };
  let pending;
  let cancelled = false;

  function cancelOperation() {
    cancelled = guiOperationCancellation.cancel();
  }

  function handle(operation, event, input) {
    const wolf = operation.startsWith('wolf-');
    const dir = wolf ? input.folder : Buffer.from(input.dir, 'base64').toString('utf8');
    const payload = wolf ? { ...input, folder: path.resolve(root, dir) } : { ...input, dir: path.resolve(root, dir) };
    const target = wolf ? payload.folder : payload.dir;
    const shouldCancel = wolf && target === games.cancel;
    cancelled = false;
    assert.equal(target, shouldCancel ? games.cancel : wolf ? games.wolf : games.rpg);
    const children = [];
    const events = [];
    const percentages = [];
    const token = guiOperationCancellation.begin(() => executor.cancel());
    let clicked;
    const task = executor.run({ operation, payload, settings, oPath: appRoot }, {
      onChildProcess: (state, pid) => children.push({ state, pid }),
      onProgress: percent => {
        percentages.push(percent);
        event.sender.send('loading', percent);
      },
      onTag: tag => event.sender.send('loadingTag', tag),
      onProgressEvent: progress => {
        events.push(progress);
        const percent = progress.total > 0 ? progress.completed / progress.total * 100 : 0;
        event.sender.send('loading', percent);
        event.sender.send('loadingTag', progress.stage);
        if (shouldCancel && !clicked) {
          const button = operation === 'wolf-extract' ? 'cancelbtn' : 'cancelbtn2';
          clicked = event.sender.executeJavaScript(`document.getElementById('${button}').click()`);
        }
      },
    }).then(result => ({ result }), error => ({ error }))
      .finally(() => guiOperationCancellation.finish(token.id));
    pending = { operation, task, event, children, events, percentages, shouldCancel, click: () => clicked };
  }

  async function complete(operation, expectedCancel = false) {
    const job = await waitFor(() => pending, operation + ' request');
    pending = undefined;
    assert.equal(job.operation, operation);
    assert.equal(job.shouldCancel, expectedCancel);
    let watchdog;
    const timeout = new Promise((_, reject) => {
      watchdog = setTimeout(() => reject(new Error(operation + ' timed out')), 30000);
    });
    const { result, error } = await Promise.race([job.task, timeout]).finally(() => clearTimeout(watchdog));
    await job.click();
    if (expectedCancel) {
      assert.equal(cancelled, true);
      assert.equal(error?.code, 'E_OPERATION_CANCELLED');
      const expected = operation === 'wolf-extract' ? games.names : [...games.names, '_Extract'];
      assert.deepEqual(fs.readdirSync(games.cancel).sort(), expected);
      for (const name of games.names) assert.deepEqual(fs.readFileSync(path.join(games.cancel, name)), games.map);
    } else {
      if (error) throw error;
      assert.ok(job.percentages.includes(100), operation + ' never reported completion');
    }
    assert.equal(executor.activeCount(), 0);
    assert.deepEqual(job.children.map(child => child.state), ['spawn', 'close']);
    assert.ok(job.children[0].pid > 0 && job.children[0].pid === job.children[1].pid);
    assert.ok(job.events.length > 0 && job.events[0].operationId, operation + ' has no native progress');
    summary.operations.push({ operation, cancelled: expectedCancel, progressEvents: job.events.length, childClosed: true });
    // Mirror the production adapters' notification only after the worker has finished.
    if (error) job.event.sender.send('alert', { icon: 'error', message: publicErrorMessage(error) });
    else job.event.sender.send('alert2');
    job.event.sender.send('worked', 0);
    job.event.sender.send('loading', 0);
    return result;
  }

  function prepareCancelApply() {
    const game = path.dirname(games.cancel);
    cli.run('extract', game);
    cli.patch(game, path.join(games.cancel, '_Extract/manifest.json'), '취소 테스트', 'Map001.mps#0');
  }

  function compareRpg(extracted) {
    assert.ok(extracted.manifestEntries > 0);
    cli.patch(games.rpg, path.join(games.rpg, 'Extract/manifest.json'), '용사', 'Actors.json#1.name');
    const outputPath = path.join(root, 'RPG CLI');
    cli.run('apply', games.rpg, { outputPath });
    const actors = fs.readFileSync(path.join(outputPath, 'data/Actors.json'));
    assert.equal(JSON.parse(actors)[1].name, '용사');
    return () => {
      assert.deepEqual(fs.readFileSync(path.join(games.rpg, 'Completed/data/Actors.json')), actors);
      assert.equal(fs.readFileSync(path.join(games.rpg, 'Actors.json'), 'utf8'), games.actor);
      summary.rpgMatchesCli = true;
    };
  }

  function compareWolf(extracted) {
    assert.equal(extracted.extractedEntries, 1);
    cli.patch(path.dirname(games.wolf), path.join(games.wolf, '_Extract/manifest.json'), '안녕하세요', 'Map001.mps#0');
    const outputPath = path.join(root, 'Wolf CLI');
    cli.run('apply', path.dirname(games.wolf), { outputPath });
    const map = fs.readFileSync(path.join(outputPath, 'Map001.mps'));
    assert.ok(map.includes(Buffer.from('안녕하세요')));
    assert.deepEqual(fs.readFileSync(path.join(games.wolf, 'Map001.mps')), games.map);
    // The legacy GUI applies directly to this disposable synthetic map.
    return () => {
      assert.deepEqual(fs.readFileSync(path.join(games.wolf, 'Map001.mps')), map);
      summary.wolfMatchesCli = true;
    };
  }

  async function dispose() {
    await executor.terminate();
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 3 });
  }

  return { root, summary, handle, complete, cancelOperation, prepareCancelApply, compareRpg, compareWolf, dispose };
}

module.exports = { createSmoke };
