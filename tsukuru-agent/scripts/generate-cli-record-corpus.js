const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const zlib = require('node:zlib');
const asar = require('@electron/asar');
const iconv = require('iconv-lite');
const { encode: msgpackEncode } = require('@msgpack/msgpack');

const appRoot = path.resolve(__dirname, '..');
const fixturesRoot = path.join(appRoot, 'rust', 'record-fixtures');
const inputsPath = path.join(appRoot, 'rust', 'record-inputs.jsonl');

function sha256Text(value) {
  return crypto.createHash('sha256').update(value, 'utf8').digest('hex');
}

function writeJson(target, value) {
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.writeFileSync(target, JSON.stringify(value));
}

function u4(n) {
  const b = Buffer.alloc(4);
  b.writeInt32LE(n);
  return b;
}

function u1(n) {
  return Buffer.from([n]);
}

function lenStr(buf) {
  return Buffer.concat([u4(buf.length), buf]);
}

function buildMinimalWolfMps(message) {
  const parts = [];
  parts.push(Buffer.from([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 87, 79, 76, 70, 77, 0, 85, 0, 0, 0]));
  parts.push(u4(0));
  parts.push(u1(102));
  parts.push(lenStr(Buffer.alloc(0)));
  parts.push(u4(1), u4(1), u4(1), u4(1));
  parts.push(u4(0), u4(0), u4(0));
  parts.push(u1(111), u4(12345), u4(1));
  parts.push(lenStr(Buffer.from('EV001', 'utf8')));
  parts.push(u4(0), u4(0), u4(1), u4(0));
  parts.push(u1(121), u4(0), lenStr(Buffer.alloc(0)));
  parts.push(u1(0), u1(0), u1(255), u1(0));
  parts.push(u1(0), Buffer.alloc(4), Buffer.alloc(16), Buffer.alloc(16));
  parts.push(u1(0), u1(0), u1(0), u1(0));
  parts.push(u1(0), u1(0), u4(0), u4(1));
  parts.push(u1(1), u4(101), u1(0), u1(1));
  parts.push(lenStr(Buffer.concat([Buffer.from(message, 'utf8'), Buffer.from([0])])));
  parts.push(u1(0), u4(0), u1(122), u1(112), u1(102));
  return Buffer.concat(parts);
}

function writePortableRpgPack(packRoot, extractText, manifestHashText) {
  const edtool = require(path.join(appRoot, '.build', 'app', 'src', 'js', 'rpgmv', 'edtool.js'));
  fs.mkdirSync(path.join(packRoot, 'Backup'), { recursive: true });
  fs.mkdirSync(path.join(packRoot, 'Extract'), { recursive: true });
  const actors = [null, { id: 1, name: 'Alice', classId: 0 }];
  writeJson(path.join(packRoot, 'Backup', 'Actors.json'), actors);
  fs.writeFileSync(path.join(packRoot, 'Extract', 'Actors.txt'), `${extractText}\n`, 'utf8');
  edtool.write(packRoot, {
    main: {
      'Actors.json': {
        data: {
          '0': { origin: 'Actors.json', originText: 'Alice', val: '1.name', m: 1 },
        },
      },
    },
  });
  writeJson(path.join(packRoot, 'Extract', 'manifest.json'), {
    schemaVersion: 1,
    format: 'rpgmv',
    entries: [
      {
        id: 'Actors.json#1.name',
        sourceFile: 'Backup/Actors.json',
        dataPath: '1.name',
        extractFile: 'Actors.txt',
        lineStart: 0,
        lineEnd: 1,
        hash: sha256Text(manifestHashText),
        encoding: 'utf8',
        nullTerminated: false,
        mv: { originFile: 'Actors.json' },
      },
    ],
  });
}

