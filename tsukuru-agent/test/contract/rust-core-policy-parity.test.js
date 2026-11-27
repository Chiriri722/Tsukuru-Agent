const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');

const { loadRustAddon } = require('../../scripts/load-rust-addon.js');
const { validateContract } = require('../../.build/app/src/core/contracts/schemaRegistry.js');
const { parseExtractManifest } = require('../../.build/app/src/core/contracts/manifestContract.js');
const { finalizeAgentResult } = require('../../.build/app/src/core/contracts/resultContract.js');
const { emptyResult, validateRequest, validateResolvedRequest } = require('../../.build/app/src/core/schema.js');
const { sha256Text, sha256Bytes } = require('../../.build/app/src/core/manifest.js');
const { buildRpgManifest } = require('../../.build/app/src/core/manifestBuild.js');
const { publicErrorMessage } = require('../../.build/app/src/core/publicError.js');
const {
  enumerateRegularFilesWithoutLinks,
  findLinkedPathComponent,
  resolveContainedPathWithoutLinks,
} = require('../../.build/app/src/core/pathSafety.js');
const { inspectResourcePreflight } = require('../../.build/app/src/core/resourcePolicy.js');
const {
  assertDiagnosticReportTarget,
  redactSensitivePaths,
  redactSensitiveValue,
  writeDiagnosticReport,
} = require('../../.build/app/src/core/diagnostics.js');
const {
  inspectTranslations,
  translationQualitySummary,
} = require('../../.build/app/src/core/translationLint.js');
const { loadRpgTranslationDictionary } = require('../../.build/app/src/core/translationDictionary.js');

const rust = loadRustAddon('core-policy-rs');
const appRoot = path.resolve(__dirname, '..', '..');

function runJsOutcome(fn) {
  try {
    return { ok: true, value: fn() };
  } catch (error) {
    return { ok: false, code: error?.code ?? null, message: error?.message ?? String(error) };
  }
}

function makeRng(seed) {
  let state = seed >>> 0;
  return () => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state / 0x100000000;
  };
}

test('core-policy-rs matches Node validateContract, validateRequest, validateResolvedRequest, and finalizeAgentResult across all catalog examples and invalid traps', () => {
  const catalogPath = path.join(appRoot, 'src', 'core', 'contracts', 'examples', 'catalog.json');
  const catalog = JSON.parse(fs.readFileSync(catalogPath, 'utf8'));
  for (const item of catalog) {
    const sample = JSON.parse(fs.readFileSync(path.join(appRoot, 'src', 'core', 'contracts', 'examples', item.file), 'utf8'));
    const jsRes = validateContract(item.kind, item.version, sample);
    const rsRes = JSON.parse(rust.validateContractJson(item.kind, item.version, JSON.stringify(sample)));
    assert.deepEqual(rsRes, jsRes, `validateContract parity failed for ${item.file}`);
  }

  const requestVectors = [
    null,
    [],
    { schemaVersion: 99, operation: 'verify', projectPath: 'x' },
    { schemaVersion: 1, operation: 'verify', projectPath: 'C:\\Demo', options: { legacyExtension: true } },
    { schemaVersion: 2, operation: 'verify', projectPath: 'C:\\Demo', options: { legacyExtension: true } },
    { schemaVersion: 2, operation: 'patch', projectPath: 'C:\\Demo', patches: [] },
    {
      schemaVersion: 2,
      operation: 'patch',
      projectPath: 'C:\\Demo',
      patches: [{ id: 'a#1', expectedHash: 'A'.repeat(64), text: '안녕' }],
    },
    {
      schemaVersion: 2,
      operation: 'apply',
      projectPath: 'C:\\Demo',
      options: { launchProbe: true, launchTimeoutMs: 3000 },
    },
    {
      schemaVersion: 2,
      operation: 'apply',
      projectPath: 'C:\\Demo',
      options: { launchTimeoutMs: 3000 },
    },
    {
      schemaVersion: 2,
      operation: 'recover',
      format: 'wolf',
      projectPath: 'C:\\Demo',
    },
  ];

  for (const raw of requestVectors) {
    const js = runJsOutcome(() => validateRequest(raw));
    const rs = JSON.parse(rust.validateRequestJson(JSON.stringify(raw)));
    assert.equal(rs.ok, js.ok, `validateRequest ok mismatch for ${JSON.stringify(raw)}`);
    if (js.ok) {
      assert.deepEqual(rs.value, js.value);
      for (const fmt of ['rpgmv', 'rpgmz', 'wolf', 'tyrano', 'gdevelop', 'nwjs', 'unknown']) {
        const jsResolved = runJsOutcome(() => validateResolvedRequest(js.value, fmt));
        const rsResolved = JSON.parse(rust.validateResolvedRequestJson(JSON.stringify(rs.value), fmt));
        assert.equal(rsResolved.ok, jsResolved.ok, `validateResolvedRequest mismatch for fmt=${fmt}`);
        if (!jsResolved.ok) assert.equal(rsResolved.error.code, jsResolved.code);
      }
    } else {
      assert.equal(rs.error.code, js.code);
    }
  }

  for (const version of [1, 2]) {
    const base = emptyResult(version);
    base.ok = true;
    base.format = 'rpgmv';
    base.warnings = ['alpha warning', 'beta warning'];
    const jsFinal = finalizeAgentResult(structuredClone(base), version);
    const rsFinal = JSON.parse(rust.finalizeAgentResultJson(JSON.stringify(base), version));
    assert.equal(rsFinal.ok, true);
    assert.deepEqual(rsFinal.value, jsFinal);
    assert.deepEqual(Object.keys(rsFinal.value), Object.keys(jsFinal));
  }
});

