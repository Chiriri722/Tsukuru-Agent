const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

const appRoot = path.resolve(__dirname, '..');
const workspaceManifest = path.join(appRoot, 'rust', 'Cargo.toml');
const napiTargetDir = path.join(appRoot, 'rust', 'target', 'napi');
const targetReleaseDir = path.join(napiTargetDir, 'release');

function cdylibFilename(libName) {
  if (process.platform === 'win32') return `${libName}.dll`;
  if (process.platform === 'darwin') return `lib${libName}.dylib`;
  return `lib${libName}.so`;
}

function buildRustAddon(packageName, libName = packageName.replaceAll('-', '_')) {
  const build = spawnSync(
    'cargo',
    ['build', '--release', '--locked', '--manifest-path', workspaceManifest, '--target-dir', napiTargetDir,
      '-p', packageName, '--features', 'napi'],
    { cwd: appRoot, encoding: 'utf8', windowsHide: true },
  );
  if (build.status !== 0) {
    throw new Error('cargo build -p ' + packageName + ' --features napi failed:\n' +
      (build.stderr || build.stdout || build.error));
  }

  const library = path.join(targetReleaseDir, cdylibFilename(libName));
  const { mtimeNs, size } = fs.statSync(library, { bigint: true });
  // Windows locks a loaded addon. Publish each Cargo build at its own path so
  // another process can finish against the previous build.
  const addon = path.join(targetReleaseDir, [libName, mtimeNs, size, 'node'].join('.'));
  if (!fs.existsSync(addon)) {
    const temp = addon + '.tmp-' + process.pid;
    try {
      fs.copyFileSync(library, temp);
      try {
        fs.renameSync(temp, addon);
      } catch (error) {
        if (!['EPERM', 'EACCES', 'EEXIST'].includes(error.code) || !fs.existsSync(addon)) throw error;
      }
    } finally {
      fs.rmSync(temp, { force: true });
    }
  }
  return addon;
}

function loadRustAddon(packageName, libName) {
  return require(buildRustAddon(packageName, libName));
}

module.exports = { buildRustAddon, loadRustAddon };
