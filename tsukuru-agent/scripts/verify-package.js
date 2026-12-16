const { deflateSync } = require('node:zlib');
const crypto = require('node:crypto');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { createReleaseZip, inspectDeterministicZip } = require('./normalize-release-zip.js');
const {
  EXECUTABLE, REQUIRED_ENTRIES, UNPACKED_LIMIT, ZIP_LIMIT,
  regularFile, releaseFiles, releaseName, requireDirectory,
} = require('./package-native-cli.js');

const appRoot = path.resolve(__dirname, '..');
const repositoryUrl = 'https://github.com/Chiriri722/Tsukuru-Agent.git';

function collectPackageIssues({ packageJson, entries, artifactName, expectedVersion }) {
  const issues = [];
  const expectedArtifactName = releaseName(expectedVersion);
  if (packageJson.name !== 'tsukuru-agent') issues.push('package name must be tsukuru-agent');
  if (packageJson.version !== expectedVersion) issues.push('package version must be ' + expectedVersion);
  if (packageJson.repository?.url !== repositoryUrl) issues.push('package repository metadata is stale');
  if (artifactName !== expectedArtifactName) issues.push('artifact name must be ' + expectedArtifactName);
  for (const required of REQUIRED_ENTRIES) {
    if (!entries.includes(required)) issues.push('missing required entry: ' + required);
  }
  if (new Set(entries).size !== entries.length) issues.push('duplicate CLI package entries');
  for (const entry of entries) {
    if (/^exfiles(?:[\\/]|$)/i.test(entry)) issues.push('forbidden external binary in CLI core: ' + entry);
    else if (/^(?:\.build|dist|dist-cli|test)(?:[\\/]|$)/i.test(entry)) issues.push('forbidden output entry: ' + entry);
    else if (!REQUIRED_ENTRIES.includes(entry)) issues.push('unexpected CLI package entry: ' + entry);
  }
  return issues;
}

function parseSingleJson(stdout) {
  const trimmed = stdout.trim();
  if (!trimmed) throw new Error('packaged CLI stdout is empty');
  return JSON.parse(trimmed);
}

function runPackagedSmoke(executablePath, dependencies = {}) {
  const platform = dependencies.platform ?? process.platform;
  if (platform !== 'win32') return { skipped: true };
  const spawnProcess = dependencies.spawnProcess ?? spawnSync;
  const tempDirectory = path.resolve(dependencies.tempDirectory ?? os.tmpdir());
  const smokeRoot = fs.mkdtempSync(path.join(tempDirectory, 'tsukuru-package-smoke-'));
  if (path.dirname(path.resolve(smokeRoot)) !== tempDirectory
    || !path.basename(smokeRoot).startsWith('tsukuru-package-smoke-')) {
    throw new Error(`refusing unexpected packaged smoke root: ${smokeRoot}`);
  }

  let outcome;
  let operationError;
  try {
    const packRoot = path.join(smokeRoot, 'pack');
    const backupRoot = path.join(packRoot, 'Backup');
    const extractRoot = path.join(packRoot, 'Extract');
    fs.mkdirSync(backupRoot, { recursive: true });
    fs.mkdirSync(extractRoot, { recursive: true });
    const sourceText = 'Alice';
    const actors = [null, { id: 1, name: sourceText, classId: 0 }];
    fs.writeFileSync(path.join(backupRoot, 'Actors.json'), JSON.stringify(actors));
    fs.writeFileSync(path.join(packRoot, '.extracteddata'), deflateSync(JSON.stringify({ dat: { main: {
      'Actors.json': { data: { '0': { origin: 'Actors.json', val: '1.name', m: 1 } } },
    } } })));
    fs.writeFileSync(path.join(extractRoot, 'Actors.txt'), `${sourceText}\n`);
    fs.writeFileSync(path.join(extractRoot, 'manifest.json'), JSON.stringify({
      schemaVersion: 1,
      format: 'rpgmv',
      entries: [{
        id: 'Actors.json#1.name',
        sourceFile: 'Backup/Actors.json',
        dataPath: '1.name',
        extractFile: 'Actors.txt',
        lineStart: 0,
        lineEnd: 1,
        hash: crypto.createHash('sha256').update(sourceText).digest('hex'),
        encoding: 'utf8',
        nullTerminated: false,
      }],
    }));
    const successRequest = path.join(smokeRoot, 'success-request.json');
    fs.writeFileSync(successRequest, JSON.stringify({
      schemaVersion: 2,
      operation: 'verify',
      format: 'auto',
      projectPath: packRoot,
      profile: 'standard',
      options: { verifyDepth: 'deep' },
      patches: [],
    }));

    const execute = (requestPath, label) => {
      const result = spawnProcess(executablePath, ['run', '--request', requestPath], {
        cwd: smokeRoot,
        env: { SystemRoot: process.env.SystemRoot, TEMP: smokeRoot, TMP: smokeRoot, PATH: '' },
        encoding: 'utf8',
        windowsHide: true,
        timeout: 15_000,
        killSignal: 'SIGKILL',
      });
      if (result.error?.code === 'ETIMEDOUT') {
        throw new Error(`packaged CLI ${label} smoke timed out after 15000ms`);
      }
      if (result.error) throw result.error;
      return { result, response: parseSingleJson(result.stdout || '') };
    };

    const missingRequest = path.join(smokeRoot, '__missing-ci-request__.json');
    const failure = execute(missingRequest, 'failure');
    if (failure.result.status !== 1) {
      throw new Error(`packaged CLI failure smoke expected exit 1, received ${failure.result.status}`);
    }
    if (failure.response.ok !== false || failure.response.error?.code !== 'E_REQUEST_INVALID') {
      throw new Error(`packaged CLI returned an unexpected failure contract: ${failure.result.stdout}`);
    }

    const success = execute(successRequest, 'success');
    if (success.result.status !== 0) {
      throw new Error(`packaged CLI success smoke expected exit 0, received ${success.result.status}`);
    }
    if (success.response.ok !== true || success.response.format !== 'rpgmv'
      || success.response.validation?.entriesChecked !== 1
      || success.response.validation?.validEntries !== 1
      || success.response.validation?.invalidEntries !== 0) {
      throw new Error(`packaged CLI returned an unexpected success contract: ${success.result.stdout}`);
    }
    outcome = {
      skipped: false,
      success: { exitCode: success.result.status, entriesChecked: success.response.validation.entriesChecked },
      failure: { exitCode: failure.result.status, errorCode: failure.response.error.code },
    };
  } catch (error) {
    operationError = error;
  }

  let cleanupError;
  try {
    fs.rmSync(smokeRoot, { recursive: true, force: true, maxRetries: 3, retryDelay: 100 });
    if (fs.existsSync(smokeRoot)) cleanupError = new Error(`packaged smoke root remains: ${smokeRoot}`);
  } catch (error) {
    cleanupError = error;
  }
  if (operationError) {
    if (cleanupError) operationError.message += `; cleanup also failed: ${cleanupError.message}`;
    throw operationError;
  }
  if (cleanupError) throw cleanupError;
  return outcome;
}

