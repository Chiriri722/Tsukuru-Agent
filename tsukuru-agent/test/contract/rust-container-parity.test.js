const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const AdmZip = require('adm-zip');
const asar = require('@electron/asar');

const { loadRustAddon } = require('../../scripts/load-rust-addon');
const archivePolicy = require('../../.build/app/src/core/container/archivePolicy.js');
const engineDetection = require('../../.build/app/src/core/container/engineDetection.js');
const nwAppended = require('../../.build/app/src/core/container/nwjsAppendedZip.js');
const container = require('../../.build/app/src/core/container.js');
const provenance = require('../../.build/app/src/core/container/provenance.js');

const rust = loadRustAddon('container-rs');

function parseOk(raw) {
  const parsed = JSON.parse(raw);
  assert.equal(parsed.ok, true, `expected ok=true, got: ${raw}`);
  return parsed.value;
}

function parseErr(raw) {
  const parsed = JSON.parse(raw);
  assert.equal(parsed.ok, false, `expected ok=false, got: ${raw}`);
  return parsed.error;
}

function makeTemp(prefix) {
  return fs.mkdtempSync(path.join(os.tmpdir(), `tsukuru-container-parity-${prefix}-`));
}

function buildRawAsar(headerObj, payload) {
  const jsonBuf = Buffer.from(JSON.stringify(headerObj), 'utf8');
  const unaligned = 4 + jsonBuf.length;
  const aligned = (unaligned + 3) & ~3;
  const pad = aligned - unaligned;
  const headerSize = aligned + 4;
  const out = Buffer.alloc(16 + jsonBuf.length + pad + payload.length);
  out.writeUInt32LE(4, 0);
  out.writeUInt32LE(headerSize, 4);
  out.writeUInt32LE(aligned, 8);
  out.writeUInt32LE(jsonBuf.length, 12);
  jsonBuf.copy(out, 16);
  payload.copy(out, 16 + jsonBuf.length + pad);
  return out;
}

function buildSyntheticPe(signed) {
  const pe = Buffer.alloc(512, 0);
  pe[0] = 0x4d; // M
  pe[1] = 0x5a; // Z
  pe.writeUInt32LE(0x80, 0x3c);
  pe.writeUInt32LE(0x00004550, 0x80); // PE\0\0
  pe.writeUInt16LE(240, 0x80 + 20);
  const opt = 0x80 + 24;
  pe.writeUInt16LE(0x20b, opt); // PE32+
  pe.writeUInt32LE(16, opt + 108);
  if (signed) {
    const certDir = opt + 112 + 4 * 8;
    pe.writeUInt32LE(400, certDir);
    pe.writeUInt32LE(64, certDir + 4);
  }
  return pe;
}

function normalizeForComparison(info) {
  return {
    type: info.type,
    rootPath: path.resolve(info.rootPath),
    archivePath: info.archivePath ? path.resolve(info.archivePath) : null,
    unpackedPath: info.unpackedPath ? path.resolve(info.unpackedPath) : null,
    packagePath: info.packagePath
      ? (path.isAbsolute(info.packagePath) ? path.resolve(info.packagePath) : info.packagePath)
      : null,
    engine: info.engine,
    entries: [...info.entries].sort(),
    archive: info.archive
      ? {
          path: path.resolve(info.archive.path),
          entries: [...info.archive.entries].sort(),
          fileEntries: [...info.archive.fileEntries].sort(),
          fileCount: info.archive.fileCount,
          directoryCount: info.archive.directoryCount,
          totalBytes: info.archive.totalBytes,
          sha256: info.archive.sha256,
          integrity: info.archive.integrity,
          invalidEntryCount: info.archive.invalidEntryCount,
          unsafeLinkCount: info.archive.unsafeLinkCount,
          unpackedEntries: [...info.archive.unpackedEntries].sort(),
          appendedZip: info.archive.appendedZip ?? null,
        }
      : null,
  };
}

