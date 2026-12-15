const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');

const app = path.resolve(__dirname, '../..');
const binary = path.join(app, 'rust/target/release', process.platform === 'win32' ? 'tsukuru-agent.exe' : 'tsukuru-agent');
const fixtures = path.join(app, 'rust/app-cases/files/rust/record-fixtures');
const nodeCli = path.join(app, '.build/app/src/cli/main.js');

test.before(() => {
  const built = spawnSync('cargo', ['build', '--release', '--locked', '--manifest-path', 'rust/Cargo.toml',
    '-p', 'tsukuru-agent'], { cwd: app, encoding: 'utf8', windowsHide: true });
  assert.equal(built.status, 0, built.stderr || String(built.error));
});

function sandbox(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-standalone-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return root;
}

function standalone(root) {
  const env = { ...process.env, RUST_ANYTHING_FALLBACK_LOG: path.join(root, 'fallback') };
  for (const key of Object.keys(env)) {
    if (key.toUpperCase() === 'PATH' || key.startsWith('RUST_ANYTHING_UNIT_')) delete env[key];
  }
  env.PATH = root;
  return env;
}

test('Rust CLI validates requests in an empty directory without Node on PATH', t => {
  const root = sandbox(t);
  const env = standalone(root);
  for (const args of [[], ['unknown'], ['run'], ['run', '--request', '-']]) {
    const proc = spawnSync(binary, args, { cwd: root, env, encoding: 'utf8', input: '{', windowsHide: true });
    assert.equal(proc.status, 1, proc.stderr || String(proc.error));
    assert.equal(JSON.parse(proc.stdout).error.code, 'E_REQUEST_INVALID');
    assert.equal(fs.readFileSync(env.RUST_ANYTHING_FALLBACK_LOG, 'utf8'), '');
  }
});

function request(operation, projectPath, extra = {}) {
  return { schemaVersion: 2, operation, projectPath, ...extra };
}

function invoke(root, input, runtime = 'native', expected = 0) {
  const node = runtime === 'node';
  const env = runtime === 'native' ? standalone(root) : { ...process.env };
  if (runtime.startsWith('switch:')) {
    env['RUST_ANYTHING_UNIT_' + runtime.slice(7)] = 'original';
    env.RUST_ANYTHING_FALLBACK_LOG = path.join(root, 'switched');
  }
  const args = [...(node ? [nodeCli] : []), 'run', '--request', '-'];
  const proc = spawnSync(node ? process.execPath : binary, args, {
    cwd: root, input: JSON.stringify(input), env, encoding: 'utf8', windowsHide: true, timeout: 60000,
  });
  assert.equal(proc.status, expected, proc.stdout || proc.stderr || String(proc.error));
  const result = JSON.parse(proc.stdout);
  assert.equal(result.ok, expected === 0);
  if (runtime === 'native') assert.equal(fs.readFileSync(env.RUST_ANYTHING_FALLBACK_LOG, 'utf8'), '');
  if (result.stats.performance) {
    assert.match(proc.stderr, /\[progress-event\]/);
    assert.ok(result.stats.performance.operationId);
    delete result.stats.performance;
  }
  if (result.stats.resources) delete result.stats.resources.freeTempBytes;
  delete result.stats.elapsedMs;
  return result;
}

