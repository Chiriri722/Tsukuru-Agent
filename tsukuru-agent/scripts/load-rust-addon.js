const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

const appRoot = path.resolve(__dirname, '..');
const workspaceManifest = path.join(appRoot, 'rust', 'Cargo.toml');
const targetReleaseDir = path.join(appRoot, 'rust', 'target', 'release');

function cdylibFilename(libName) {
  if (process.platform === 'win32') return `${libName}.dll`;
  if (process.platform === 'darwin') return `lib${libName}.dylib`;
  return `lib${libName}.so`;
}

function loadRustAddon(packageName, libName = packageName.replaceAll('-', '_')) {
  const cdylibPath = path.join(targetReleaseDir, cdylibFilename(libName));
  const nodePath = path.join(targetReleaseDir, `${libName}.node`);

  if (!fs.existsSync(cdylibPath) || !fs.existsSync(nodePath)) {
    const build = spawnSync(
      'cargo',
      ['build', '--release', '--manifest-path', workspaceManifest, '-p', packageName, '--features', 'napi'],
      { cwd: appRoot, encoding: 'utf8', windowsHide: true },
    );
    if (build.status !== 0) {
      throw new Error(`cargo build -p ${packageName} failed:\n${build.stderr || build.stdout}`);
    }
  }

  const cdylibStat = fs.statSync(cdylibPath);
  const needsCopy = !fs.existsSync(nodePath) || fs.statSync(nodePath).mtimeMs < cdylibStat.mtimeMs;
  if (needsCopy) {
    fs.copyFileSync(cdylibPath, nodePath);
  }
  return require(nodePath);
}

module.exports = { loadRustAddon };
