const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const zlib = require('node:zlib');
const { loadRustAddon } = require('../../scripts/load-rust-addon.js');
const { RpgMakerService } = require('../../.build/app/src/js/rpgmv/RpgMakerService.js');
const { parseRpgMessageCsv } = require('../../.build/app/src/js/rpgmv/translation.js');
const { readRpgDataPath } = require('../../.build/app/src/js/rpgmv/applyPlan.js');
const { applyPatches } = require('../../.build/app/src/cli/patcher.js');
const { createOperationContext, createRpgState } = require('../../.build/app/src/core/context.js');
const { CapturingProgressSink, CapturingLogger } = require('../../.build/app/src/core/sinks.js');
const { settings } = require('../../.build/app/src/js/rpgmv/datas.js');
const native = loadRustAddon('engine-napi-rs');

function compare(node, json) {
  const actual = JSON.parse(json);
  let value;
  try { value = node(); }
  catch (e) {
    assert.equal(actual.ok, false);
    assert.equal(actual.error.code, e.code);
    assert.equal(actual.error.message, e.message);
    assert.deepEqual(actual.error.details, e.details);
    return;
  }
  assert.deepEqual(actual, { ok: true, value: JSON.parse(JSON.stringify(value)) });
}

test('RPG message CSV matches Node quoted delimiters, BOM, duplicate keys, empty rows and strict failures', () => {
  for (const src of ['\ufeffa,"line\r\n한글,終"\r\nb,"q""😀"\r\n', '', 'a', 'a,b,c\n', '"unclosed', 'a,"b"q',
    '   "key",  "value""!"  \n', '\r\nx,\n', '0,zero\n0,again', 'a,b\tc', '""', '   \n', ',\n', '__proto__,safe']) {
    for (const strict of [false, true]) compare(() => parseRpgMessageCsv(src, strict), native.rpgParseMessageCsv(src, strict));
  }
});

test('RPG data paths match Node reads and mapping diagnostics', () => {
  for (const [data, key] of [
    [[null, { name: '名前😀' }], '1.name'], [{ '0': { t: '' } }, '0.t'], [{ x: null }, 'x.y'],
    [['a'], '01'], [['a'], 'length'], [['a'], 'length.x'], [[], '0'], [{ '': 'x' }, ''],
    [{ a: { b: 1 } }, 'a.b'], [{ a: {} }, 'a.__proto__'], [{ x: 'x' }, 'x..k'], [{ b: { '0': 'z' } }, 'b.0'],
  ]) compare(() => readRpgDataPath(data, key), native.rpgReadDataPath(JSON.stringify(data), key));
});

async function fixture(t, { prepare, rpgSettings, extractOptions, actorText = '이름😀' } = {}) {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-rust-rpg-apply-'));
  t.after(() => fs.rmSync(temp, { recursive: true, force: true }));
  const game = path.join(temp, 'game');
  fs.cpSync(path.resolve(__dirname, '../../../fixtures/rpgmv-basic'), game, { recursive: true });
  const dir = path.join(game, 'www/data');
  if (prepare) prepare(dir);
  const context = createOperationContext(new CapturingProgressSink(), new CapturingLogger(), { rpg: createRpgState({ ...settings, ...rpgSettings }) });
  const svc = new RpgMakerService(context);
  const extracted = await svc.extract({ dir, ext_note: true, ...extractOptions });
  const entries = JSON.parse(fs.readFileSync(extracted.manifestPath)).entries;
  const actor = entries.find(e => e.id === 'Actors.json#1.name');
  assert.ok(actor);
  applyPatches(path.join(dir, 'Extract'), 'rpgmv', [{ id: actor.id, expectedHash: actor.hash, text: actorText }]);
  return { temp, dir, svc, entries };
}

function tree(dir, root = dir) {
  const found = {};
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const file = path.join(dir, entry.name);
    if (entry.isDirectory()) Object.assign(found, tree(file, root));
    else found[path.relative(root, file)] = fs.readFileSync(file);
  }
  return found;
}