test('container-rs matches Node archivePolicy and engineDetection across traversal, collisions, and wrappers', () => {
  const samplePaths = [
    'data/Actors.json',
    '\\js\\rmmz_core.js',
    '/leading/slash.txt',
    '../escape.txt',
    'a/../b.txt',
    'a/./b.txt',
    'C:/Windows/win.ini',
    'bad\0null.txt',
    'trailing-space /file.txt',
    'trailing-dot./file.txt',
    'dir//double.txt',
    'cafe\u0301/file.txt',
    'caf\u00e9/FILE.txt',
    'a'.repeat(256),
    'x/'.repeat(2100) + 'a',
  ];

  for (const sample of samplePaths) {
    assert.equal(
      rust.normalizeArchiveEntryNapi(sample),
      archivePolicy.normalizeArchiveEntry(sample),
      `normalizeArchiveEntry mismatch on ${JSON.stringify(sample)}`,
    );
    assert.equal(
      rust.archiveEntryCollisionKeyNapi(sample),
      archivePolicy.archiveEntryCollisionKey(sample),
      `archiveEntryCollisionKey mismatch on ${JSON.stringify(sample)}`,
    );
    assert.equal(
      rust.isUnsafeArchiveEntryNapi(sample),
      archivePolicy.isUnsafeArchiveEntry(sample),
      `isUnsafeArchiveEntry mismatch on ${JSON.stringify(sample)}`,
    );
  }

  const entrySets = [
    ['data/Actors.json', 'js/rmmz_core.js'],
    ['data/Actors.json', 'DATA/actors.json'],
    ['cafe\u0301/a.txt', 'caf\u00e9/a.txt'],
    ['../evil.txt'],
  ];
  for (const set of entrySets) {
    let nodeOk = true;
    try {
      archivePolicy.assertSafeArchiveEntries(set);
    } catch {
      nodeOk = false;
    }
    const rustRes = JSON.parse(rust.assertSafeArchiveEntriesJson(JSON.stringify(set)));
    assert.equal(rustRes.ok, nodeOk, `assertSafeArchiveEntries mismatch for ${JSON.stringify(set)}`);
  }

  const engineCases = [
    ['package.json', 'ElectronForMZ.js', 'www/js/rmmz_core.js', 'www/data/Actors.json', 'www/js/plugins/Live2D.js', 'www/effekseer/fx.efk'],
    ['project/data/System.json', 'project/index.html'],
    ['game/Data.wolf', 'game/map001.mps'],
    ['app/data/scenario/first.ks', 'app/index.html'],
    ['package.json', 'gdjs/runtime.js', 'code0.js'],
    ['readme.txt'],
  ];
  for (const entries of engineCases) {
    const jsRoot = engineDetection.findNestedEngineRoot(entries);
    const rsRoot = rust.findNestedEngineRootJson(JSON.stringify(entries));
    assert.equal(rsRoot, jsRoot);
    const jsEngine = engineDetection.detectContainerEngine(entries, jsRoot);
    const rsEngine = JSON.parse(rust.detectContainerEngineJson(JSON.stringify(entries), rsRoot));
    assert.deepEqual(rsEngine, jsEngine);
  }
});

