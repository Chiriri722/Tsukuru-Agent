const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const AdmZip = require('adm-zip');

const {
  inspectDeterministicZip,
  normalizeReleaseZip,
} = require('../../scripts/normalize-release-zip.js');

const sha256 = (target) => crypto.createHash('sha256').update(fs.readFileSync(target)).digest('hex');

function writeFixture(target, date, reversed = false) {
  const zip = new AdmZip({ noSort: true });
  zip.comment = `build-${date.getFullYear()}`;
  const entries = [
    ['z-last.txt', Buffer.from('last')],
    ['alpha/', Buffer.alloc(0)],
    ['alpha/first.txt', Buffer.from('first')],
  ];
  for (const [name, data] of reversed ? entries.toReversed() : entries) {
    const entry = zip.addFile(name, data, '', name.endsWith('/') ? 0o755 : 0o644);
    entry.header.time = date;
    entry.extra = Buffer.from(`feca0400${date.getFullYear().toString(16).padStart(8, '0')}`, 'hex');
    entry.comment = `entry-${date.getFullYear()}`;
  }
  zip.writeZip(target);
}

test('normalizes release ZIP timestamps and order into an idempotent byte stream', () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-release-zip-'));
  const first = path.join(root, 'first.zip');
  const second = path.join(root, 'second.zip');
  writeFixture(first, new Date(2025, 1, 2, 3, 4, 6));
  writeFixture(second, new Date(2026, 2, 3, 4, 5, 8), true);
  assert.notEqual(sha256(first), sha256(second));

  const firstResult = normalizeReleaseZip(first);
  const secondResult = normalizeReleaseZip(second);
  assert.equal(sha256(first), sha256(second));
  assert.deepEqual(firstResult, secondResult);
  assert.equal(firstResult.entries, 3);
  assert.equal(firstResult.fixedTimestamp, '2000-01-01T00:00:00');
  assert.deepEqual(new AdmZip(first).getEntries().map((entry) => entry.entryName), [
    'alpha/',
    'alpha/first.txt',
    'z-last.txt',
  ]);
  assert.equal(new AdmZip(first).comment ?? '', '');
  assert.ok(new AdmZip(first).getEntries().every((entry) => entry.extra.length === 0 && entry.comment === ''));
  assert.equal(new AdmZip(first).readAsText('alpha/first.txt'), 'first');
  const once = sha256(first);
  normalizeReleaseZip(first);
  assert.equal(sha256(first), once);
  assert.deepEqual(inspectDeterministicZip(first), firstResult);

  const tampered = path.join(root, 'tampered-extra.zip');
  const tamperedZip = new AdmZip(first);
  tamperedZip.getEntries()[0].extra = Buffer.from('feca040001020304', 'hex');
  tamperedZip.writeZip(tampered);
  assert.throws(() => inspectDeterministicZip(tampered), /extra fields or comments/);

  const aliasCollision = path.join(root, 'alias-collision.zip');
  const aliasZip = new AdmZip({ noSort: true });
  for (const name of ['ALPHA.TXT.', 'alpha.txt']) {
    const entry = aliasZip.addFile(name, Buffer.from(name), '', 0o644);
    entry.header.time = new Date(2000, 0, 1, 0, 0, 0, 0);
  }
  aliasZip.writeZip(aliasCollision);
  assert.throws(() => inspectDeterministicZip(aliasCollision), /colliding entry names/);
});

test('CLI distribution build always runs deterministic ZIP normalization', () => {
  const pkg = JSON.parse(fs.readFileSync(path.join(__dirname, '..', '..', 'package.json'), 'utf8'));
  assert.match(pkg.scripts['build:cli'], /scripts\/package-native-cli\.js/);
  assert.equal(pkg.scripts['normalize:cli-zip'], 'node scripts/normalize-release-zip.js');
});

test('native ZIP is reproducible, exact and guarded against stale or substituted artifacts', t => {
  const { packageNativeCli, releaseName } = require('../../scripts/package-native-cli.js');
  const { verifyFiles } = require('../../scripts/verify-package.js');
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-native-release-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const version = '2.5.0';
  const pkg = { name: 'tsukuru-agent', version, repository: { url: 'https://github.com/Chiriri722/Tsukuru-Agent.git' } };
  fs.writeFileSync(path.join(root, 'package.json'), JSON.stringify(pkg));
  fs.writeFileSync(path.join(root, 'version.json'), JSON.stringify({ version }));
  const docs = ['LICENSE', 'NOTICE.md', 'THIRD-PARTY-NOTICES'];
  for (const file of docs) fs.writeFileSync(path.join(root, file), file + '\r\n');
  const exe = path.join(root, 'rust', 'target', 'release', 'tsukuru-agent.exe');
  fs.mkdirSync(path.dirname(exe), { recursive: true });
  const bytes = Buffer.alloc(128);
  bytes.write('MZ');
  bytes.writeUInt32LE(64, 60);
  bytes.write('PE\0\0', 64);
  fs.writeFileSync(exe, bytes);
  const unpacked = path.join(root, 'dist-cli', 'win-unpacked');
  const archive = path.join(root, 'dist-cli', releaseName(version));
  packageNativeCli(root);
  const first = sha256(archive);
  for (const file of docs) fs.writeFileSync(path.join(root, file), file + '\n');
  fs.utimesSync(exe, new Date(2024, 1, 1), new Date(2024, 1, 1));
  packageNativeCli(root);
  assert.equal(sha256(archive), first);
  assert.equal(verifyFiles(root).deterministicZip.sha256, first);
  const zip = new AdmZip(archive);
  assert.deepEqual(zip.getEntries().map(entry => entry.entryName), [...docs, 'tsukuru-agent.exe']);
  for (const file of docs) assert.equal(zip.readAsText(file), file + '\n');
  assert.deepEqual(zip.readFile('tsukuru-agent.exe'), bytes);
  const unexpected = path.join(unpacked, 'node.exe');
  fs.writeFileSync(unexpected, 'wrong');
  assert.throws(() => verifyFiles(root), /unexpected|forbidden/);
  fs.unlinkSync(unexpected);
  fs.writeFileSync(path.join(unpacked, 'NOTICE.md'), 'stale');
  assert.throws(() => verifyFiles(root), /NOTICE.md/);
  fs.writeFileSync(path.join(unpacked, 'NOTICE.md'), 'NOTICE.md\n');
  zip.updateFile('tsukuru-agent.exe', Buffer.from('different bytes'));
  zip.writeZip(archive);
  normalizeReleaseZip(archive);
  assert.throws(() => verifyFiles(root), /ZIP/);
  packageNativeCli(root);
  fs.writeFileSync(exe, 'invalid');
  assert.throws(() => packageNativeCli(root), /executable/);
  assert.equal(sha256(archive), first, 'failed build preserved the previous ZIP');
});
