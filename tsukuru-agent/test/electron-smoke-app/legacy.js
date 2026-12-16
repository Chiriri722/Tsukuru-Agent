const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { appRoot } = require('./nativeCli');

// Check the production translator's exact handoff after binary verification.
// No port is opened and no text leaves the smoke process.
async function checkLegacy(stageRoot, root) {
  const { resolveVerifiedBundledBinary } = require(path.join(stageRoot, 'src/core/externalBinaryPolicy.js'));
  const registry = require(path.join(stageRoot, 'src/core/processRegistry.js'));
  const { trans } = require(path.join(stageRoot, 'src/electron/legacy/translator.js'));
  const ports = require('tcp-port-used');
  const ids = ['eztrans-server', 'eztrans-server2', 'translate-engine'];
  const verified = ids.map(id => resolveVerifiedBundledBinary(appRoot, id));
  const handedOff = [];
  const game = path.join(root, 'Translator');
  fs.mkdirSync(path.join(game, '_Extract/Texts'), { recursive: true });
  const dir = Buffer.from(game).toString('base64');
  const { mwindow, settings, oPath } = globalThis;
  const { spawnTracked } = registry;
  const check = ports.check;
  const log = console.log;
  try {
    globalThis.mwindow = { webContents: { send() {} } };
    globalThis.settings = {};
    globalThis.oPath = appRoot;
    ports.check = async () => false;
    registry.spawnTracked = (exe, args) => {
      handedOff.push([exe, args]);
      throw new Error('Synthetic smoke stops at the verified process boundary');
    };
    console.log = () => {};
    for (const type of ['eztrans', 'papago']) await trans(null, { type, game: 'wolf', dir, langu: 'ja' });
  } finally {
    console.log = log;
    registry.spawnTracked = spawnTracked;
    ports.check = check;
    Object.assign(globalThis, { mwindow, settings, oPath });
  }
  assert.deepEqual(handedOff, [[verified[0], []], [verified[2], []]]);
  return { verified: ids, interceptedStarts: handedOff.length };
}

module.exports = { checkLegacy };
