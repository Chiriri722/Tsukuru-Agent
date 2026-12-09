const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const zlib = require('node:zlib');
const iconv = require('iconv-lite');
const { Encrypt } = require('../../.build/app/src/js/libs/rpgencrypt');
const { applyPatches } = require('../../.build/app/src/cli/patcher');
const { loadRustAddon } = require('../../scripts/load-rust-addon');
const { RpgMakerService } = require('../../.build/app/src/js/rpgmv/RpgMakerService');
const { settings } = require('../../.build/app/src/js/rpgmv/datas');
const { createOperationContext, createRpgState } = require('../../.build/app/src/core/context');
const { CapturingLogger, CapturingProgressSink } = require('../../.build/app/src/core/sinks');

const rust = loadRustAddon('engine-napi-rs');
const allText = { ext_plugin: true, ext_src: true, ext_javascript: true, ext_note: true, exJson: true };
const opaque = 'throw new Error("this game source must stay text");';

function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-rpg-extract-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const dir = path.join(root, 'data');
  fs.mkdirSync(dir);
  for (const folder of ['img', 'audio', 'js']) fs.mkdirSync(path.join(root, folder));
  const commands = [
    [101, ['Face1', 0, 0, 2, '話者😀']], [401, ['こんにちは\n次行']],
    [102, [['一番', '二番'], 0, 0]], [105, [2, false]], [405, ['スクロール']],
    [355, [opaque]], [655, ['// extension']], [356, ['plugin action']],
    [357, ['A', 'B', 'C', { text: 'UI', list: ['追加'] }]],
    [108, ['選択肢ヘルプ']], [408, ['第二行']], [122, ['ignored script']], [0, []],
  ].map(([code, parameters]) => ({ code, parameters }));
  const page = { note: '<tag>', list: commands };
  const row = { name: '이름', nickname: '', profile: '日本語😀', description: '説明', note: 'メモ', message1: '①', message2: '②', message3: '③', message4: '④' };
  const tables = {
    Actors: [null, row], Armors: [null, row], Classes: [null, { ...row, learnings: [{ name: 'ignored' }] }],
    Enemies: [row], Items: [row], Skills: [row], States: [row], Weapons: [row],
    CommonEvents: [null, { list: commands, note: 'shared' }], Troops: [null, { pages: [page] }],
    Map001: { displayName: '地図😀', note: 'map note', events: [null, { note: 'event note', pages: [page] }] },
    System: { gameTitle: '\\M[1]', currencyUnit: '金', elements: ['', '火'], armorTypes: ['鎧'],
      equipTypes: ['体'], weaponTypes: ['剣'], skillTypes: ['術'], encryptionKey: '00112233445566778899aabbccddeeff',
      terms: { basic: ['体力'], commands: ['戦う'], params: ['力'], messages: { action: '%1が攻撃' } } },
    Extra: { '20': 'twenty', '2': 'two', list: [null, true, 2, '余分'], xx: '保存', 'x.y': 'dotted' },
    Animations: ['untouched'], Tilesets: [],
  };
  for (const [name, value] of Object.entries(tables)) {
    fs.writeFileSync(path.join(dir, name + '.json'), (name === 'Actors' ? '\uFEFF' : '') + JSON.stringify(value, null, 2) + '\r\n');
  }
  fs.writeFileSync(path.join(dir, 'More.json.yaml'), 'text: "yaml 😀"\nid: 7\n');
  fs.writeFileSync(path.join(dir, '._bad.json'), '{');
  fs.writeFileSync(path.join(dir, 'ExternMessage.csv'), Buffer.concat([
    Buffer.from('1,"hello,\r\n""world"""\r\n2,'), iconv.encode('日本の会話', 'cp932'),
    Buffer.from('\r\n  ,empty-key\r\n   \r\n" ","quoted space"\r\n  '),
  ]));
  const plugins = [{ name: 'Custom', parameters: { zero: '0x21', bool: 'true', literal: 'AUTO', printable: '台詞', payload: opaque } },
    { name: ['A', 'B'], parameters: { empty: [[]], words: ['foo', 'bar'], speaker: '会話' } }];
  fs.writeFileSync(path.join(root, 'js', 'plugins.js'), opaque + '\nvar $plugins =\n' + JSON.stringify(plugins) + ';\n');
  fs.writeFileSync(path.join(root, 'js', 'implementation.js'), opaque);
  return dir;
}

function native(options, observer) {
  const result = JSON.parse(rust.rpgExtract(JSON.stringify(options), observer));
  assert.ok(result.ok, JSON.stringify(result.error));
  return result.value;
}

function service(custom = {}, progress = new CapturingProgressSink()) {
  return new RpgMakerService(createOperationContext(progress, new CapturingLogger(), {
    rpg: createRpgState({ ...settings, ...custom }),
  }));
}