function crc32(buffer) {
  let crc = 0xffffffff;
  for (const byte of buffer) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >>> 1) ^ ((crc & 1) ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function writeDeterministicZip(targetZipPath, entries) {
  const localParts = [];
  const centralParts = [];
  let offset = 0;
  for (const [name, value] of Object.entries(entries)) {
    const nameBytes = Buffer.from(name, 'utf8');
    const data = Buffer.isBuffer(value) ? value : Buffer.from(value, 'utf8');
    const checksum = crc32(data);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0x0800, 6);
    local.writeUInt16LE(0, 8);
    local.writeUInt32LE(checksum, 14);
    local.writeUInt32LE(data.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(nameBytes.length, 26);
    localParts.push(local, nameBytes, data);

    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(0x0314, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0x0800, 8);
    central.writeUInt16LE(0, 10);
    central.writeUInt32LE(checksum, 16);
    central.writeUInt32LE(data.length, 20);
    central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(nameBytes.length, 28);
    central.writeUInt32LE(offset, 42);
    centralParts.push(central, nameBytes);
    offset += local.length + nameBytes.length + data.length;
  }
  const centralSize = centralParts.reduce((sum, part) => sum + part.length, 0);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(Object.keys(entries).length, 8);
  end.writeUInt16LE(Object.keys(entries).length, 10);
  end.writeUInt32LE(centralSize, 12);
  end.writeUInt32LE(offset, 16);
  fs.mkdirSync(path.dirname(targetZipPath), { recursive: true });
  fs.writeFileSync(targetZipPath, Buffer.concat([...localParts, ...centralParts, end]));
}

function writePeAppendedZip(targetPath, entries) {
  const zipPart = `${targetPath}.zip-part`;
  writeDeterministicZip(zipPart, entries);
  const prefix = Buffer.alloc(512);
  prefix.write('MZ', 0, 'ascii');
  prefix.writeUInt32LE(0x80, 0x3c);
  prefix.write('PE\0\0', 0x80, 'binary');
  prefix.writeUInt16LE(0x14c, 0x84);
  prefix.writeUInt16LE(0, 0x86);
  prefix.writeUInt16LE(0xe0, 0x94);
  prefix.writeUInt16LE(0x010f, 0x96);
  const optionalHeader = 0x98;
  prefix.writeUInt16LE(0x10b, optionalHeader);
  prefix.writeUInt32LE(16, optionalHeader + 92);
  fs.writeFileSync(targetPath, Buffer.concat([prefix, fs.readFileSync(zipPart)]));
  fs.rmSync(zipPart, { force: true });
}

function writeExtractedTyranoFixture(rootDir, patchedText) {
  const { TyranoService } = require(path.join(appRoot, '.build', 'app', 'src', 'js', 'tyrano', 'TyranoService.js'));
  const { applyPatches } = require(path.join(appRoot, '.build', 'app', 'src', 'cli', 'patcher.js'));
  fs.mkdirSync(path.join(rootDir, 'data', 'scenario'), { recursive: true });
  fs.mkdirSync(path.join(rootDir, 'data', 'system'), { recursive: true });
  fs.writeFileSync(
    path.join(rootDir, 'data', 'scenario', 'first.ks'),
    iconv.encode('[if exp="true"]\nこんにちは世界\n[endif]\n', 'Shift_JIS'),
  );
  fs.writeFileSync(
    path.join(rootDir, 'data', 'system', 'Config.tjs'),
    'function setup() { return true; }\n',
    'utf8',
  );
  const service = new TyranoService();
  const extracted = service.extract({ projectRoot: rootDir });
  const manifest = JSON.parse(fs.readFileSync(extracted.manifestPath, 'utf8'));
  const entry = manifest.entries[0];
  applyPatches(extracted.extractDir, 'tyrano', [{
    id: entry.id,
    expectedHash: entry.hash,
    text: patchedText,
  }]);
}

async function generateFixtures() {
  fs.rmSync(fixturesRoot, { recursive: true, force: true });
  fs.mkdirSync(fixturesRoot, { recursive: true });

  const rpgLoose = path.join(fixturesRoot, 'rpgmv-loose', 'www', 'data');
  fs.mkdirSync(rpgLoose, { recursive: true });
  writeJson(path.join(rpgLoose, 'Actors.json'), [null, { id: 1, name: 'Alice', profile: 'Hello world' }]);
  writeJson(path.join(rpgLoose, 'System.json'), { gameTitle: 'Demo', startMapId: 1 });
  writeJson(path.join(rpgLoose, 'MapInfos.json'), [null, { id: 1, name: 'Start' }]);
  writeJson(path.join(rpgLoose, 'Map001.json'), {
    displayName: 'Town',
    events: [null, { id: 1, pages: [{ list: [{ code: 401, indent: 0, parameters: ['Welcome!'] }] }] }],
  });

  writePortableRpgPack(path.join(fixturesRoot, 'rpgmv-pack'), 'Alice', 'Alice');
  writePortableRpgPack(path.join(fixturesRoot, 'rpgmv-recover'), '앨리스', 'Alice');

  const wolfData = path.join(fixturesRoot, 'wolf-extracted', 'Game', 'data');
  fs.mkdirSync(path.join(wolfData, '_Extract', 'Texts'), { recursive: true });
  const mpsBuf = buildMinimalWolfMps('こんにちは');
  const msgBytes = Buffer.concat([Buffer.from('こんにちは', 'utf8'), Buffer.from([0])]);
  const msgOffset = mpsBuf.indexOf(msgBytes);
  const pos1 = msgOffset - 4;
  const pos2 = msgOffset;
  const pos3 = msgOffset + msgBytes.length;
  fs.writeFileSync(path.join(wolfData, 'Map001.mps'), mpsBuf);
  fs.writeFileSync(path.join(wolfData, '_Extract', 'Texts', 'map.txt'), '--- Map001.mps ---\nこんにちは\n', 'utf8');
  const wolfExtData = [{
    str: { pos1, pos2, pos3, str: new Uint8Array(msgBytes), len: msgBytes.length },
    sourceFile: 'Map001.mps',
    extractFile: 'map',
    endsWithNull: true,
    textLineNumber: [1],
    codeStr: '101',
  }];
  fs.writeFileSync(
    path.join(wolfData, '_Extract', '.extracteddata'),
    zlib.deflateSync(Buffer.from(msgpackEncode({
      ext: wolfExtData,
      cache: { 'Map001.mps': new Uint8Array(mpsBuf) },
      meta: { ver: 3 },
    }))),
  );
  writeJson(path.join(wolfData, '_Extract', 'manifest.json'), {
    schemaVersion: 1,
    format: 'wolf',
    entries: [{
      id: 'Map001.mps#0',
      sourceFile: 'Map001.mps',
      dataPath: '101',
      extractFile: 'Texts/map.txt',
      lineStart: 1,
      lineEnd: 2,
      hash: sha256Text('こんにちは'),
      encoding: 'utf8',
      nullTerminated: true,
      wolf: { sourceFile: 'Map001.mps', pos1, pos2, pos3, len: msgBytes.length },
    }],
  });

  const wolfCorrupt = path.join(fixturesRoot, 'wolf-corrupt', 'Game', 'Data');
  fs.mkdirSync(path.join(wolfCorrupt, '_Extract'), { recursive: true });
  const badBuf = Buffer.alloc(14);
  badBuf.writeUInt32LE(7, 4);
  Buffer.from('hello\0').copy(badBuf, 8);
  fs.writeFileSync(path.join(wolfCorrupt, 'Map001.mps'), badBuf);
  fs.writeFileSync(path.join(wolfCorrupt, '_Extract', 'Map001.txt'), 'hello\n', 'utf8');
  fs.writeFileSync(path.join(wolfCorrupt, '_Extract', '.extracteddata'), '{}', 'utf8');
  writeJson(path.join(wolfCorrupt, '_Extract', 'manifest.json'), {
    schemaVersion: 1,
    format: 'wolf',
    entries: [{
      id: 'Map001.mps#0',
      sourceFile: 'Map001.mps',
      extractFile: 'Map001.txt',
      encoding: 'utf8',
      nullTerminated: true,
      hash: sha256Text('hello'),
      wolf: { pos1: 4, pos2: 8, pos3: 14, len: 6 },
    }],
  });

  const tyranoRoot = path.join(fixturesRoot, 'tyrano-sjis');
  fs.mkdirSync(path.join(tyranoRoot, 'data', 'scenario'), { recursive: true });
  fs.mkdirSync(path.join(tyranoRoot, 'data', 'system'), { recursive: true });
  fs.writeFileSync(
    path.join(tyranoRoot, 'data', 'scenario', 'first.ks'),
    iconv.encode('[if exp="true"]\nこんにちは世界\n[endif]\n', 'Shift_JIS'),
  );
  fs.writeFileSync(
    path.join(tyranoRoot, 'data', 'system', 'Config.tjs'),
    'function setup() { return true; }\n',
    'utf8',
  );
  writeExtractedTyranoFixture(path.join(fixturesRoot, 'tyrano-apply-ok'), 'おはよう世界');
  writeExtractedTyranoFixture(path.join(fixturesRoot, 'tyrano-apply-bad-sjis'), '한국어');

  const gdRoot = path.join(fixturesRoot, 'gdevelop-loose');
  fs.mkdirSync(gdRoot, { recursive: true });
  fs.writeFileSync(
    path.join(gdRoot, 'data.js'),
    `gdjs.projectData = ${JSON.stringify({
      layouts: [{ objects: [{ type: 'TextObject::Text', string: 'Start Game' }] }],
    })};\n`,
    'utf8',
  );
  fs.writeFileSync(
    path.join(gdRoot, 'code0.js'),
    'runtimeScene.GDTextObjects0[0].setString("Press Enter");\n',
    'utf8',
  );

  const asarStage = path.join(fixturesRoot, '_tmp-asar-src');
  fs.mkdirSync(path.join(asarStage, 'project', 'data'), { recursive: true });
  fs.mkdirSync(path.join(asarStage, 'project', 'js'), { recursive: true });
  writeJson(path.join(asarStage, 'package.json'), { name: 'mz-fixture', main: 'project/index.html' });
  writeJson(path.join(asarStage, 'project', 'data', 'Actors.json'), [null, { id: 1, name: 'Hero' }]);
  writeJson(path.join(asarStage, 'project', 'data', 'System.json'), { gameTitle: 'MZ Demo', encryptionKey: '' });
  fs.writeFileSync(path.join(asarStage, 'project', 'js', 'rmmz_core.js'), '// protected\n', 'utf8');
  const asarArchive = path.join(fixturesRoot, 'asar-rpgmz', 'resources', 'app.asar');
  fs.mkdirSync(path.dirname(asarArchive), { recursive: true });
  await asar.createPackage(asarStage, asarArchive);

  const asarUnpackedArchive = path.join(fixturesRoot, 'asar-unpacked', 'resources', 'app.asar');
  fs.mkdirSync(path.dirname(asarUnpackedArchive), { recursive: true });
  await asar.createPackage(asarStage, asarUnpackedArchive);
  const unpackedDir = path.join(fixturesRoot, 'asar-unpacked', 'resources', 'app.asar.unpacked');
  fs.mkdirSync(unpackedDir, { recursive: true });
  fs.writeFileSync(path.join(unpackedDir, 'native.bin'), Buffer.from([0x7f, 0x45, 0x4c, 0x46]));
  fs.rmSync(asarStage, { recursive: true, force: true });

  const nwGdFiles = {
    'package.json': JSON.stringify({ name: 'nw-gd-fixture', main: 'index.html' }),
    'index.html': '<!doctype html><script src="gdjs/runtime.js"></script><script src="data.js"></script><script src="code0.js"></script>\n',
    'gdjs/runtime.js': '/* protected runtime */\n',
    'data.js': `gdjs.projectData = ${JSON.stringify({
      layouts: [{ objects: [{ type: 'TextObject::Text', string: 'NW Play' }] }],
    })};\n`,
    'code0.js': 'runtimeScene.GDTextObjects0[0].setString("NW Enter");\n',
  };
  writeDeterministicZip(path.join(fixturesRoot, 'nwjs-zip', 'package.nw'), nwGdFiles);

  const nwDirPkg = path.join(fixturesRoot, 'nwjs-dir', 'package.nw');
  for (const [rel, content] of Object.entries(nwGdFiles)) {
    const dest = path.join(nwDirPkg, ...rel.split('/'));
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.writeFileSync(dest, content, 'utf8');
  }

  writeDeterministicZip(path.join(fixturesRoot, 'nwjs-traversal', 'package.nw'), {
    ...nwGdFiles,
    '../escaped.txt': 'must not escape\n',
  });

  writePeAppendedZip(path.join(fixturesRoot, 'nwjs-pe-zip', 'Game.exe'), nwGdFiles);

  writeJson(path.join(fixturesRoot, 'req-verify.json'), {
    schemaVersion: 2,
    operation: 'verify',
    format: 'auto',
    projectPath: 'rust/record-fixtures/rpgmv-pack',
    profile: 'standard',
    options: { verifyDepth: 'deep' },
    patches: [],
  });
}

function req(overrides) {
  return JSON.stringify({
    schemaVersion: 2,
    operation: 'verify',
    format: 'auto',
    projectPath: 'rust/record-fixtures/rpgmv-pack',
    profile: 'standard',
    options: {},
    patches: [],
    ...overrides,
  });
}

function generateInputsJsonl() {
  const aliceHash = sha256Text('Alice');
  const cases = [
    { name: 'cli_invalid_cmd', args: ['badcmd', '--request', '-'], stdin: '{}' },
    { name: 'cli_missing_request', args: ['run'], stdin: '' },
    { name: 'cli_invalid_json', args: ['run', '--request', '-'], stdin: '{invalid' },
    { name: 'cli_path_not_found', args: ['run', '--request', '-'], stdin: req({ projectPath: 'rust/record-fixtures/no-such-dir' }) },
    { name: 'cli_v1_unknown_option', args: ['run', '--request', '-'], stdin: req({ schemaVersion: 1, options: { legacyExtension: true } }) },
    { name: 'cli_v2_unknown_option', args: ['run', '--request', '-'], stdin: req({ options: { legacyExtension: true } }) },
    { name: 'cli_request_file_arg', args: ['run', '--request', 'rust/record-fixtures/req-verify.json'], stdin: '' },
    { name: 'cli_rpgmv_pack_verify', args: ['run', '--request', '-'], stdin: req({ options: { verifyDepth: 'deep', humanSummary: true } }) },
    { name: 'cli_rpgmv_extract', args: ['run', '--request', '-'], stdin: req({ operation: 'extract', projectPath: 'rust/record-fixtures/rpgmv-loose' }) },
    {
      name: 'cli_rpgmv_pack_patch',
      args: ['run', '--request', '-'],
      stdin: req({
        operation: 'patch',
        patches: [{ id: 'Actors.json#1.name', expectedHash: aliceHash, text: '앨리스' }],
      }),
    },
    {
      name: 'cli_rpgmv_pack_patch_mismatch',
      args: ['run', '--request', '-'],
      stdin: req({
        operation: 'patch',
        patches: [{ id: 'Actors.json#1.name', expectedHash: '0'.repeat(64), text: '앨리스' }],
      }),
    },
    { name: 'cli_rpgmv_pack_apply', args: ['run', '--request', '-'], stdin: req({ operation: 'apply' }) },
    {
      name: 'cli_rpgmv_review',
      args: ['run', '--request', '-'],
      stdin: req({ options: { review: { reportPath: 'review-out.json' } } }),
    },
    {
      name: 'cli_rpgmv_recover_dryrun',
      args: ['run', '--request', '-'],
      stdin: req({
        operation: 'recover',
        projectPath: 'rust/record-fixtures/rpgmv-recover',
        options: { dryRun: true, conflictPolicy: 'fail-if-present' },
      }),
    },
    {
      name: 'cli_rpgmv_recover_apply',
      args: ['run', '--request', '-'],
      stdin: req({
        operation: 'recover',
        projectPath: 'rust/record-fixtures/rpgmv-recover',
      }),
    },
    { name: 'cli_rpgmv_format_mismatch', args: ['run', '--request', '-'], stdin: req({ format: 'wolf' }) },
    { name: 'cli_wolf_verify_ok', args: ['run', '--request', '-'], stdin: req({ projectPath: 'rust/record-fixtures/wolf-extracted/Game', options: { verifyDepth: 'deep' } }) },
    { name: 'cli_wolf_verify_corrupt', args: ['run', '--request', '-'], stdin: req({ projectPath: 'rust/record-fixtures/wolf-corrupt/Game', options: { humanSummary: true } }) },
    {
      name: 'cli_wolf_patch',
      args: ['run', '--request', '-'],
      stdin: req({
        operation: 'patch',
        projectPath: 'rust/record-fixtures/wolf-extracted/Game',
        patches: [{ id: 'Map001.mps#0', expectedHash: sha256Text('こんにちは'), text: '안녕' }],
      }),
    },
    {
      name: 'cli_wolf_apply',
      args: ['run', '--request', '-'],
      stdin: req({
        operation: 'apply',
        projectPath: 'rust/record-fixtures/wolf-extracted/Game',
        outputPath: 'out-wolf-apply',
      }),
    },
    { name: 'cli_tyrano_verify', args: ['run', '--request', '-'], stdin: req({ projectPath: 'rust/record-fixtures/tyrano-sjis', options: { humanSummary: true } }) },
    { name: 'cli_tyrano_extract', args: ['run', '--request', '-'], stdin: req({ operation: 'extract', projectPath: 'rust/record-fixtures/tyrano-sjis' }) },
    {
      name: 'cli_tyrano_apply',
      args: ['run', '--request', '-'],
      stdin: req({
        operation: 'apply',
        projectPath: 'rust/record-fixtures/tyrano-apply-ok',
        outputPath: 'out-tyrano-apply',
      }),
    },
    {
      name: 'cli_tyrano_sjis_unrepresentable',
      args: ['run', '--request', '-'],
      stdin: req({
        operation: 'apply',
        projectPath: 'rust/record-fixtures/tyrano-apply-bad-sjis',
        outputPath: 'out-tyrano-bad',
      }),
    },
    { name: 'cli_gdevelop_extract_std', args: ['run', '--request', '-'], stdin: req({ operation: 'extract', projectPath: 'rust/record-fixtures/gdevelop-loose' }) },
    {
      name: 'cli_gdevelop_extract_code',
      args: ['run', '--request', '-'],
      stdin: req({
        operation: 'extract',
        projectPath: 'rust/record-fixtures/gdevelop-loose',
        options: { experimentalGdevelopCodeStrings: true },
      }),
    },
    { name: 'cli_asar_verify', args: ['run', '--request', '-'], stdin: req({ projectPath: 'rust/record-fixtures/asar-rpgmz', options: { verifyDepth: 'deep' } }) },
    { name: 'cli_asar_unpacked_verify', args: ['run', '--request', '-'], stdin: req({ projectPath: 'rust/record-fixtures/asar-unpacked', options: { verifyDepth: 'deep' } }) },
    {
      name: 'cli_asar_translation_pack',
      args: ['run', '--request', '-'],
      stdin: req({
        operation: 'extract',
        projectPath: 'rust/record-fixtures/asar-rpgmz',
        outputPath: 'out-asar-pack',
        options: { translationPack: true },
      }),
    },
    { name: 'cli_nwjs_verify', args: ['run', '--request', '-'], stdin: req({ projectPath: 'rust/record-fixtures/nwjs-zip', options: { verifyDepth: 'deep' } }) },
    {
      name: 'cli_nwjs_extract',
      args: ['run', '--request', '-'],
      stdin: req({
        operation: 'extract',
        projectPath: 'rust/record-fixtures/nwjs-zip',
        outputPath: 'out-nwjs-extract',
      }),
    },
    { name: 'cli_nwjs_dir_verify', args: ['run', '--request', '-'], stdin: req({ projectPath: 'rust/record-fixtures/nwjs-dir', options: { verifyDepth: 'deep' } }) },
    { name: 'cli_nwjs_pe_zip_verify', args: ['run', '--request', '-'], stdin: req({ projectPath: 'rust/record-fixtures/nwjs-pe-zip', options: { verifyDepth: 'deep' } }) },
    { name: 'cli_nwjs_traversal_reject', args: ['run', '--request', '-'], stdin: req({ projectPath: 'rust/record-fixtures/nwjs-traversal' }) },
  ];
  fs.writeFileSync(inputsPath, `${cases.map((entry) => JSON.stringify(entry)).join('\n')}\n`, 'utf8');
  return cases.length;
}

async function main() {
  await generateFixtures();
  const count = generateInputsJsonl();
  process.stdout.write(`CLI record corpus generated: ${count} cases in rust/record-inputs.jsonl\n`);
}

if (require.main === module) {
  main().catch((error) => {
    process.stderr.write(`${error instanceof Error ? error.stack || error.message : String(error)}\n`);
    process.exitCode = 1;
  });
}

module.exports = { generateFixtures, generateInputsJsonl };