test('container-rs matches Node electron-asar inspect, unpacked preservation, extract, pack, and @electron/asar cross-check', async () => {
  const root = makeTemp('asar');
  try {
    const src = path.join(root, 'src');
    fs.mkdirSync(path.join(src, 'www', 'js'), { recursive: true });
    fs.mkdirSync(path.join(src, 'www', 'data'), { recursive: true });
    fs.mkdirSync(path.join(src, 'native'), { recursive: true });
    fs.writeFileSync(path.join(src, 'package.json'), JSON.stringify({ name: 'mz-asar', main: 'www/index.html' }));
    fs.writeFileSync(path.join(src, 'ElectronForMZ.js'), '// wrapper');
    fs.writeFileSync(path.join(src, 'www', 'index.html'), '<!doctype html>');
    fs.writeFileSync(path.join(src, 'www', 'js', 'rmmz_core.js'), '// mz core');
    fs.writeFileSync(path.join(src, 'www', 'data', 'Actors.json'), JSON.stringify([null, { id: 1, name: 'Alice' }]));
    fs.writeFileSync(path.join(src, 'native', 'addon.bin'), Buffer.from([1, 2, 3, 4, 5, 6, 7, 8]));

    const appDir = path.join(root, 'app');
    fs.mkdirSync(path.join(appDir, 'resources', 'extra'), { recursive: true });
    fs.writeFileSync(path.join(appDir, 'resources', 'extra', 'note.txt'), 'external-resource');
    const archivePath = path.join(appDir, 'resources', 'app.asar');
    await asar.createPackageWithOptions(src, archivePath, { unpack: '**/native/**' });

    const nodeInfo = container.inspectContainer(appDir);
    const rustInfo = parseOk(rust.inspectContainerJson(appDir, null));
    assert.deepEqual(normalizeForComparison(rustInfo), normalizeForComparison(nodeInfo));
    assert.deepEqual(rustInfo.archive.unpackedEntries, ['native/addon.bin']);

    const rustStaging = path.join(root, 'rust-staging');
    parseOk(rust.extractContainerJson(JSON.stringify(rustInfo), rustStaging));
    assert.deepEqual(
      fs.readFileSync(path.join(rustStaging, 'native', 'addon.bin')),
      Buffer.from([1, 2, 3, 4, 5, 6, 7, 8]),
    );
    fs.writeFileSync(
      path.join(rustStaging, 'www', 'data', 'Actors.json'),
      JSON.stringify([null, { id: 1, name: '앨리스' }]),
    );

    const outDir = path.join(root, 'output');
    const repackedAsar = path.join(outDir, 'resources', 'app.asar');
    parseOk(rust.packContainerJson(JSON.stringify(rustInfo), rustStaging, repackedAsar));

    // Cross-check Rust-packed ASAR with @electron/asar and Node inspectContainer
    const rawHeader = asar.getRawHeader(repackedAsar);
    assert.ok(rawHeader.header.files.native.unpacked === true);
    assert.ok(rawHeader.header.files.native.files['addon.bin'].unpacked === true);
    assert.equal(fs.existsSync(path.join(`${repackedAsar}.unpacked`, 'native', 'addon.bin')), true);
    const nodeRepacked = container.verifyContainerOutput(repackedAsar, ['package.json', 'www/data/Actors.json', 'native/addon.bin']);
    const rustRepacked = parseOk(
      rust.verifyContainerOutputJson(repackedAsar, JSON.stringify(['package.json', 'www/data/Actors.json', 'native/addon.bin'])),
    );
    assert.deepEqual(normalizeForComparison(rustRepacked), normalizeForComparison(nodeRepacked));
    assert.equal(nodeRepacked.archive.integrity, 'present');

    // Verify @electron/asar can extract Rust-packed ASAR cleanly
    const verifyExtract = path.join(root, 'asar-extract-check');
    asar.extractAll(repackedAsar, verifyExtract);
    assert.deepEqual(
      JSON.parse(fs.readFileSync(path.join(verifyExtract, 'www', 'data', 'Actors.json'), 'utf8')),
      [null, { id: 1, name: '앨리스' }],
    );

    // Copy external resources
    const extOut = path.join(root, 'ext-out');
    parseOk(rust.copyExternalResourcesJson(JSON.stringify(rustInfo), extOut));
    assert.equal(fs.readFileSync(path.join(extOut, 'resources', 'extra', 'note.txt'), 'utf8'), 'external-resource');
    assert.equal(fs.existsSync(path.join(extOut, 'resources', 'app.asar')), false);
    assert.equal(fs.existsSync(path.join(extOut, 'resources', 'app.asar.unpacked', 'native', 'addon.bin')), true);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('container-rs matches Node malformed ASAR safe-subset extract and rejects overflow, traversal, and symlinks', async () => {
  const root = makeTemp('asar-malformed');
  try {
    const inputDir = path.join(root, 'input');
    fs.mkdirSync(inputDir, { recursive: true });
    const payload = Buffer.from('{"name":"safe-subset"}', 'utf8');
    const malformedAsar = path.join(inputDir, 'malformed.asar');
    fs.writeFileSync(
      malformedAsar,
      buildRawAsar(
        {
          files: {
            'package.json': { size: payload.length, offset: '0' },
            'overflow.bin': { size: 9007199254740991, offset: '99999' },
            '../escape.txt': { size: 1, offset: '0' },
          },
        },
        payload,
      ),
    );

    const nodeInfo = container.inspectContainer(malformedAsar);
    const rustInfo = parseOk(rust.inspectContainerJson(malformedAsar, null));
    assert.deepEqual(normalizeForComparison(rustInfo), normalizeForComparison(nodeInfo));
    assert.equal(rustInfo.archive.invalidEntryCount, 2);
    assert.ok(rustInfo.engine.features.includes('asar-invalid-metadata'));

    const staging = path.join(root, 'staging');
    parseOk(rust.extractContainerJson(JSON.stringify(rustInfo), staging));
    assert.equal(fs.readFileSync(path.join(staging, 'package.json'), 'utf8'), '{"name":"safe-subset"}');
    assert.equal(fs.existsSync(path.join(staging, 'overflow.bin')), false);

    // Symlink inside ASAR
    const linkAsar = path.join(inputDir, 'symlink.asar');
    fs.writeFileSync(
      linkAsar,
      buildRawAsar(
        {
          files: {
            'package.json': { size: payload.length, offset: '0' },
            'evil-link': { link: 'package.json' },
          },
        },
        payload,
      ),
    );
    const nodeLink = container.inspectContainer(linkAsar);
    const rustLink = parseOk(rust.inspectContainerJson(linkAsar, null));
    assert.deepEqual(normalizeForComparison(rustLink), normalizeForComparison(nodeLink));
    assert.equal(rustLink.archive.unsafeLinkCount, 1);
    assert.ok(rustLink.engine.features.includes('asar-symbolic-links'));
    parseErr(rust.extractContainerJson(JSON.stringify(rustLink), path.join(root, 'link-staging')));

    // Crafted ASAR with non-standard size_pickle_len (8 != 4) must be rejected
    const badSizePickle = buildRawAsar({ files: { 'package.json': { size: payload.length, offset: '0' } } }, payload);
    badSizePickle.writeUInt32LE(8, 0);
    const badPickleAsar = path.join(inputDir, 'bad-pickle.asar');
    fs.writeFileSync(badPickleAsar, badSizePickle);
    parseErr(rust.inspectContainerJson(badPickleAsar, null));

    // ASAR header keys containing literal '/' or '\' must be flagged invalid, never stripped into valid entries
    const sepKeyAsar = path.join(inputDir, 'sep-key.asar');
    fs.writeFileSync(
      sepKeyAsar,
      buildRawAsar(
        {
          files: {
            '/package.json': { size: payload.length, offset: '0' },
            'a\\b.txt': { size: payload.length, offset: '0' },
          },
        },
        payload,
      ),
    );
    const rustSep = parseOk(rust.inspectContainerJson(sepKeyAsar, null));
    assert.deepEqual(rustSep.archive.entries, []);
    assert.equal(rustSep.archive.invalidEntryCount, 2);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('container-rs matches Node nwjs ZIP inspect, deterministic repack, zip-slip and unix symlink traps, and limits', () => {
  const root = makeTemp('nwjs-zip');
  try {
    const inputDir = path.join(root, 'input');
    fs.mkdirSync(inputDir, { recursive: true });
    const pkgPath = path.join(inputDir, 'package.nw');
    const zip = new AdmZip();
    zip.addFile('package.json', Buffer.from('{"name":"nw-demo","main":"index.html"}'));
    zip.addFile('index.html', Buffer.from('<!doctype html>'));
    zip.addFile('js/rmmz_core.js', Buffer.from('// core'));
    zip.addFile('data/Actors.json', Buffer.from('[null,{"id":1,"name":"Hero"}]'));
    zip.writeZip(pkgPath);

    const nodeInfo = container.inspectContainer(pkgPath);
    const rustInfo = parseOk(rust.inspectContainerJson(pkgPath, null));
    assert.deepEqual(normalizeForComparison(rustInfo), normalizeForComparison(nodeInfo));

    const staging = path.join(root, 'staging');
    parseOk(rust.extractContainerJson(JSON.stringify(rustInfo), staging));
    fs.writeFileSync(path.join(staging, 'data', 'Actors.json'), '[null,{"id":1,"name":"영웅"}]');

    const outA = path.join(root, 'out-a', 'package.nw');
    const outB = path.join(root, 'out-b', 'package.nw');
    parseOk(rust.packContainerJson(JSON.stringify(rustInfo), staging, outA));
    parseOk(rust.packContainerJson(JSON.stringify(rustInfo), staging, outB));

    // Byte-for-byte deterministic ZIP output
    assert.deepEqual(fs.readFileSync(outA), fs.readFileSync(outB));

    // Cross-check Rust-packed ZIP via AdmZip + Node inspectContainer
    const nodeRepacked = container.inspectContainer(outA);
    assert.equal(nodeRepacked.type, 'nwjs-package');
    assert.equal(nodeRepacked.archive.invalidEntryCount, 0);
    const adm = new AdmZip(outA);
    assert.equal(adm.readAsText('data/Actors.json'), '[null,{"id":1,"name":"영웅"}]');
    const firstEntry = adm.getEntry('package.json');
    assert.equal(firstEntry.header.time.getFullYear(), 2000);

    // Hostile ZIP: zip-slip + Unix symlink (0o120777)
    const hostilePath = path.join(inputDir, 'hostile.nw');
    const hostile = new AdmZip();
    hostile.addFile('package.json', Buffer.from('{}'));
    const evilEntry = hostile.addFile('placeholder.txt', Buffer.from('escape'));
    evilEntry.entryName = '../evil.txt';
    const symEntry = hostile.addFile('sym.txt', Buffer.from('package.json'));
    symEntry.attr = (0o120777 << 16) >>> 0;
    hostile.writeZip(hostilePath);

    const nodeHostile = container.inspectContainer(hostilePath);
    const rustHostile = parseOk(rust.inspectContainerJson(hostilePath, null));
    assert.deepEqual(normalizeForComparison(rustHostile), normalizeForComparison(nodeHostile));
    assert.equal(rustHostile.archive.invalidEntryCount, 2);
    assert.equal(rustHostile.archive.unsafeLinkCount, 1);
    parseErr(rust.extractContainerJson(JSON.stringify(rustHostile), path.join(root, 'hostile-staging')));

    // Regression: gap bytes between Central Directory and EOCD must not bypass DOS-attributed Unix symlink detection
    const rawHostile = fs.readFileSync(hostilePath);
    const eocdOff = rawHostile.lastIndexOf(Buffer.from([0x50, 0x4b, 0x05, 0x06]));
    assert.ok(eocdOff > 0);
    const gapZipPath = path.join(inputDir, 'gap-hostile.nw');
    fs.writeFileSync(
      gapZipPath,
      Buffer.concat([rawHostile.subarray(0, eocdOff), Buffer.from('PADDING'), rawHostile.subarray(eocdOff)]),
    );
    const rustGap = parseOk(rust.inspectContainerJson(gapZipPath, null));
    assert.equal(rustGap.archive.unsafeLinkCount, 1);
    parseErr(rust.extractContainerJson(JSON.stringify(rustGap), path.join(root, 'gap-staging')));

    // Limits enforcement
    const limitErr = parseErr(rust.inspectContainerJson(pkgPath, JSON.stringify({ maxFiles: 1 })));
    assert.match(limitErr, /제한 초과/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('container-rs matches Node directory-form package.nw exact SHA-256 digest and PE-appended ZIP unsigned and signed behavior', () => {
  const root = makeTemp('nwjs-dir-pe');
  try {
    // 1. Directory-form package.nw/
    const dirGame = path.join(root, 'dir-game');
    const dirPkg = path.join(dirGame, 'package.nw');
    fs.mkdirSync(path.join(dirPkg, 'js'), { recursive: true });
    fs.mkdirSync(path.join(dirPkg, 'data'), { recursive: true });
    fs.writeFileSync(path.join(dirPkg, 'package.json'), '{"name":"dir-nw"}');
    fs.writeFileSync(path.join(dirPkg, 'index.html'), '<html></html>');
    fs.writeFileSync(path.join(dirPkg, 'js', 'rmmz_core.js'), '// mz');
    fs.writeFileSync(path.join(dirPkg, 'data', 'Actors.json'), '[null]');
    fs.writeFileSync(path.join(dirPkg, 'data', 'alpha.json'), '{}');
    fs.writeFileSync(path.join(dirPkg, 'data', 'Beta.json'), '{}');

    const nodeDirInfo = container.inspectContainer(dirGame);
    const rustDirInfo = parseOk(rust.inspectContainerJson(dirGame, null));
    assert.equal(rustDirInfo.archive.sha256, nodeDirInfo.archive.sha256);
    assert.deepEqual(rustDirInfo.archive.entries, nodeDirInfo.archive.entries);
    assert.deepEqual(normalizeForComparison(rustDirInfo), normalizeForComparison(nodeDirInfo));

    const dirStaging = path.join(root, 'dir-staging');
    parseOk(rust.extractContainerJson(JSON.stringify(rustDirInfo), dirStaging));
    const dirOut = path.join(root, 'dir-out', 'package.nw');
    parseOk(rust.packContainerJson(JSON.stringify(rustDirInfo), dirStaging, dirOut));
    assert.equal(container.inspectContainer(dirOut).archive.sha256, nodeDirInfo.archive.sha256);

    // 2. PE-appended ZIP (unsigned & signed)
    const pureZip = new AdmZip();
    pureZip.addFile('package.json', Buffer.from('{"name":"pe-nw"}'));
    pureZip.addFile('js/rmmz_core.js', Buffer.from('// core'));
    pureZip.addFile('data/Actors.json', Buffer.from('[null]'));
    const zipBuf = pureZip.toBuffer();

    const unsignedDir = path.join(root, 'pe-unsigned');
    fs.mkdirSync(unsignedDir, { recursive: true });
    const unsignedExe = path.join(unsignedDir, 'Game.exe');
    fs.writeFileSync(unsignedExe, Buffer.concat([buildSyntheticPe(false), zipBuf]));

    const nodePeLayout = nwAppended.inspectNwAppendedZip(unsignedExe);
    const rustPeLayout = JSON.parse(rust.inspectNwAppendedZipJson(unsignedExe));
    assert.deepEqual(rustPeLayout, nodePeLayout);

    const nodePeInfo = container.inspectContainer(unsignedDir);
    const rustPeInfo = parseOk(rust.inspectContainerJson(unsignedDir, null));
    assert.deepEqual(normalizeForComparison(rustPeInfo), normalizeForComparison(nodePeInfo));

    const peStaging = path.join(root, 'pe-staging');
    parseOk(rust.extractContainerJson(JSON.stringify(rustPeInfo), peStaging));
    fs.writeFileSync(path.join(peStaging, 'data', 'Actors.json'), '[null,{"name":"Patched"}]');
    const repackedExe = path.join(root, 'pe-out', 'Game.exe');
    parseOk(rust.packContainerJson(JSON.stringify(rustPeInfo), peStaging, repackedExe));

    const repackedNodeInfo = container.inspectContainer(repackedExe);
    assert.equal(repackedNodeInfo.archive.appendedZip.prefixSha256, nodePeLayout.prefixSha256);
    assert.equal(repackedNodeInfo.archive.appendedZip.safeToRepack, true);

    // Signed PE-appended ZIP
    const signedDir = path.join(root, 'pe-signed');
    fs.mkdirSync(signedDir, { recursive: true });
    const signedExe = path.join(signedDir, 'SignedGame.exe');
    fs.writeFileSync(signedExe, Buffer.concat([buildSyntheticPe(true), zipBuf]));
    assert.deepEqual(
      JSON.parse(rust.inspectNwAppendedZipJson(signedExe)),
      nwAppended.inspectNwAppendedZip(signedExe),
    );
    const signedInfo = parseOk(rust.inspectContainerJson(signedExe, null));
    assert.ok(signedInfo.engine.features.includes('nwjs-appended-zip-authenticode-present'));
    const signedErr = parseErr(rust.extractContainerJson(JSON.stringify(signedInfo), path.join(root, 'signed-staging')));
    assert.match(signedErr, /Authenticode|재패키징/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('container-rs matches Node directory container and .tsukuru-container.json provenance creation, validation, and tamper rejection', async () => {
  const root = makeTemp('dir-prov');
  try {
    // Plain directory container
    const plain = path.join(root, 'plain');
    fs.mkdirSync(path.join(plain, 'data'), { recursive: true });
    fs.mkdirSync(path.join(plain, 'js'), { recursive: true });
    fs.writeFileSync(path.join(plain, 'js', 'rmmz_core.js'), '// core');
    fs.writeFileSync(path.join(plain, 'data', 'Actors.json'), '[null]');

    const nodeDir = container.inspectContainer(plain);
    const rustDir = parseOk(rust.inspectContainerJson(plain, null));
    assert.deepEqual(normalizeForComparison(rustDir), normalizeForComparison(nodeDir));

    // Provenance parity on ASAR
    const src = path.join(root, 'asar-src');
    fs.mkdirSync(path.join(src, 'www', 'data'), { recursive: true });
    fs.mkdirSync(path.join(src, 'www', 'js'), { recursive: true });
    fs.writeFileSync(path.join(src, 'package.json'), '{"name":"prov"}');
    fs.writeFileSync(path.join(src, 'www', 'index.html'), '<html></html>');
    fs.writeFileSync(path.join(src, 'www', 'js', 'rmmz_core.js'), '// core');
    fs.writeFileSync(path.join(src, 'www', 'data', 'Actors.json'), '[null]');

    const appDir = path.join(root, 'app');
    fs.mkdirSync(path.join(appDir, 'resources'), { recursive: true });
    await asar.createPackage(src, path.join(appDir, 'resources', 'app.asar'));

    const info = container.inspectContainer(appDir);
    const staging = path.join(root, 'staging');
    await container.extractContainer(info, staging);

    const nodeProv = provenance.createContainerProvenance(info, staging);
    const rustProv = parseOk(rust.createContainerProvenanceJson(JSON.stringify(info), staging));
    assert.deepEqual(rustProv, nodeProv);

    // Cross write/read
    parseOk(rust.writeContainerProvenanceJson(staging, JSON.stringify(rustProv)));
    assert.deepEqual(provenance.readContainerProvenance(staging), nodeProv);
    assert.deepEqual(parseOk(rust.readContainerProvenanceJson(staging)), nodeProv);

    // Tamper cases
    const tamperPayloads = [
      { ...nodeProv, archiveSha256: 'not-a-sha256' },
      { ...nodeProv, archiveFiles: ['../evil.txt'] },
      { ...nodeProv, archiveFiles: ['package.json', 'package.json'] },
      { ...nodeProv, requiredEntries: ['missing.json'] },
      { ...nodeProv, engine: { type: 'wolf', root: '' } },
    ];
    for (const tampered of tamperPayloads) {
      const tamperDir = path.join(root, `tamper-${Math.random().toString(16).slice(2)}`);
      fs.mkdirSync(tamperDir, { recursive: true });
      fs.writeFileSync(path.join(tamperDir, provenance.CONTAINER_PROVENANCE_FILE), JSON.stringify(tampered));

      assert.throws(
        () => provenance.readContainerProvenance(tamperDir),
        (err) => err && err.code === 'E_CONTAINER_PROVENANCE_INVALID',
      );
      const rsErr = parseErr(rust.readContainerProvenanceJson(tamperDir));
      assert.equal(rsErr.code, 'E_CONTAINER_PROVENANCE_INVALID');
    }

    // Regression: case-variant duplicate archiveFiles and junction provenance root must be rejected
    const caseDupDir = path.join(root, 'tamper-case-dup');
    fs.mkdirSync(caseDupDir, { recursive: true });
    fs.writeFileSync(
      path.join(caseDupDir, provenance.CONTAINER_PROVENANCE_FILE),
      JSON.stringify({ ...nodeProv, archiveFiles: ['package.json', 'PACKAGE.JSON'] }),
    );
    assert.equal(parseErr(rust.readContainerProvenanceJson(caseDupDir)).code, 'E_CONTAINER_PROVENANCE_INVALID');

    if (process.platform === 'win32') {
      const juncRoot = path.join(root, 'prov-junction');
      fs.symlinkSync(staging, juncRoot, 'junction');
      assert.equal(parseErr(rust.readContainerProvenanceJson(juncRoot)).code, 'E_CONTAINER_PROVENANCE_INVALID');
    }
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
