const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');

const { loadRustAddon } = require('../../scripts/load-rust-addon');
const { buildRpgManifest } = require('../../.build/app/src/core/manifestBuild');
const { sha256Text } = require('../../.build/app/src/core/manifest');
const { validateContract } = require('../../.build/app/src/core/contracts/schemaRegistry');
const { recoverRpgManifest } = require('../../.build/app/src/cli/manifestRecovery');
const { loadRpgApplyPlan } = require('../../.build/app/src/js/rpgmv/applyPlan');
const { planRpgTranslations } = require('../../.build/app/src/js/rpgmv/translation');
const { buildRpgReview } = require('../../.build/app/src/js/rpgmv/review');
const edtool = require('../../.build/app/src/js/rpgmv/edtool');
const native = loadRustAddon('engine-napi-rs');
const json = JSON.stringify;

function unwrap(encoded) {
  const result = JSON.parse(encoded);
  assert.equal(result.ok, true, json(result.error));
  return result.value;
}

function pack(t) {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-rpg-review-recover-'));
  t.after(() => fs.rmSync(temp, { recursive: true, force: true }));
  const root = path.join(temp, 'data');
  const extract = path.join(root, 'Extract');
  fs.mkdirSync(path.join(root, 'Backup'), { recursive: true });
  fs.mkdirSync(extract);
  const message = (code, indent, parameters) => ({ code, indent, parameters });
  const sources = ['雪山と雪', '🔮 영웅', '次'];
  const current = ['눈산과 눈', '🔮 영웅', '다음'];
  const commands = [
    message(101, 0, ['Face', 0, 0, 2, '안내원']),
    message(401, 0, [sources[0]]),
    message(401, 0, [sources[1]]),
    message(101, 0, ['', 0, 0, 2, '\\N[1]']),
    message(401, 0, [sources[2]]),
  ];
  const name = 'Map001.json';
  const map = { odd: 1e-7, events: [null, { pages: [{ list: commands }] }] };
  fs.writeFileSync(path.join(root, 'Backup', name), '\ufeff' + json(map));
  const main = { [name]: { data: {} } };
  for (const [index, cmd] of [1, 2, 4].entries()) {
    main[name].data[index] = { val: 'events.1.pages.0.list.' + cmd + '.parameters.0', origin: name,
      originText: sources[index], qpath: 'event', conf: { type: 'event', code: 401 }, m: index + 1 };
  }
  const manifest = buildRpgManifest(main);
  manifest.entries.forEach((entry, i) => { entry.hash = sha256Text(current[i]); });
  const manifestPath = path.join(extract, 'manifest.json');
  fs.writeFileSync(manifestPath, json(manifest, null, 2) + '\n');
  fs.writeFileSync(path.join(extract, 'Map001.txt'), current.join('\n'));
  edtool.write(root, { main });
  return { temp, root, extract, main, manifest, manifestPath };
}

test('Rust RPG review matches row, group, glossary and workspace hashes from the Node plan', t => {
  const { temp, root, manifest } = pack(t);
  const plan = loadRpgApplyPlan(root);
  const { translations } = planRpgTranslations(plan);
  const ids = manifest.entries.map(e => e.id);
  const preview = { sourceLanguage: 'ja', targetLanguage: 'ko', glossary: { version: '1', entries: [
    { term: '雪', translation: '초안', priority: 'derived' },
    { term: '雪山', translation: '설산', priority: 'manual' },
    { term: '雪', translation: '눈', priority: 'user' },
    { term: '🔮', translation: '수정구', priority: 'user' },
  ] } };
  const encodedPlan = json({ buckets: plan.buckets, backups: Object.fromEntries(plan.backups) });
  for (const options of [{}, { offset: 1, limit: 1 }, { entryIds: [ids[2], ids[0]], preview },
    { limit: 1, preview: { ...preview, maxTerms: 1 } }]) {
    const expected = buildRpgReview(plan, manifest, translations, options);
    const direct = unwrap(native.rpgReview(encodedPlan, json(manifest), json(translations), json(options)));
    assert.equal(json(direct), json(expected));
    const fromWorkspace = unwrap(native.rpgReviewWorkspace(root, json(options)));
    assert.equal(json(fromWorkspace), json(expected));
    assert.equal(validateContract('review', 1, fromWorkspace).ok, true);
  }
  for (const options of [{ entryIds: [ids[0], ids[0]] }, { offset: 90 },
    { preview: { ...preview, glossary: { version: '2', entries: [
      { term: '雪', translation: 'A', priority: 'manual' }, { term: '雪', translation: 'B', priority: 'manual' },
    ] } } }]) {
    let error;
    try { buildRpgReview(plan, manifest, translations, options); } catch (e) { error = e; }
    const result = JSON.parse(native.rpgReviewWorkspace(root, json(options)));
    assert.equal(result.error.code, error.code);
    assert.equal(result.error.message, error.message);
  }
  const target = path.join(temp, 'private-review.json');
  const request = { schemaVersion: 2, projectPath: root, options: { review: { reportPath: target, preview } } };
  const publish = () => JSON.parse(native.rpgPublishReview(root, json(request), json({ invalidEntries: 0 })));
  assert.equal(publish().value.artifact, target);
  assert.deepEqual(JSON.parse(fs.readFileSync(target)), buildRpgReview(plan, manifest, translations, { preview }));
  assert.equal(publish().error.code, 'E_OUTPUT_CONFLICT');
  request.options.review.reportPath = path.join(root, 'private-review.json');
  assert.equal(publish().error.code, 'E_REQUEST_INVALID');
  assert.equal(fs.existsSync(request.options.review.reportPath), false);
});

