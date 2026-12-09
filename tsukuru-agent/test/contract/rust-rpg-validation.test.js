const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const { loadRustAddon } = require('../../scripts/load-rust-addon');
const { inspectRpgProject } = require('../../.build/app/src/core/validation/engines/rpg');
const { assertRpgPluginSourceMatchesBackup } = require('../../.build/app/src/js/rpgmv/outputValidation');
const edtool = require('../../.build/app/src/js/rpgmv/edtool');
const rust = loadRustAddon('engine-napi-rs');

function temp(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'rpg-native-validation-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return root;
}
function write(root, file, value) {
  fs.writeFileSync(path.join(root, file), JSON.stringify(value));
}
function inspect(root, manifest) {
  const rs = JSON.parse(rust.rpgInspect(root, JSON.stringify(manifest)));
  assert.equal(rs.ok, true, JSON.stringify(rs.error));
  assert.deepEqual(rs.value, inspectRpgProject(root, manifest));
  return rs.value;
}
test('Rust RPG validation matches Node source/extract mappings, parse counters and baseline reference classification', t => {
  const root = temp(t), extract = path.join(root, 'Extract'), backup = path.join(root, 'Backup');
  fs.mkdirSync(extract);
  fs.mkdirSync(backup);
  const actors = [null, { id: 1, classId: 9, name: 'Hero' }];
  write(backup, 'Actors.json', actors);
  write(backup, 'MapInfos.json', [null, { id: 1 }]);
  const portable = inspect(root, {});
  assert.ok(portable.ok);
  assert.equal(portable.issues.length, 2);
  const entry = { id: 'hero', sourceFile: 'Backup/Actors.json', dataPath: '1.name', extractFile: 'Actors.txt',
    lineStart: 0, lineEnd: 1, hash: crypto.createHash('sha256').update('주인공').digest('hex') };
  fs.writeFileSync(path.join(extract, 'Actors.txt'), '주인공\n');
  assert.equal(inspect(root, {entries:[entry]}).validEntries, 1);
  write(root, 'Actors.json', actors);
  write(root, 'MapInfos.json', [null, {id:1}, {id:2}]);
  write(root, 'System.json', {startMapId:3});
  write(root, 'Troops.json', [null, {id:6, members:[{enemyId:1}]}]);
  write(root, 'Map002.json', {events:[null,{pages:[{list:[
    {code:117,parameters:[2]}, {code:201,parameters:[0,9]}, {code:201,parameters:[1,9]},
  ]}]}]});
  fs.writeFileSync(path.join(root, 'Other.json'), '{');
  fs.writeFileSync(path.join(root, 'Invalid.json'), Buffer.from([255]));
  const invalid = inspect(root, {entries:[entry, {...entry, id:'hero', lineEnd:5, dataPath:'00.name'},
    {id:'absent', sourceFile:'../missing', extractFile:'bad.txt'}, {...entry, id:'digest', hash:'x'},
    {...entry, id:'comment', dataPath:'99', mv:{conf:{isComment:true}}}]});
  assert.equal(invalid.invalidEntries, 3);
  assert.ok(invalid.issues.some(i => i.code === 'RPG_REFERENCE_MISSING_BASELINE'));
  assert.ok(invalid.issues.some(i => i.code === 'RPG_REFERENCE_MISSING'));
  assert.equal(invalid.encodingCounts.unknown, 2);
});

test('Rust RPG source diagnostics retain malformed JSON positions and reject linked Backup folders', t => {
  const root = temp(t);
  const outside = temp(t);
  write(outside, 'Actors.json', [null, { id: 4 }]);
  fs.symlinkSync(outside, path.join(root, 'Backup'), 'junction');
  fs.mkdirSync(path.join(root, 'Extract'));
  fs.writeFileSync(path.join(root, 'Extract', 'Notes.txt'), 'source');
  const bad = ['{', '{"文":', '["hello"', '{"A":1,}', '[] trailing', 'undefined', '["문자", nope]',
    '[1 0]', '{"key" ]', '{"key":"value"', '{"a":[],', '[-01]', '1.', '1e+', '-', '"\\uX"', '"\\'];
  const entries = bad.map((source, i) => {
    const sourceFile = `Broken${i}.json`;
    fs.writeFileSync(path.join(root, sourceFile), source);
    return { id: `note-${i}`, sourceFile, dataPath:'note', extractFile:'Notes.txt',
      lineStart:0, lineEnd:1, hash:crypto.createHash('sha256').update('source').digest('hex') };
  });
  entries.push({...entries[0], id:'folder', sourceFile:'Extract'});
  const report = inspect(root, {entries});
  assert.equal(report.invalidEntries, entries.length);
  assert.ok(report.issues.some(i => i.code === 'RPG_LINKED_PATH'));
  assert.equal(report.filesChecked, bad.length);
});

test('Rust and Node bind protected plugin parameters to the same static source registry', t => {
  const game = temp(t), root = path.join(game, 'data'), script = path.join(game, 'js', 'plugins.js');
  for (const dir of ['data/Extract', 'data/Backup', 'js']) fs.mkdirSync(path.join(game, dir), {recursive:true});
  const plugins = [{name:'Fixture', parameters:{Message:'원문'}}];
  const bucket = {data:{0:{m:1, val:'0.parameters.Message', qpath:''}}};
  write(path.join(root, 'Backup'), 'ext_plugins.json', plugins);
  fs.writeFileSync(path.join(root, 'Extract', 'ext_plugins.txt'), '원문');
  edtool.write(root, {main:{'ext_plugins.json':bucket}});
  function compare(source, expected) {
    fs.writeFileSync(script, source);
    let node;
    try { node = {ok:true, value:assertRpgPluginSourceMatchesBackup(root)}; }
    catch (err) { node = {ok:false, error:{code:err.code, message:err.message, ...(err.details && {details:err.details})}}; }
    const native = JSON.parse(rust.rpgAssertPluginSourceMatchesBackup(root));
    assert.deepEqual(native, node, source);
    assert.equal(native.ok ? native.value : native.error.code, expected);
    assert.equal(fs.readFileSync(script, 'utf8'), source);
  }
  const literal = JSON.stringify(plugins);
  compare(`// registry\nvar $plugins = ${literal};;`, true);
  compare(`$plugins = (${literal});`, true);
  compare(`"use strict"; var $plugins = ${literal};`, 'E_VERIFY_FAILED');
  compare(`const label = "Fixture"; var $plugins = ${literal};`, 'E_VERIFY_FAILED');
  compare('var $plugins = [];', 'E_SOURCE_CHANGED');
  bucket.data[0].val = '0.name';
  edtool.write(root, {main:{'ext_plugins.json':bucket}});
  compare(`var $plugins = ${literal};`, 'E_VERIFY_FAILED');
});
