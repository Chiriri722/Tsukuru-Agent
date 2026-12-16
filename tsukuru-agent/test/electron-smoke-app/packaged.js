// Exercise the installed module layout, including the worker_thread inside app.asar.
const { app } = require('electron');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-packaged-gui-'));
app.setPath('userData', root);
app.disableHardwareAcceleration();

async function verify() {
  const resources = path.resolve(process.argv[2], 'win-unpacked/resources');
  const packaged = path.join(resources, 'app.asar');
  const electron = path.join(packaged, 'src/electron');
  const { nativeGuiExecutable } = require(path.join(electron, 'guiWorkerExecutor.js'));
  const { runWorkspaceOperation } = require(path.join(electron, 'workspaceOperation.js'));
  const { resolveVerifiedBundledBinary } = require(path.join(packaged, 'src/core/externalBinaryPolicy.js'));
  assert.equal(nativeGuiExecutable(), path.join(resources, 'tsukuru-agent-gui.exe'));
  assert.equal(require(path.join(packaged, 'package.json')).main, 'main.js');
  for (const id of ['eztrans-server', 'eztrans-server2', 'translate-engine']) {
    assert.ok(fs.existsSync(resolveVerifiedBundledBinary(resources, id)));
  }
  const project = path.join(root, 'game');
  fs.cpSync(path.join(__dirname, '../../../fixtures/rpgmv-basic'), project, { recursive: true });
  const picker = { folder: async kind => {
    assert.equal(kind, 'project');
    return project;
  }};
  const result = await runWorkspaceOperation('pack', picker);
  assert.equal(result.ok, true, JSON.stringify(result));
  assert.ok(fs.existsSync(project + '_tsukuru/Extract/manifest.json'));
  console.log('Packaged ASAR worker, native RPG pack and three GUI helper hashes verified.');
}

const timeout = setTimeout(() => app.exit(1), 60000);
app.whenReady().then(verify).then(() => app.exit(0), error => {
  console.error(error);
  app.exit(1);
}).finally(() => clearTimeout(timeout));
app.on('quit', () => {
  fs.rmSync(root, { recursive: true, force: true, maxRetries: 3 });
});