test('core-policy-rs matches Node translationLint, publicErrorMessage, manifest, pathSafety, resourcePolicy, diagnostics, and translationDictionary', () => {
  const candidates = [
    { file: 'Actors.txt', entryId: 'Actors.json#1.name', source: 'Alice', text: '앨리스' },
    { file: 'Actors.txt', entryId: 'Actors.json#2.name', source: 'Bob', text: 'ボブ' },
    { file: 'Map001.txt', entryId: 'Map001.json#credits', source: 'Staff', text: 'スタッフ' },
    { file: 'Map001.txt', entryId: 'Map001.json#0', source: '\\N[1] \\C[2] {hero} %1 %d', text: '\\N[2] \\C[2] {hero} %1 %d' },
    { file: 'Map001.txt', entryId: 'Map001.json#1', source: 'Hello {{name}} %% %2$s', text: '안녕 {{name}} %% %2$s' },
    { file: 'Map001.txt', entryId: 'Map001.json#2', source: 'Keep', text: '   ' },
    { file: 'Map001.txt', entryId: 'Map001.json#3', source: 'Clean', text: 'Broken\uFFFD' },
    { file: 'Map001.txt', entryId: 'Map001.json#4', source: '同じ', text: '同じ' },
  ];
  const jsQuality = inspectTranslations(candidates);
  const rsQuality = JSON.parse(rust.inspectTranslationsJson(JSON.stringify(candidates)));
  assert.deepEqual(rsQuality, jsQuality);
  assert.equal(
    rust.translationQualitySummaryNapi(JSON.stringify(rsQuality)) ?? undefined,
    translationQualitySummary(jsQuality),
  );

  for (const msg of [
    'Failed "C:\\Users\\Alice\\game\\data.json" and "/home/bob/out"',
    'file:///C:/Users/Alice/test.txt\n\tsecond line',
    '   ',
    'a'.repeat(600),
  ]) {
    assert.equal(
      rust.publicErrorMessageNapi(msg, 'fallback'),
      publicErrorMessage(new Error(msg), 'fallback'),
    );
  }

  assert.equal(rust.sha256TextNapi('こんにちは😀'), sha256Text('こんにちは😀'));
  assert.equal(rust.sha256BytesNapi(Buffer.from([0, 1, 2, 255])), sha256Bytes(Buffer.from([0, 1, 2, 255])));

  const gb = {
    'Actors.json': { data: { '0': { origin: 'Actors.json', originText: 'Alice', val: '1.name', m: 1, qpath: '' } } },
    'ext_javascript.json': { data: { '0': { origin: 'ext_javascript.json', originText: 'Hi', val: '0', m: 1, qpath: 'js' } } },
  };
  const jsManifest = buildRpgManifest(gb);
  const rsManifest = JSON.parse(rust.buildRpgManifestJson(JSON.stringify(gb)));
  assert.deepEqual(rsManifest.entries, JSON.parse(JSON.stringify(jsManifest.entries)));
  assert.equal(JSON.parse(rust.parseExtractManifestJson(JSON.stringify(jsManifest))).ok, true);
  assert.equal(parseExtractManifest(rsManifest).format, 'rpgmv');

  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-rust-policy-'));
  try {
    const project = path.join(tmp, 'project');
    const extract = path.join(project, 'Extract');
    const trans = path.join(tmp, 'trans');
    fs.mkdirSync(extract, { recursive: true });
    fs.mkdirSync(trans, { recursive: true });
    fs.writeFileSync(path.join(extract, 'Actors.txt'), 'Alice\n', 'utf8');
    fs.writeFileSync(path.join(extract, 'manifest.json'), JSON.stringify(jsManifest, null, 2), 'utf8');
    fs.writeFileSync(path.join(trans, '01_trans.json'), JSON.stringify({
      'Actors.json#1.name': '앨리스',
      'Missing#0': 'skip',
    }), 'utf8');

    const jsFiles = enumerateRegularFilesWithoutLinks(project);
    const rsFiles = JSON.parse(rust.enumerateRegularFilesWithoutLinksJson(project));
    assert.equal(rsFiles.ok, true);
    assert.deepEqual(rsFiles.value, jsFiles);

    for (const rel of ['Extract/Actors.txt', '../outside', '', path.join(tmp, 'abs.txt')]) {
      const jsRes = resolveContainedPathWithoutLinks(project, rel);
      const rsRes = JSON.parse(rust.resolveContainedPathWithoutLinksJson(project, rel));
      assert.deepEqual(rsRes, jsRes);
    }

    if (process.platform === 'win32') {
      const junctionPath = path.join(project, 'junc');
      fs.symlinkSync(trans, junctionPath, 'junction');
      assert.equal(
        rust.findLinkedPathComponentNapi(path.join(junctionPath, '01_trans.json')),
        findLinkedPathComponent(path.join(junctionPath, '01_trans.json')),
      );
      assert.deepEqual(
        JSON.parse(rust.resolveContainedPathWithoutLinksJson(project, 'junc/01_trans.json')),
        resolveContainedPathWithoutLinks(project, 'junc/01_trans.json'),
      );
      fs.rmSync(junctionPath, { recursive: true, force: true });
    }

    const jsPreflight = inspectResourcePreflight(project, 'extract', { maxFiles: 10 }, { freeSpaceBytes: () => 500000 });
    const rsPreflight = JSON.parse(rust.inspectResourcePreflightJson(
      project,
      'extract',
      JSON.stringify({ maxFiles: 10 }),
      JSON.stringify({ freeSpaceOverride: 500000 }),
    ));
    assert.equal(rsPreflight.ok, true);
    assert.deepEqual(rsPreflight.value, jsPreflight);

    const rsLimitErr = JSON.parse(rust.inspectResourcePreflightJson(
      project,
      'extract',
      JSON.stringify({ maxFiles: 1 }),
      JSON.stringify({ freeSpaceOverride: 500000 }),
    ));
    assert.equal(rsLimitErr.ok, false);
    assert.equal(rsLimitErr.error.code, 'E_RESOURCE_LIMIT_EXCEEDED');

    const roots = [{ path: project, label: 'project' }];
    const sampleVal = { path: `${project}\\Extract\\Actors.txt`, [project]: 'key' };
    assert.equal(
      rust.redactSensitivePathsNapi(`err ${project}/Extract`, JSON.stringify(roots)),
      redactSensitivePaths(`err ${project}/Extract`, roots),
    );
    assert.deepEqual(
      JSON.parse(rust.redactSensitiveValueJson(JSON.stringify(sampleVal), JSON.stringify(roots))),
      redactSensitiveValue(sampleVal, roots),
    );

    const jsDiag = writeDiagnosticReport(path.join(tmp, 'js-diag.json'), sampleVal, { protectedRoots: roots, forbiddenRoot: project });
    const rsDiagRes = JSON.parse(rust.writeDiagnosticReportJson(
      path.join(tmp, 'rs-diag.json'),
      JSON.stringify(sampleVal),
      JSON.stringify({ protectedRoots: roots, forbiddenRoot: project }),
    ));
    assert.equal(rsDiagRes.ok, true);
    assert.equal(fs.readFileSync(rsDiagRes.value, 'utf8'), fs.readFileSync(jsDiag, 'utf8'));
    assert.equal(
      JSON.parse(rust.assertDiagnosticReportTargetJson(path.join(project, 'inside.json'), project)).ok,
      runJsOutcome(() => assertDiagnosticReportTarget(path.join(project, 'inside.json'), project)).ok,
    );

    // Regression: diagnostic report target must reject Windows junction pointing into forbiddenRoot
    if (process.platform === 'win32') {
      const diagJunc = path.join(tmp, 'diag-junc-into-project');
      fs.symlinkSync(project, diagJunc, 'junction');
      const juncReport = path.join(diagJunc, 'leaked.json');
      const rsJuncDiag = JSON.parse(rust.writeDiagnosticReportJson(
        juncReport,
        JSON.stringify(sampleVal),
        JSON.stringify({ protectedRoots: roots, forbiddenRoot: project }),
      ));
      assert.equal(rsJuncDiag.ok, false);
      assert.equal(rsJuncDiag.error.code, 'E_REQUEST_INVALID');
      assert.equal(fs.existsSync(path.join(project, 'leaked.json')), false);
      fs.rmSync(diagJunc, { recursive: true, force: true });
    }

    const jsDict = loadRpgTranslationDictionary(extract, trans);
    const rsDict = JSON.parse(rust.loadRpgTranslationDictionaryJson(extract, trans));
    assert.equal(rsDict.ok, true);
    assert.deepEqual(rsDict.value, jsDict);
  } finally {
    fs.rmSync(tmp, { recursive: true, force: true });
  }
});