function artifacts(dir) {
  const extract = path.join(dir, 'Extract');
  const backup = path.join(dir, 'Backup');
  const compressed = fs.readFileSync(path.join(dir, '.extracteddata'));
  const manifest = JSON.parse(fs.readFileSync(path.join(extract, 'manifest.json')));
  delete manifest.createdAt;
  return {
    manifest,
    texts: Object.fromEntries(fs.readdirSync(extract).filter(n => n !== 'manifest.json').map(n => [n, fs.readFileSync(path.join(extract, n), 'utf8')])),
    backups: Object.fromEntries(fs.readdirSync(backup).map(n => [n, fs.readFileSync(path.join(backup, n))])),
    mapping: zlib.inflateSync(compressed).toString('utf8'),
    compressed,
  };
}

function inputBytes(dir) {
  return Object.fromEntries(fs.readdirSync(dir, { withFileTypes: true })
    .filter(e => e.isFile() && e.name !== '.extracteddata')
    .map(e => [e.name, fs.readFileSync(path.join(dir, e.name))]));
}

test('RPG extraction matches compiled Node for database, MV/MZ events, plugin/JS/notes, CSV, YAML and GUI settings', async t => {
  const dir = fixture(t);
  const before = inputBytes(dir);
  const plugin = fs.readFileSync(path.join(dir, '..', 'js', 'plugins.js'));
  const samples = { img: ['pixel.png', 'pixel.rpgmvp'], audio: ['line.ogg', 'line.ogg_'] };
  const sampleBytes = Buffer.from('translation extraction media fixture', 'utf8');
  for (const [kind, [name]] of Object.entries(samples)) {
    const original = path.join(dir, '..', name);
    fs.writeFileSync(original, sampleBytes);
    await Encrypt(original, path.join(dir, '..', kind), '00112233445566778899aabbccddeeff', kind === 'img');
  }
  for (const flags of [{}, { ext_note: true }, { ext_src: true }, { ext_javascript: true }, { ext_plugin: true },
    { exJson: true }, { autoline: true }, { decryptImg: true, decryptAudio: true }, allText,
    { ...allText, settings: { oneMapFile: true, ExternMsgJson: false, ExtractAddLine: true, formatNice: false } },
    { ...allText, settings: { onefile_src: false, onefile_note: false, extractSomeScript: true, extractSomeScript2: ['<tag>', '選択肢', 'plugin', 'UI'] } }]) {
    const args = { dir: dir.replaceAll(path.sep, '/'), force: true, ...flags };
    const progress = new CapturingProgressSink();
    const expected = await service(flags.settings, progress).extract(args);
    const baseline = artifacts(dir);
    const events = [];
    const tags = [];
    const actual = native(args, (kind, value) => {
      if (kind === 'percent') events.push(value);
      if (kind === 'tag') tags.push(value);
      return false;
    });
    assert.deepEqual(events, progress.events);
    assert.deepEqual(tags, progress.tags);
    assert.ok(actual.elapsedMs >= 0);
    assert.deepEqual({ ...actual, elapsedMs: 0 }, { ...expected, elapsedMs: 0 });
    assert.deepEqual(artifacts(dir), baseline);
    assert.deepEqual(inputBytes(dir), before);
    assert.deepEqual(fs.readFileSync(path.join(dir, '..', 'js', 'plugins.js')), plugin);
    for (const media of ['img', 'audio']) {
      if (args[media === 'img' ? 'decryptImg' : 'decryptAudio']) {
        const [plain, encrypted] = samples[media];
        assert.deepEqual(fs.readFileSync(path.join(dir, 'Extract_' + media, plain)), sampleBytes);
        assert.ok(fs.existsSync(path.join(dir, '..', media, encrypted)));
      }
    }
    if (flags === allText) {
      assert.ok(baseline.texts['ext_javascript.js'].includes(opaque));
      assert.ok(baseline.texts['ext_plugins.txt'].includes(opaque));
      assert.ok(baseline.manifest.entries.some(e => e.mv.conf?.code === 357));
    }
  }
});