test('Rust CLI runs all five operations without Node and keeps review contents private', t => {
  const root = sandbox(t);
  const game = path.join(root, '한글 게임');
  const data = path.join(game, 'www/data');
  fs.mkdirSync(data, { recursive: true });
  fs.writeFileSync(path.join(data, 'Actors.json'), JSON.stringify([null, { id: 1, name: 'Alice' }]));
  fs.writeFileSync(path.join(data, 'System.json'), JSON.stringify({ gameTitle: 'Test' }));
  const extract = invoke(root, request('extract', game));
  const manifest = extract.artifacts.find(file => file.endsWith('manifest.json'));
  const actor = JSON.parse(fs.readFileSync(manifest)).entries.find(e => e.id === 'Actors.json#1.name');
  const patch = { id: actor.id, expectedHash: actor.hash, text: '용사' };
  invoke(root, request('patch', game, { patches: [patch] }));
  const outputPath = path.join(root, '번역 결과');
  invoke(root, request('apply', game, { outputPath }));
  assert.equal(JSON.parse(fs.readFileSync(path.join(outputPath, 'data/Actors.json')))[1].name, '용사');
  assert.equal(JSON.parse(fs.readFileSync(path.join(game, 'www/data/Actors.json')))[1].name, 'Alice');
  const reportPath = path.join(root, 'private.json');
  const diagnosticReportPath = path.join(root, 'diagnostics.json');
  invoke(root, request('verify', game, { options: { review: { reportPath }, diagnosticReportPath } }));
  const review = JSON.parse(fs.readFileSync(reportPath));
  assert.ok(review.entries.some(e => e.text === '용사'));
  const diagnostic = fs.readFileSync(diagnosticReportPath, 'utf8');
  assert.equal(JSON.parse(diagnostic).request.options.review, '<omitted-private-review-configuration>');
  assert.doesNotMatch(diagnostic, /용사|Alice|private\.json/);
  fs.unlinkSync(manifest);
  const recovered = invoke(root, request('recover', game));
  assert.equal(recovered.artifacts[0], manifest);
  assert.ok(JSON.parse(fs.readFileSync(manifest)).entries.some(e => e.id === actor.id));
});

test('Rust CLI retains explicit Node switches and reports v1/v2 errors as a single JSON result', t => {
  const root = sandbox(t);
  const game = path.join(fixtures, 'rpgmv-pack');
  const verify = request('verify', game);
  const baseline = invoke(root, verify, 'node');
  for (const mode of ['native', 'switch:CLI_OPS', 'switch:VERIFY']) {
    assert.deepEqual(invoke(root, verify, mode), baseline);
  }
  for (const operation of ['extract', 'patch', 'apply', 'recover']) {
    const missing = request(operation, path.join(root, 'missing'));
    assert.deepEqual(invoke(root, missing, 'switch:' + operation.toUpperCase(), 1),
      invoke(root, missing, 'node', 1));
  }
  // A switch for a different operation must leave this request on the native route.
  assert.deepEqual(invoke(root, verify, 'switch:APPLY'), baseline);
  assert.deepEqual(fs.readFileSync(path.join(root, 'switched'), 'utf8').trim().split(/\r?\n/),
    Array(6).fill('run --request -'));
  const empty = path.join(root, 'unknown');
  fs.mkdirSync(empty);
  for (const input of [
    request('verify', path.join(root, 'missing'), { schemaVersion: 1 }),
    request('verify', empty),
    request('verify', game, { format: 'wolf' }),
    request('verify', game, { options: { resourceLimits: { maxInputBytes: 1 } } }),
    request('patch', game),
    request('verify', game, { options: { invalid: true } }),
  ]) {
    assert.deepEqual(invoke(root, input, 'native', 1), invoke(root, input, 'node', 1));
  }
});

test('standalone CLI reconnects patched MV/MZ and GDevelop workspaces to their original archives', t => {
  const root = sandbox(t);
  for (const compact of [true, false]) {
    const id = compact ? 'asar-rpgmz' : 'nwjs-zip';
    const source = path.join(root, id);
    fs.cpSync(path.join(fixtures, id), source, { recursive: true });
    const workspace = source + '-work';
    const outputPath = source + '-translated';
    const archive = compact ? path.join('resources', 'app.asar') : 'package.nw';
    const before = fs.readFileSync(path.join(source, archive));
    const flags = compact ? { translationPack: true } : { experimentalGdevelopCodeStrings: true };
    invoke(root, request('extract', source, { options: flags, outputPath: workspace }));
    const manifest = path.join(workspace, compact ? 'Extract' : '_Extract', 'manifest.json');
    const { entries } = JSON.parse(fs.readFileSync(manifest));
    const entry = entries.find(e => compact ? e.id === 'Actors.json#1.name' : e.gdevelop.kind === 'code-literal');
    assert.ok(entry);
    invoke(root, request('patch', workspace, {
      patches: [{ id: entry.id, expectedHash: entry.hash, text: '시작' }],
    }));
    const options = { containerSourcePath: source };
    if (!compact) options.experimentalGdevelopCodeStrings = true;
    const report = invoke(root, request('apply', workspace, { outputPath, options }));
    const outputArchive = path.join(outputPath, archive);
    assert.ok(report.artifacts.includes(outputArchive));
    if (compact) {
      const actors = require('@electron/asar').extractFile(outputArchive, path.join('project', 'data', 'Actors.json'));
      assert.equal(JSON.parse(actors)[1].name, '시작');
    } else {
      const AdmZip = require('adm-zip');
      const zip = new AdmZip(outputArchive);
      assert.ok(zip.readAsText('code0.js').includes('시작'));
      assert.deepEqual(zip.readFile('gdjs/runtime.js'), new AdmZip(before).readFile('gdjs/runtime.js'));
    }
    assert.deepEqual(fs.readFileSync(path.join(source, archive)), before);
  }
});