test('core-policy-rs matches Node across 1,000 deterministic fuzzed schema, lint, and redaction cases', () => {
  const next = makeRng(20260303);
  const ops = ['verify', 'extract', 'patch', 'apply', 'recover', 'invalid-op'];
  const fmts = ['auto', 'rpgmv', 'rpgmz', 'wolf', 'tyrano', 'gdevelop-electron', 'nwjs-webgame', 'bad'];
  const tokens = ['\\N[1]', '\\C[12]', '\\\\', '\\!', '{hero}', '{{var}}', '%1', '%2$s', '%d', '%%', 'こんにちは', '한국어', '\uFFFD', '😀', '   '];

  const pick = (arr) => arr[Math.floor(next() * arr.length)];
  const randText = () => Array.from({ length: 1 + Math.floor(next() * 5) }, () => pick(tokens)).join(' ');

  for (let i = 0; i < 1000; i += 1) {
    const req = {
      schemaVersion: next() < 0.15 ? 3 : (next() < 0.4 ? 1 : 2),
      operation: pick(ops),
      format: pick(fmts),
      projectPath: next() < 0.1 ? '' : `C:\\Game_${i}`,
      profile: next() < 0.1 ? 'weird' : 'standard',
      options: next() < 0.2 ? { unknownOpt: i } : (next() < 0.5 ? { verifyDepth: 'deep' } : {}),
      patches: next() < 0.3
        ? [{ id: `id#${i}`, expectedHash: (i % 2 === 0 ? 'a' : 'A').repeat(64), text: `t${i}` }]
        : [],
    };
    const jsReq = runJsOutcome(() => validateRequest(req));
    const rsReq = JSON.parse(rust.validateRequestJson(JSON.stringify(req)));
    assert.equal(rsReq.ok, jsReq.ok, `fuzz req #${i}`);
    if (!jsReq.ok) assert.equal(rsReq.error.code, jsReq.code, `fuzz req code #${i}`);

    const cand = [{ file: `F${i}.txt`, entryId: `F${i}.json#name`, source: randText(), text: randText() }];
    const jsLint = inspectTranslations(cand);
    const rsLint = JSON.parse(rust.inspectTranslationsJson(JSON.stringify(cand)));
    assert.deepEqual(rsLint, jsLint, `fuzz lint #${i}`);
  }
});
