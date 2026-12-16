const fs = require('node:fs');
const path = require('node:path');
const { createReleaseZip, inspectDeterministicZip, releaseName } = require('./normalize-release-zip.js');

const ROOT = path.resolve(__dirname, '..');
const EXECUTABLE = 'tsukuru-agent.exe';
const REQUIRED_ENTRIES = Object.freeze(['LICENSE', 'NOTICE.md', 'THIRD-PARTY-NOTICES', EXECUTABLE]);
const ZIP_LIMIT = 15_000_000;
const UNPACKED_LIMIT = 30_000_000;

function requireDirectory(directory) {
  const stat = fs.lstatSync(directory);
  if (stat.isSymbolicLink() || !stat.isDirectory()) throw new Error('expected a regular directory: ' + directory);
}

function regularFile(file, limit) {
  const stat = fs.lstatSync(file);
  if (stat.isSymbolicLink() || !stat.isFile() || stat.size === 0 || stat.size >= limit) {
    throw new Error('invalid or oversized release file: ' + file);
  }
  return fs.readFileSync(file);
}

function releaseFiles(root) {
  const files = new Map();
  let total = 0;
  for (const name of REQUIRED_ENTRIES) {
    let data;
    if (name === EXECUTABLE) {
      data = regularFile(path.join(root, 'rust', 'target', 'release', name), UNPACKED_LIMIT);
      const pe = data.length >= 64 ? data.readUInt32LE(60) : 0;
      if (data.toString('latin1', 0, 2) !== 'MZ' || pe < 64 || pe + 4 > data.length
        || data.toString('latin1', pe, pe + 4) !== 'PE\0\0') {
        throw new Error('expected a Windows PE executable: ' + name);
      }
    } else {
      const content = regularFile(path.join(root, name), UNPACKED_LIMIT).toString('utf8');
      data = Buffer.from(content.replace(/\r\n?/g, '\n'));
    }
    total += data.length;
    if (total >= UNPACKED_LIMIT) throw new Error('unpacked CLI must be smaller than 30 MB');
    files.set(name, data);
  }
  return files;
}

// Build and inspect both artifacts before replacing a previous successful build.
// The staging and backup paths stay on the same volume as dist-cli.
function packageNativeCli(root = ROOT) {
  const version = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).version;
  const artifactName = releaseName(version);
  const files = releaseFiles(root);
  const bytes = createReleaseZip(files);
  if (bytes.length >= ZIP_LIMIT) throw new Error('release ZIP must be smaller than 15 MB');

  const output = path.join(root, 'dist-cli');
  const scratch = fs.mkdtempSync(path.join(root, '.dist-cli-'));
  const stage = path.join(scratch, 'stage');
  const previous = path.join(scratch, 'previous');
  const unpacked = path.join(stage, 'win-unpacked');
  let keepPrevious = false;
  try {
    fs.mkdirSync(unpacked, { recursive: true });
    for (const [name, data] of files) fs.writeFileSync(path.join(unpacked, name), data, { flag: 'wx' });
    const zip = path.join(stage, artifactName);
    fs.writeFileSync(zip, bytes, { flag: 'wx' });
    const result = inspectDeterministicZip(zip);
    if (fs.existsSync(output)) {
      requireDirectory(output);
      fs.renameSync(output, previous);
      keepPrevious = true;
    }
    try {
      fs.renameSync(stage, output);
    } catch (error) {
      if (keepPrevious) fs.renameSync(previous, output);
      keepPrevious = false;
      throw error;
    }
    keepPrevious = false;
    return { artifactName, ...result };
  } finally {
    if (!keepPrevious) fs.rmSync(scratch, { recursive: true, force: true, maxRetries: 3 });
  }
}

if (require.main === module) {
  try {
    const { artifactName, sha256 } = packageNativeCli();
    process.stdout.write('Native CLI packaged: ' + artifactName + ', SHA-256 ' + sha256 + '\n');
  } catch (error) {
    process.stderr.write('Native CLI packaging failed: ' + error.message + '\n');
    process.exitCode = 1;
  }
}

module.exports = {
  EXECUTABLE, REQUIRED_ENTRIES, UNPACKED_LIMIT, ZIP_LIMIT,
  packageNativeCli, regularFile, releaseFiles, releaseName, requireDirectory,
};