test('standalone CLI preserves CP932 across Wolf v2 and Tyrano extraction, patch and application', t => {
  const root = sandbox(t);
  const iconv = require('iconv-lite');
  const translated = '東京';
  const cp932 = text => iconv.encode(text, 'cp932');
  for (const wolf of [true, false]) {
    const game = path.join(root, wolf ? 'wolf' : 'tyrano');
    const outputPath = game + '-completed';
    const data = path.join(game, 'data');
    fs.mkdirSync(data, { recursive: true });
    const source = path.join(data, wolf ? 'Map001.mps' : 'scenario/first.ks');
    let expected;
    if (wolf) {
      const map = fs.readFileSync(path.join(fixtures, 'wolf-extracted/Game/data/Map001.mps'));
      const original = Buffer.from('こんにちは\0');
      const start = map.indexOf(original);
      assert.ok(start > 24);
      const version2 = text => {
        const header = Buffer.from(map.subarray(0, start));
        const body = cp932(text + '\0');
        header[16] = 0;
        header[24] = 101;
        header.writeInt32LE(body.length, start - 4);
        return Buffer.concat([header, body, map.subarray(start + original.length)]);
      };
      fs.writeFileSync(source, version2('こんにちは'));
      expected = version2(translated);
    } else {
      fs.cpSync(path.join(fixtures, 'tyrano-sjis/data'), data, { recursive: true });
      expected = cp932('[if exp="true"]\n' + translated + '\n[endif]\n');
    }
    const original = fs.readFileSync(source);
    invoke(root, request('extract', game));
    const manifest = path.join(data, '_Extract/manifest.json');
    const patch = text => {
      const [entry] = JSON.parse(fs.readFileSync(manifest)).entries;
      invoke(root, request('patch', game, { patches: [{ id: entry.id, expectedHash: entry.hash, text }] }));
    };
    const before = request('verify', game);
    assert.deepEqual(invoke(root, before).scores, invoke(root, before, 'node').scores);
    patch(translated);
    invoke(root, request('apply', game, { outputPath }));
    const dest = path.join(outputPath, wolf ? 'Map001.mps' : 'data/scenario/first.ks');
    assert.deepEqual(fs.readFileSync(dest), expected);
    const verify = request('verify', game);
    // The original Wolf verifier compares cached source bytes to the patched
    // manifest hash. Preserve its post-patch diagnostic and score.
    const status = wolf ? 1 : 0;
    const baseline = invoke(root, verify, 'node', status);
    const actual = invoke(root, verify, 'native', status);
    assert.deepEqual(actual.scores, baseline.scores);
    assert.deepEqual(actual.validation, baseline.validation);
    if (wolf) assert.match(JSON.stringify(actual.validation), /WOLF_SOURCE_HASH_MISMATCH/);
    patch('한글');
    const failure = invoke(root, request('apply', game, { outputPath, options: { force: true } }), 'native', 1);
    assert.equal(failure.error.code, 'E_ENCODING_UNREPRESENTABLE');
    assert.deepEqual(fs.readFileSync(dest), expected);
    assert.deepEqual(fs.readFileSync(source), original);
  }
});