test('RPG native apply matches Node Completed, custom and legacy output contracts', async t => {
  const { temp, dir, svc } = await fixture(t);
  const apply = opts => JSON.parse(native.rpgApply(JSON.stringify({ dir, ...opts })));
  const source = fs.readFileSync(path.join(dir, 'Actors.json'));
  const oracle = path.join(temp, 'node');
  const expected = await svc.apply({ dir, outputDir: oracle });
  const result = apply({});
  assert.equal(result.ok, true, JSON.stringify(result.error));
  const completed = path.join(dir, 'Completed');
  assert.deepEqual(tree(completed), tree(oracle));
  const normalized = (report, root) => ({ ...report, elapsedMs: 0, appliedFiles: report.appliedFiles.map(f => path.relative(root, f)) });
  assert.deepEqual(normalized(result.value, completed), normalized(expected, oracle));
  const custom = path.join(temp, 'custom');
  fs.mkdirSync(custom);
  fs.writeFileSync(path.join(custom, 'keep.txt'), 'prior');
  for (const target of [custom, path.join(dir, 'Backup'), path.join(dir, 'Extract/x')]) {
    assert.equal(apply({ outputDir: target, force: target !== custom }).error.code, 'E_OUTPUT_CONFLICT');
  }
  assert.equal(fs.readFileSync(path.join(custom, 'keep.txt'), 'utf8'), 'prior');
  for (const instantapply of [false, true]) {
    const options = { dir, outputDir: custom, force: true, instantapply };
    const result = JSON.parse(native.rpgApply(JSON.stringify(options), kind => kind === 'percent'));
    assert.equal(result.error.code, 'E_OPERATION_CANCELLED');
    assert.deepEqual(fs.readFileSync(path.join(dir, 'Actors.json')), source);
    assert.equal(fs.readFileSync(path.join(custom, 'keep.txt'), 'utf8'), 'prior');
  }
  assert.equal(apply({ outputDir: custom, force: true }).ok, true);
  assert.deepEqual(tree(custom), tree(oracle));
  assert.deepEqual(fs.readFileSync(path.join(dir, 'Actors.json')), source);
  const installed = apply({ instantapply: true });
  assert.equal(installed.ok, true, JSON.stringify(installed.error));
  assert.deepEqual(fs.readFileSync(path.join(dir, 'Actors.json')), fs.readFileSync(path.join(oracle, 'data/Actors.json')));
  assert.ok(installed.value.appliedFiles.includes(path.join(dir, 'Actors.json')));
});

test('RPG native apply expands external messages and preserves output on missing reference', async t => {
  const { temp, dir, svc } = await fixture(t, {
    prepare(dir) {
      const actorFile = path.join(dir, 'Actors.json');
      const actors = JSON.parse(fs.readFileSync(actorFile));
      actors[1].name = '\\M[greeting]';
      fs.writeFileSync(actorFile, JSON.stringify(actors));
      fs.writeFileSync(path.join(dir, 'ExternMessage.csv'), 'greeting,"\\FF[1]Original, message"\n');
    },
    rpgSettings: { ExternMsgJson: false, JsonChangeLine: true },
    extractOptions: { exJson: true },
    actorText: '\\FF[1]번역 메시지',
  });
  const node = path.join(temp, 'node'), rust = path.join(temp, 'native');
  const expected = await svc.apply({ dir, outputDir: node });
  const opts = { dir, outputDir: rust, force: true, settings: { JsonChangeLine: true } };
  const actual = JSON.parse(native.rpgApply(JSON.stringify(opts)));
  assert.equal(actual.ok, true, JSON.stringify(actual.error));
  assert.deepEqual(tree(rust), tree(node));
  assert.deepEqual(actual.value.translationQuality, expected.translationQuality);
  const before = tree(rust);
  for (const subdir of ['Backup', '']) fs.unlinkSync(path.join(dir, subdir, 'ExternMessage.csv'));
  const failure = JSON.parse(native.rpgApply(JSON.stringify(opts)));
  assert.equal(failure.error.code, 'E_TRANSLATION_LINT');
  assert.equal(failure.error.details.code, 'RPG_TRANSLATION_SOURCE_UNAVAILABLE');
  await assert.rejects(svc.apply({ ...opts, outputDir: node }), e => {
    assert.equal(failure.error.message, e.message);
    assert.deepEqual(failure.error.details, e.details);
    return true;
  });
  assert.deepEqual(tree(rust), before);
});

