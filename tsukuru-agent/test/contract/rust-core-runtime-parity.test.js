const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const asar = require('@electron/asar');
const { NtExecutable, NtExecutableResource } = require('resedit');

const { loadRustAddon } = require('../../scripts/load-rust-addon.js');
const {
  calculateAsarHeaderSha256,
  findElectronExecutables,
  inspectElectronFuses,
  inspectWindowsAsarIntegrity,
  inspectWindowsSignature,
  normalizeAuthenticodeStatus,
  appendBounded,
} = require('../../.build/app/src/core/runtimeDiagnostics.js');
const {
  readRpgTranslationPack,
  rpgPackInputPaths,
} = require('../../.build/app/src/core/rpgTranslationPack.js');
const { sha256File } = require('../../.build/app/src/core/container/fileSystemPolicy.js');

const rust = loadRustAddon('core-runtime-rs');
const appRoot = path.resolve(__dirname, '..', '..');

function makeMinimalPeWithIntegrity(targetExePath, integrityRecords) {
  const donorExe = process.execPath;
  const exe = NtExecutable.from(fs.readFileSync(donorExe), { ignoreCert: true });
  const res = NtExecutableResource.from(exe, true);
  if (integrityRecords !== null) {
    res.entries.push({
      type: 'INTEGRITY',
      id: 'ELECTRONASAR',
      lang: 1033,
      codepage: 1200,
      bin: Buffer.from(JSON.stringify(integrityRecords), 'utf8'),
    });
    res.outputResource(exe);
  }
  fs.writeFileSync(targetExePath, Buffer.from(exe.generate()));
}