test('Rust manifest recovery matches Node conflict, dry-run, backup naming, hashes and output bytes', t => {
  const { root, extract, main, manifestPath } = pack(t);
  const old = Buffer.from('{"entries":[{"id":"placeholder","hash":"old"}]}');
  fs.writeFileSync(manifestPath, old);
  const occupied = path.join(extract, 'manifest.pre-recovery.json');
  fs.writeFileSync(occupied, 'previous');
  const backup = path.join(extract, 'manifest.pre-recovery.1.json');
  for (const policy of ['fail-if-present', 'backup-and-replace']) {
    const opts = { dryRun: true, conflictPolicy: policy };
    const expected = recoverRpgManifest(root, main, opts);
    assert.equal(json(unwrap(native.rpgRecoverWorkspace(root, json(opts)))), json(expected));
    assert.deepEqual(fs.readFileSync(manifestPath), old);
    assert.equal(fs.existsSync(backup), false);
  }
  const relative = path.relative(process.cwd(), root).split(path.sep).join('/');
  const planned = { dryRun: true };
  assert.equal(json(unwrap(native.rpgRecoverWorkspace(relative, json(planned)))),
    json(recoverRpgManifest(relative, main, planned)));
  const refused = JSON.parse(native.rpgRecover(root, json(main), json({ conflictPolicy: 'fail-if-present' })));
  assert.equal(refused.error.code, 'E_OUTPUT_CONFLICT');
  const expected = recoverRpgManifest(root, main);
  const expectedBytes = fs.readFileSync(manifestPath, 'utf8');
  fs.unlinkSync(backup);
  fs.writeFileSync(manifestPath, old);
  assert.deepEqual(unwrap(native.rpgRecoverWorkspace(root, '{}')), expected);
  assert.deepEqual(fs.readFileSync(backup), old);
  assert.equal(fs.readFileSync(occupied, 'utf8'), 'previous');
  const dropTimestamp = raw => raw.replace(/("createdAt": ")[^"]+/, '$1<TIMESTAMP>');
  assert.equal(dropTimestamp(fs.readFileSync(manifestPath, 'utf8')), dropTimestamp(expectedBytes));
  fs.unlinkSync(manifestPath);
  const first = unwrap(native.rpgRecoverWorkspace(root, json({conflictPolicy:'fail-if-present'})));
  assert.equal(first.wouldReplaceExisting, false);
  assert.equal(first.backupPath, undefined);
});

test('Rust recovery validates every mapping before writing and reproduces JS parseInt line keys', t => {
  const { root, main, manifestPath } = pack(t);
  const original = fs.readFileSync(manifestPath);
  for (const alter of [
    mapping => { mapping['Map001.json'].data[1].val = mapping['Map001.json'].data[0].val; },
    mapping => { mapping['Map001.json'].data[0].val = 'events.99.name'; },
    mapping => { mapping['Map001.json'].data[0].val = 'events.constructor'; },
    mapping => { mapping['Map001.json'].data[0].m = '1'; },
    mapping => {
      const data = mapping['Map001.json'].data;
      data.invalid = data[0]; delete data[0];
    },
  ]) {
    const changed = structuredClone(main);
    alter(changed);
    let error;
    try { recoverRpgManifest(root, changed); } catch (e) { error = e; }
    assert.ok(error);
    const result = JSON.parse(native.rpgRecover(root, json(changed), '{}'));
    assert.equal(result.error.code, error.code);
    assert.equal(result.error.message, error.message);
    assert.deepEqual(fs.readFileSync(manifestPath), original);
  }
  const changed = structuredClone(main);
  const data = changed['Map001.json'].data;
  data['0x0tail'] = { ...data[0], conf: null };
  delete data[0];
  const options = {dryRun:true};
  assert.deepEqual(unwrap(native.rpgRecover(root, json(changed), json(options))), recoverRpgManifest(root,changed,options));
});
