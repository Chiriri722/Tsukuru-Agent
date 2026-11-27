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

function newestMtime(dirPath) {
  let newest = 0;
  if (!fs.existsSync(dirPath)) return newest;
  for (const entry of fs.readdirSync(dirPath, { withFileTypes: true })) {
    const full = path.join(dirPath, entry.name);
    if (entry.isDirectory()) {
      newest = Math.max(newest, newestMtime(full));
    } else if (entry.isFile()) {
      newest = Math.max(newest, fs.statSync(full).mtimeMs);
    }
  }
  return newest;
}

function loadRustAddon(packageName, libName = packageName.replaceAll('-', '_')) {
  const crateDir = path.join(appRoot, 'rust', packageName);
  const cdylibPath = path.join(targetReleaseDir, cdylibFilename(libName));
  const nodePath = path.join(targetReleaseDir, `${libName}.node`);

  const srcMtime = Math.max(
    newestMtime(path.join(crateDir, 'src')),
    fs.existsSync(path.join(crateDir, 'Cargo.toml')) ? fs.statSync(path.join(crateDir, 'Cargo.toml')).mtimeMs : 0,
  );
  const needsBuild = !fs.existsSync(cdylibPath)
    || !fs.existsSync(nodePath)
    || fs.statSync(nodePath).mtimeMs < srcMtime;

  if (needsBuild) {
    const build = spawnSync(
      'cargo',
      [
        'build',
        '--release',
        '--manifest-path',
        workspaceManifest,
        '--target-dir',
        napiTargetDir,
        '-p',
        packageName,
        '--features',
        'napi',
      ],
      { cwd: appRoot, encoding: 'utf8', windowsHide: true },
    );
    if (build.status !== 0) {
      throw new Error(`cargo build -p ${packageName} --features napi failed:\n${build.stderr || build.stdout}`);
    }
    const tmpNode = `${nodePath}.tmp-${process.pid}`;
    fs.copyFileSync(cdylibPath, tmpNode);
    fs.renameSync(tmpNode, nodePath);
  }

  return require(nodePath);
}

module.exports = { loadRustAddon };