test('core-runtime-rs matches Node Electron fuse scanner, ASAR header SHA-256, pelite PE integrity, and Authenticode', async () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-rust-rt-'));
  try {
    // 1. Build a real ASAR archive and verify header SHA-256 parity.
    const asarSrc = path.join(tmp, 'src');
    fs.mkdirSync(asarSrc, { recursive: true });
    fs.writeFileSync(path.join(asarSrc, 'package.json'), JSON.stringify({ name: 'rt', main: 'index.js' }));
    fs.writeFileSync(path.join(asarSrc, 'index.js'), 'module.exports = 1;\n');
    const archivePath = path.join(tmp, 'app.asar');
    await asar.createPackage(asarSrc, archivePath);

    const jsHeaderSha = calculateAsarHeaderSha256(archivePath);
    const rsHeaderSha = JSON.parse(rust.calculateAsarHeaderSha256Json(archivePath));
    assert.equal(rsHeaderSha.ok, true);
    assert.equal(rsHeaderSha.value, jsHeaderSha);

    const jsFileSha = sha256File(archivePath);
    const rsFileSha = JSON.parse(rust.sha256FileStreamJson(archivePath));
    assert.equal(rsFileSha.ok, true);
    assert.equal(rsFileSha.value, jsFileSha);

    // 2. Test pure-Rust fuse wire scanner against real Electron exe (if installed) + synthetic binary.
    const electronExe = path.join(appRoot, 'node_modules', 'electron', 'dist', process.platform === 'win32' ? 'electron.exe' : 'electron');
    if (fs.existsSync(electronExe)) {
      const jsFuses = await inspectElectronFuses(electronExe);
      const rsFuses = JSON.parse(rust.inspectElectronFusesJson(electronExe));
      assert.deepEqual(rsFuses, jsFuses);
    }

    const fakeFuseExe = path.join(tmp, 'fake-fuse.exe');
    const sentinel = Buffer.from('dL7pKGdnNz796PbbjQWNKmHXBZaB9tsX', 'ascii');
    fs.writeFileSync(
      fakeFuseExe,
      Buffer.concat([Buffer.alloc(128), sentinel, Buffer.from([1, 8, 49, 48, 48, 48, 49, 114, 48, 144])]),
    );
    const jsSyntheticFuses = await inspectElectronFuses(fakeFuseExe);
    const rsSyntheticFuses = JSON.parse(rust.inspectElectronFusesJson(fakeFuseExe));
    assert.deepEqual(rsSyntheticFuses, jsSyntheticFuses);

    // 3. Test pelite PE32/PE32+ INTEGRITY/ELECTRONASAR matched, mismatch, and absent parity on Windows PE.
    if (process.platform === 'win32') {
      const matchedExe = path.join(tmp, 'matched.exe');
      makeMinimalPeWithIntegrity(matchedExe, [{ file: 'resources\\app.asar', alg: 'SHA256', value: jsHeaderSha }]);
      assert.deepEqual(
        JSON.parse(rust.inspectWindowsAsarIntegrityJson(matchedExe, archivePath, 'resources\\app.asar')),
        inspectWindowsAsarIntegrity(matchedExe, archivePath, 'resources\\app.asar'),
      );

      const mismatchExe = path.join(tmp, 'mismatch.exe');
      makeMinimalPeWithIntegrity(mismatchExe, [{ file: 'resources\\app.asar', alg: 'SHA256', value: '0'.repeat(64) }]);
      assert.deepEqual(
        JSON.parse(rust.inspectWindowsAsarIntegrityJson(mismatchExe, archivePath, 'resources\\app.asar')),
        inspectWindowsAsarIntegrity(mismatchExe, archivePath, 'resources\\app.asar'),
      );

      const absentExe = path.join(tmp, 'absent.exe');
      makeMinimalPeWithIntegrity(absentExe, null);
      assert.deepEqual(
        JSON.parse(rust.inspectWindowsAsarIntegrityJson(absentExe, archivePath, 'resources\\app.asar')),
        inspectWindowsAsarIntegrity(absentExe, archivePath, 'resources\\app.asar'),
      );

      // Authenticode parity on unsigned generated exe
      const jsSig = inspectWindowsSignature(absentExe);
      const rsSig = JSON.parse(rust.inspectWindowsSignatureJson(absentExe));
      assert.equal(rsSig.status, jsSig.status);
      assert.equal(rsSig.trusted, jsSig.trusted);
    }

    // 4. Executable discovery + status normalization + bounded append parity
    const exeDir = path.join(tmp, 'exes');
    fs.mkdirSync(exeDir, { recursive: true });
    fs.writeFileSync(path.join(exeDir, 'Update.exe'), 'skip');
    fs.writeFileSync(path.join(exeDir, 'Game.exe'), 'larger-exe-bytes');
    fs.writeFileSync(path.join(exeDir, 'Helper.exe'), 'small');
    assert.deepEqual(
      JSON.parse(rust.findElectronExecutablesJson(exeDir)),
      findElectronExecutables(exeDir),
    );
    for (const raw of ['Valid', 'NotSigned', 'HashMismatch', 'NotTrusted', 'UnknownError']) {
      assert.equal(rust.normalizeAuthenticodeStatusNapi(raw), normalizeAuthenticodeStatus(raw));
    }
    assert.equal(
      rust.appendBoundedNapi('hello', Buffer.from(' world'), 8),
      appendBounded('hello', Buffer.from(' world'), 8),
    );
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('core-runtime-rs matches Node atomic staging, WorkspaceTransaction, profile validation, and rpgTranslationPack', () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-rust-tx-'));
  try {
    const outDir = path.join(tmp, 'published');
    const commit1 = JSON.parse(rust.workspaceTransactionCommitSampleJson(outDir, false, 'a.txt', 'hello'));
    assert.equal(commit1.ok, true);
    assert.equal(fs.readFileSync(path.join(outDir, 'a.txt'), 'utf8'), 'hello');

    // Without force, existing output fails with E_OUTPUT_CONFLICT
    const conflict = JSON.parse(rust.workspaceTransactionCommitSampleJson(outDir, false, 'a.txt', 'v2'));
    assert.equal(conflict.ok, false);
    assert.equal(conflict.error.code, 'E_OUTPUT_CONFLICT');

    // With force, atomically replaces output and cleans staging/backup
    const commit2 = JSON.parse(rust.workspaceTransactionCommitSampleJson(outDir, true, 'b.txt', 'v2'));
    assert.equal(commit2.ok, true);
    assert.equal(fs.readFileSync(path.join(outDir, 'b.txt'), 'utf8'), 'v2');
    assert.equal(fs.existsSync(path.join(outDir, 'a.txt')), false);

    // Launch package metadata validation
    assert.equal(
      JSON.parse(rust.validateLaunchPackageMetadataJson(Buffer.from(JSON.stringify({ name: 'ok', main: 'main.js' })))).ok,
      true,
    );
    assert.equal(
      JSON.parse(rust.validateLaunchPackageMetadataJson(Buffer.from(JSON.stringify({ name: 'ok', type: 'module', main: 'main.js' })))).ok,
      false,
    );

    // rpgTranslationPack parity + tamper detection
    const packDir = path.join(tmp, 'pack');
    fs.mkdirSync(path.join(packDir, 'Backup'), { recursive: true });
    fs.writeFileSync(path.join(packDir, 'Backup', 'Actors.json'), '[null]');
    fs.writeFileSync(path.join(packDir, '.extracteddata'), 'data');
    const imm = [
      { path: '.extracteddata', sha256: sha256File(path.join(packDir, '.extracteddata')) },
      { path: 'Backup/Actors.json', sha256: sha256File(path.join(packDir, 'Backup', 'Actors.json')) },
    ];
    fs.writeFileSync(path.join(packDir, '.tsukuru-rpg-pack.json'), JSON.stringify({
      schemaVersion: 1,
      kind: 'rpg-translation-pack',
      engine: 'rpgmv',
      extraction: {},
      source: { type: 'directory', engineRoot: 'www', inputs: [{ path: 'www/data/Actors.json', sha256: imm[1].sha256 }] },
      immutable: imm,
    }));

    const jsPack = readRpgTranslationPack(packDir);
    const rsPack = JSON.parse(rust.readRpgTranslationPackJson(packDir));
    assert.equal(rsPack.ok, true);
    assert.deepEqual(rsPack.value, jsPack);

    const entries = ['www/data/Actors.json', 'www/data/System.json', 'www/js/plugins.js'];
    const jsInputs = rpgPackInputPaths({ type: 'directory', engine: { type: 'rpgmv', root: 'www' }, entries }, { ext_plugin: true });
    const rsInputs = JSON.parse(rust.rpgPackInputPathsJson('directory', 'rpgmv', 'www', JSON.stringify(entries), JSON.stringify({ ext_plugin: true })));
    assert.equal(rsInputs.ok, true);
    assert.deepEqual(rsInputs.value, jsInputs);

    fs.writeFileSync(path.join(packDir, 'Backup', 'Actors.json'), '[null,{"tampered":true}]');
    const rsTamper = JSON.parse(rust.readRpgTranslationPackJson(packDir));
    assert.equal(rsTamper.ok, false);
    assert.equal(rsTamper.error.code, 'E_SOURCE_CHANGED');

    // Regression: malformed JSON inputs to NAPI bridge must return ok=false, never silently no-op
    assert.equal(JSON.parse(rust.atomicWriteFilesJson('{invalid')).ok, false);
    assert.equal(JSON.parse(rust.atomicWriteFilesJson(JSON.stringify([{ file: path.join(tmp, 'x.txt'), data: 123 }]))).ok, false);
    assert.equal(JSON.parse(rust.replaceArtifactGroupJson(tmp, tmp, '{invalid')).ok, false);
    assert.equal(JSON.parse(rust.rpgPackInputPathsJson('directory', 'rpgmv', 'www', '{invalid', '{}')).ok, false);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});