test('RPG native apply matches MZ commands, autoline, YAML and comment settings', async t => {
  const { temp, dir, svc, entries } = await fixture(t, {
    prepare(dir) {
      const file = path.join(dir, 'Map001.json');
      const map = JSON.parse(fs.readFileSync(file));
      const commands = map.events[1].pages[0].list;
      commands[0].parameters.push('마을 주민');
      commands.splice(-1, 0, { code: 357, indent: 0, parameters: ['UI', 'show', 'Show', { text: '원문' }] });
      fs.writeFileSync(file, JSON.stringify(map));
    },
    extractOptions: { ext_src: true },
  });
  const message = entries.find(e => e.id === 'Map001.json#events.1.pages.0.list.1.parameters.0');
  assert.ok(message);
  const text = '모험가 여러분 이 마을에 오신 것을 환영합니다 긴 메시지의 줄 바꿈을 확인합니다';
  const plugin = entries.find(e => e.mv?.conf?.code === 357 && e.dataPath.endsWith('.text'));
  assert.ok(plugin);
  applyPatches(path.join(dir, 'Extract'), 'rpgmv', [
    { id: message.id, expectedHash: message.hash, text },
    { id: plugin.id, expectedHash: plugin.hash, text: '번역' },
  ]);
  for (const [index, options] of [{ autoline: true }, { useYaml: true, isComment: true }].entries()) {
    const node = path.join(temp, 'node' + index), rust = path.join(temp, 'rust' + index);
    const expected = await svc.apply({ dir, outputDir: node, ...options });
    const actual = JSON.parse(native.rpgApply(JSON.stringify({ dir, outputDir: rust, ...options })));
    assert.equal(actual.ok, true, JSON.stringify(actual.error));
    assert.deepEqual(actual.value.translationQuality, expected.translationQuality);
    assert.deepEqual(tree(rust), tree(node));
    if (options.autoline) {
      const map = JSON.parse(fs.readFileSync(path.join(rust, 'data', 'Map001.json')));
      assert.match(map.events[1].pages[0].list[1].parameters[0], /\n/);
      assert.equal(map.events[1].pages[0].list[3].parameters[3].text, '번역');
    }
  }
});

test('RPG native apply reads legacy decimal mapping line ends without a manifest', async t => {
  const { temp, dir, svc } = await fixture(t);
  fs.unlinkSync(path.join(dir, 'Extract', 'manifest.json'));
  const metadata = path.join(dir, '.extracteddata');
  const original = zlib.inflateSync(fs.readFileSync(metadata)).toString('utf8');
  const compatible = original.replace(/("m":)(\d+)(?=[,}])/g, '$1$2.0');
  assert.notEqual(original, compatible);
  fs.writeFileSync(metadata, zlib.deflateSync(compatible));
  const node = path.join(temp, 'node'), rust = path.join(temp, 'rust');
  const expected = await svc.apply({ dir, outputDir: node });
  const actual = JSON.parse(native.rpgApply(JSON.stringify({ dir, outputDir: rust })));
  assert.equal(actual.ok, true, JSON.stringify(actual.error));
  assert.deepEqual(actual.value.translationQuality, expected.translationQuality);
  assert.deepEqual(tree(rust), tree(node));
});

test('RPG native apply preserves an unchanged plugin registry and writes translated registry and CSV bytes', async t => {
  const registry = '// registry\r\nvar $plugins =\n' + JSON.stringify([
    { name: 'UiPlugin', status: true, description: '', parameters: { label: '日本語ラベル' } },
  ], null, 2) + ';\r\n';
  const { temp, dir, svc, entries } = await fixture(t, {
    prepare(dir) {
      const js = path.join(dir, '..', 'js');
      fs.mkdirSync(js, { recursive: true });
      fs.writeFileSync(path.join(js, 'plugins.js'), registry);
      fs.writeFileSync(path.join(dir, 'ExternMessage.csv'), 'msg,"原文,メッセージ"\nm|k,別の行\n');
    },
    extractOptions: { ext_plugin: true, exJson: true },
  });
  const plugin = entries.find(e => e.sourceFile.endsWith('/ext_plugins.json') && e.dataPath.endsWith('.label'));
  const csv = entries.find(e => e.sourceFile.endsWith('/ExternMsgcsv.json') && e.dataPath === 'msg');
  assert.ok(plugin && csv);
  const rust = path.join(temp, 'rust'), node = path.join(temp, 'node');
  for (const changed of [false, true]) {
    if (changed) {
      applyPatches(path.join(dir, 'Extract'), 'rpgmv', [
        { id: plugin.id, expectedHash: plugin.hash, text: '메뉴' },
        { id: csv.id, expectedHash: csv.hash, text: '대사|구분, "인용"' },
      ]);
    }
    const expected = await svc.apply({ dir, outputDir: node });
    const actual = JSON.parse(native.rpgApply(JSON.stringify({ dir, outputDir: rust })));
    assert.equal(actual.ok, true, JSON.stringify(actual.error));
    assert.deepEqual(actual.value.translationQuality, expected.translationQuality);
    assert.deepEqual(tree(rust), tree(node));
    const output = fs.readFileSync(path.join(rust, 'js/plugins.js'), 'utf8');
    assert.match(fs.readFileSync(path.join(rust, 'data/ExternMessage.csv'), 'utf8'), /"m\|k",/);
    if (changed) assert.match(output, /메뉴/);
    else assert.equal(output, registry);
    assert.equal(fs.readFileSync(path.join(dir, '../js/plugins.js'), 'utf8'), registry);
  }
});
