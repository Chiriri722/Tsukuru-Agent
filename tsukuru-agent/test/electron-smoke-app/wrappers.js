// Check the public CLI independently of the Electron host and its renderer.
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const asar = require('@electron/asar');
const AdmZip = require('adm-zip');
const iconv = require('iconv-lite');
const { createCli, fixtures } = require('./nativeCli');

function checkArchive(cli, source, isRpg) {
  const file = isRpg ? 'resources/app.asar' : 'package.nw';
  const original = fs.readFileSync(path.join(source, file));
  const work = source + '_tsukuru';
  cli.run('extract', source, isRpg ? { options: { translationPack: true }, outputPath: work } : {});
  if (isRpg) cli.patch(work, path.join(work, 'Extract/manifest.json'), '용사', 'Actors.json#1.name');
  else cli.patch(work, path.join(work, '_Extract/manifest.json'), '시작');
  cli.run('verify', work);
  const hashes = ['one', 'two'].map(name => {
    const outputPath = source + '-' + name;
    cli.run('apply', work, { outputPath, options: { containerSourcePath: source } });
    const archive = path.join(outputPath, file);
    if (isRpg) {
      const actors = asar.extractFile(archive, path.join('project', 'data', 'Actors.json'));
      assert.equal(JSON.parse(actors)[1].name, '용사');
    } else {
      const zip = new AdmZip(archive);
      assert.match(zip.readAsText('data.js'), /시작/);
      assert.deepEqual(zip.readFile('code0.js'), new AdmZip(original).readFile('code0.js'));
    }
    assert.deepEqual(fs.readFileSync(path.join(source, file)), original);
    return crypto.createHash('sha256').update(fs.readFileSync(archive)).digest('hex');
  });
  assert.equal(hashes[0], hashes[1]);
  return hashes[0];
}

function checkScripts(cli, root, source, tyrano) {
  const file = tyrano ? 'data/scenario/first.ks' : 'data.js';
  const protectedFile = tyrano ? 'data/system/Config.tjs' : 'code0.js';
  const original = fs.readFileSync(path.join(source, file));
  const script = fs.readFileSync(path.join(source, protectedFile));
  const outputPath = path.join(root, tyrano ? 'tyrano-out' : 'gdevelop-out');
  const workspace = path.join(source, tyrano ? 'data/_Extract' : '_Extract');
  cli.run('extract', source);
  cli.patch(source, path.join(workspace, 'manifest.json'), tyrano ? '東京' : '시작');
  cli.run('apply', source, { outputPath });
  const translated = fs.readFileSync(path.join(outputPath, file));
  if (tyrano) {
    assert.deepEqual(translated, iconv.encode('[if exp="true"]' + '\n東京\n[endif]\n', 'cp932'));
  } else {
    assert.match(translated.toString('utf8'), /시작/);
  }
  assert.deepEqual(fs.readFileSync(path.join(source, file)), original);
  assert.deepEqual(fs.readFileSync(path.join(outputPath, protectedFile)), script);
  assert.deepEqual(fs.readFileSync(path.join(source, protectedFile)), script);
}

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-wrapper-smoke-'));
try {
  const copy = name => {
    const target = path.join(root, name);
    fs.cpSync(path.join(fixtures, name), target, { recursive: true });
    return target;
  };
  const packaged = process.argv.includes('--packaged');
  const cli = createCli(root, packaged);
  const asarSha256 = checkArchive(cli, copy('asar-rpgmz'), true);
  const nwjsSha256 = checkArchive(cli, copy('nwjs-zip'), false);
  checkScripts(cli, root, copy('tyrano-sjis'), true);
  checkScripts(cli, root, copy('gdevelop-loose'), false);
  console.log(JSON.stringify({ packaged, asarSha256, nwjsSha256, tyrano: 'CP932', gdevelop: 'protected script intact' }));
} finally {
  fs.rmSync(root, { recursive: true, force: true, maxRetries: 3 });
}
