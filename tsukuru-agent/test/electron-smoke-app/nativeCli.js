const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

const appRoot = path.resolve(__dirname, '../..');
const fixtures = path.join(appRoot, 'rust/app-cases/files/rust/record-fixtures');
const executable = process.platform === 'win32' ? 'tsukuru-agent.exe' : 'tsukuru-agent';

function createCli(cwd, packaged = false) {
  const binary = path.join(appRoot, packaged ? 'dist-cli/win-unpacked' : 'rust/target/release', executable);
  const env = { ...process.env };
  for (const name of Object.keys(env)) {
    if (name.toUpperCase() === 'PATH') delete env[name];
  }
  env.PATH = '';
  function run(operation, projectPath, fields = {}) {
    const request = { schemaVersion: 2, operation, projectPath, ...fields };
    const child = spawnSync(binary, ['run', '--request', '-'], {
      cwd, env, input: JSON.stringify(request), encoding: 'utf8', timeout: 30000, windowsHide: true,
    });
    if (child.error) throw child.error;
    const response = JSON.parse(child.stdout);
    assert.equal(child.status, 0, JSON.stringify(response.error));
    assert.equal(response.ok, true);
    return response;
  }
  function patch(project, manifest, text, id) {
    const { entries } = JSON.parse(fs.readFileSync(manifest, 'utf8'));
    const entry = id ? entries.find(item => item.id === id) : entries[0];
    assert.ok(entry, 'Missing expected translation entry');
    run('patch', project, { patches: [{ id: entry.id, expectedHash: entry.hash, text }] });
  }
  return { run, patch };
}

module.exports = { appRoot, createCli, fixtures };