function checkGameJsonSurrogates(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-rpg-surrogates-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const dir = path.join(root, 'game', 'www', 'data');
  fs.cpSync(path.resolve(__dirname, '../../../fixtures/rpgmv-basic'), path.join(root, 'game'), { recursive: true });
  const actors = path.join(dir, 'Actors.json');
  const backup = path.join(dir, 'Backup', 'Actors.json');
  const table = JSON.parse(fs.readFileSync(actors, 'utf8'));
  table[1].name = '勇者😀';
  table[1].nickname = 'literal \\uD800';
  const valid = JSON.stringify(table, null, 2).replace('😀', '\\uD83D\\uDE00');
  fs.writeFileSync(actors, valid);
  const report = native({ dir });
  const manifest = JSON.parse(fs.readFileSync(report.manifestPath));
  const entry = manifest.entries.find(item => item.id === 'Actors.json#1.name');
  const extractDir = path.join(dir, 'Extract');
  assert.ok(fs.readFileSync(path.join(extractDir, 'Actors.txt'), 'utf8').includes('勇者😀'));
  applyPatches(extractDir, 'rpgmv', [{ id: entry.id, expectedHash: entry.hash, text: '용사🌙' }]);
  const outputDir = path.join(root, 'translated');
  const apply = () => JSON.parse(rust.rpgApply(JSON.stringify({ dir, outputDir, force: true })));
  const applied = apply();
  assert.ok(applied.ok, JSON.stringify(applied.error));
  const translated = path.join(outputDir, 'data', 'Actors.json');
  const previous = fs.readFileSync(translated);
  assert.equal(JSON.parse(previous)[1].name, '용사🌙');
  assert.equal(JSON.parse(previous)[1].nickname, 'literal \\uD800');
  const priorWorkspace = artifacts(dir);
  const assertDiagnostic = (result, name, unit) => {
    assert.equal(result.ok, false);
    assert.equal(result.error.code, 'E_MAPPING_CORRUPT');
    assert.ok(result.error.message.includes(name));
    assert.equal(result.error.details.fileName, name);
    assert.equal(result.error.details.cause, 'UNPAIRED_UTF16_SURROGATE');
    assert.equal(result.error.details.codeUnit, unit);
    assert.ok(result.error.details.line > 0 && result.error.details.column > 0);
  };
  for (const [escape, unit] of [['\\uD800', 'U+D800'], ['\\uDc01', 'U+DC01']]) {
    const bad = valid.replace('\\uD83D\\uDE00', escape);
    fs.writeFileSync(actors, bad);
    assertDiagnostic(JSON.parse(rust.rpgExtract(JSON.stringify({ dir, force: true }))), 'Actors.json', unit);
    assert.equal(fs.readFileSync(actors, 'utf8'), bad);
    assert.deepEqual(artifacts(dir), priorWorkspace);
    fs.writeFileSync(actors, valid);
    fs.writeFileSync(backup, bad);
    const refused = apply();
    assertDiagnostic(refused, 'Actors.json', unit);
    assert.equal(refused.error.details.filePath, backup);
    assert.equal(fs.readFileSync(actors, 'utf8'), valid);
    assert.equal(fs.readFileSync(backup, 'utf8'), bad);
    assert.deepEqual(fs.readFileSync(translated), previous);
    fs.writeFileSync(backup, valid);
  }
  // Extraction copies an unselected table as bytes. Apply's structural check parses game JSON.
  const opaqueJson = '["\\udfff"]';
  fs.writeFileSync(path.join(dir, 'Animations.json'), opaqueJson);
  native({ dir, force: true });
  assert.equal(fs.readFileSync(path.join(dir, 'Backup', 'Animations.json'), 'utf8'), opaqueJson);
  const blocked = apply();
  assert.equal(blocked.error.code, 'E_VERIFY_FAILED');
  const issue = blocked.error.details.validation.issues.find(i => i.file === 'Animations.json');
  assert.equal(issue.code, 'RPG_JSON_PARSE_ERROR');
  assert.ok(issue.message.includes('U+DFFF'));
  assert.deepEqual(fs.readFileSync(translated), previous);
}

test('RPG extraction preserves prior outputs on existing workspace, corrupt input, and ambiguous virtual names', t => {
  checkGameJsonSurrogates(t);
  const dir = fixture(t);
  native({ dir });
  const baseline = artifacts(dir);
  const fail = (code, more) => {
    const result = JSON.parse(rust.rpgExtract(JSON.stringify({ dir, ...more })));
    assert.equal(result.ok, false);
    assert.equal(result.error.code, code);
    assert.deepEqual(artifacts(dir), baseline);
    assert.equal(fs.readdirSync(dir).some(n => n.startsWith('.tsukuru-rpg-extract')), false);
  };
  fail('E_EXTRACT_EXISTS', {});
  const cancelled = JSON.parse(rust.rpgExtract(JSON.stringify({ dir, force: true }), () => true));
  assert.equal(cancelled.error.code, 'E_OPERATION_CANCELLED');
  assert.deepEqual(artifacts(dir), baseline);
  fs.writeFileSync(path.join(dir, 'ext_plugins.json'), '[]');
  fail('E_OUTPUT_CONFLICT', { force: true, ext_plugin: true });
  fs.writeFileSync(path.join(dir, 'CommonEvents.json'), '[null,{"list":[null]}]');
  fail('E_MAPPING_CORRUPT', { force: true });
  fs.writeFileSync(path.join(dir, 'Actors.json'), '{');
  fail('E_MAPPING_CORRUPT', { force: true });
});