function verifyFiles(root = appRoot) {
  const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
  const expectedVersion = JSON.parse(fs.readFileSync(path.join(root, 'version.json'), 'utf8')).version;
  const artifactName = releaseName(pkg.version);
  const output = path.join(root, 'dist-cli');
  const unpacked = path.join(output, 'win-unpacked');
  requireDirectory(output);
  requireDirectory(unpacked);
  const entries = fs.readdirSync(unpacked);
  const issues = collectPackageIssues({ packageJson: pkg, entries, artifactName, expectedVersion });
  if (issues.length > 0) throw new Error(issues.join('\n'));

  // Bind each unpacked file to the build inputs. Comparing canonical ZIP bytes
  // also rejects hidden members, altered headers, extra attributes and trailers.
  const expected = releaseFiles(root);
  for (const [name, bytes] of expected) {
    if (!regularFile(path.join(unpacked, name), UNPACKED_LIMIT).equals(bytes)) {
      throw new Error('unpacked file differs from the build: ' + name);
    }
  }
  const artifactPath = path.join(output, artifactName);
  if (!regularFile(artifactPath, ZIP_LIMIT).equals(createReleaseZip(expected))) {
    throw new Error('release ZIP differs from the canonical native CLI payload');
  }
  const deterministicZip = inspectDeterministicZip(artifactPath);
  return { artifactName, entries: entries.length, deterministicZip };
}

function verifyPackage() {
  const result = verifyFiles();
  const smoke = runPackagedSmoke(path.join(appRoot, 'dist-cli', 'win-unpacked', EXECUTABLE));
  return { ...result, smoke };
}

if (require.main === module) {
  try {
    const result = verifyPackage();
    const smoke = result.smoke.skipped
      ? 'skipped-non-windows'
      : `ok/exit${result.smoke.success.exitCode},${result.smoke.failure.errorCode}/exit${result.smoke.failure.exitCode}`;
    process.stdout.write(`package verification OK: ${result.artifactName}, ${result.entries} entries, smoke=${smoke}\n`);
  } catch (error) {
    process.stderr.write(`package verification failed:\n${error.message}\n`);
    process.exitCode = 1;
  }
}

module.exports = { REQUIRED_ENTRIES, collectPackageIssues, runPackagedSmoke, verifyFiles, verifyPackage };
