const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('original-fs');
const path = require('node:path');
const { createCli, fixtures } = require('./nativeCli');

const cases = [
  { id: 'asar-rpgmz', file: 'resources/app.asar', manifest: 'Extract', text: '용사', archive: true, pack: true },
  { id: 'nwjs-zip', file: 'package.nw', manifest: '_Extract', text: '시작', archive: true },
  { id: 'tyrano-sjis', file: 'data/scenario/first.ks', manifest: 'data/_Extract', text: '東京' },
  { id: 'gdevelop-loose', file: 'data.js', manifest: '_Extract', text: '시작' },
];

function digest(file) {
  return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

function workspaceSmoke(stageRoot, root, waitFor) {
  const { runWorkspaceOperation } = require(path.join(stageRoot, 'src/electron/workspaceOperation.js'));
  const cli = createCli(root);
  const destination = path.join(root, 'translated');
  fs.mkdirSync(destination);
  let selection;

  async function handle(_event, operation) {
    const job = selection;
    assert.equal(job?.operation, operation);
    try {
      job.result = await runWorkspaceOperation(operation, {
        async folder(kind) {
          assert.ok(job[kind], 'Unexpected folder requested: ' + kind);
          return job[kind];
        },
        async patches() {
          assert.equal(operation, 'patch');
          return job.patchFile;
        },
      });
      return job.result;
    } catch (error) {
      job.error = error;
      throw error;
    } finally {
      job.finished = true;
    }
  }

  async function click(window, operation, project, params = {}) {
    selection = { operation, project, ...params };
    const selector = JSON.stringify('[data-workspace="' + operation + '"]');
    await waitFor(() => window.webContents.executeJavaScript(
      '!document.querySelector(' + selector + ').disabled'), operation + ' button');
    await window.webContents.executeJavaScript('document.querySelector(' + selector + ').click()');
    await waitFor(() => selection.finished, operation + ' workspace result', 1200);
    if (selection.error) throw selection.error;
    assert.equal(selection.result.ok, true, JSON.stringify(selection.result));
    const reply = JSON.stringify(selection.result).replaceAll('\\\\', '/');
    assert.ok(!reply.includes(root.replaceAll('\\', '/')), 'Workspace reply exposes a local path');
    await waitFor(() => window.webContents.executeJavaScript(
      "document.getElementById('workspace-cancel').hidden && document.getElementById('workspace-status').textContent.includes('완료')"
    ), operation + ' renderer status');
    selection = undefined;
  }

  async function verify(window, review) {
    const rejected = await window.webContents.executeJavaScript(`
      window.tsukuru.invoke('workspaceOperation', { operation: 'apply', projectPath: 'forbidden' })
        .then(() => false, error => error.message.includes('Invalid IPC payload for workspaceOperation'))
    `);
    assert.equal(rejected, true, 'Renderer-supplied paths must fail IPC validation');
    const results = {};
    for (const { id, file, manifest, text, archive, pack } of cases) {
      const source = path.join(root, id);
      const work = archive ? source + '_tsukuru' : source;
      fs.cpSync(path.join(fixtures, id), source, { recursive: true });
      const before = digest(path.join(source, file));
      await click(window, pack ? 'pack' : 'extract', source);
      const { entries } = JSON.parse(fs.readFileSync(path.join(work, manifest, 'manifest.json')));
      const entry = pack ? entries.find(e => e.id === 'Actors.json#1.name') : entries[0];
      assert.ok(entry, id + ' has no patchable entry');
      const patchFile = path.join(root, id + '.json');
      fs.writeFileSync(patchFile, JSON.stringify([{ id: entry.id, expectedHash: entry.hash, text }]));
      await click(window, 'patch', work, { patchFile });
      await click(window, 'verify', work);
      await click(window, 'apply', work, { source: archive ? source : undefined, destination });
      const out = path.join(destination, path.basename(work) + '_Completed');
      const translated = digest(path.join(out, file));
      const cliOutput = path.join(root, id + '-cli');
      cli.run('apply', work, { outputPath: cliOutput, options: archive ? { containerSourcePath: source } : {} });
      assert.equal(translated, digest(path.join(cliOutput, file)));
      assert.notEqual(translated, before);
      assert.equal(digest(path.join(source, file)), before);
      results[id] = { sha256: translated, matchesCli: true, sourceIntact: true };
      await review.hold(window, 'workspace-' + id);
    }
    return results;
  }

  return { handle, verify };
}

module.exports = { workspaceSmoke };
