const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { buildRustAddon, loadRustAddon } = require('./load-rust-addon.js');
const { createGDevelopFixture, createTyranoFixture, createWolfFixture, createNativeRpgBenchmarkEngine, runWorker } = require('./run-benchmarks.js');

function sha256(value) {
  return createHash('sha256').update(value).digest('hex');
}

async function measureRpg(runtime, addonPath) {
  const native = runtime === 'rust' ? createNativeRpgBenchmarkEngine(addonPath ?? buildRustAddon('engine-napi-rs')) : null;
  let report;
  let files;
  const engine = {
    inspectRpgProject(root, manifest) {
      report = native ? native.inspectRpgProject(root, manifest)
        : require('../.build/app/src/core/validation/engines/rpg.js').inspectRpgProject(root, manifest);
      return report;
    },
    snapshotDirectory(root) {
      files = native ? native.snapshotDirectory(root)
        : require('../.build/app/src/core/validation/fileMap.js').snapshotDirectory(root);
      return files;
    },
  };
  const run = await runWorker('rpgmv', 'ci', engine);
  return {
    report, files, entries: run.metrics.textEntries, parseMs: run.stageTimingsMs.parsing,
    workflowMs: run.elapsedMs, maxRssMiB: run.peakRssBytes / 1024 ** 2,
  };
}

function measureGdevelop(engine, addon, root) {
  const service = addon ? null : new (require('../.build/app/src/js/gdevelop/GDevelopService.js').GDevelopService)();
  const analyze = addon ? addon.analyzeGDevelopCodeSource :
    require('../.build/app/src/js/gdevelop/GDevelopCodeProfile.js').analyzeGDevelopCodeSource;
  const start = performance.now();
  const entries = 1000;
  let parseMs;
  let report;
  if (engine === 'gdevelop-ast') {
    const source = Array.from({ length: entries }, (_, i) =>
      `gdjs.level.GDTextObjects0[0].setString('대사 😀 ${i}');`).join('\n');
    const parseStart = performance.now();
    const analysis = analyze(source, 'code0.js');
    parseMs = performance.now() - parseStart;
    assert.equal(analysis.safeCandidates.length, entries);
    report = { ok: true, digest: sha256(JSON.stringify(analysis.safeCandidates)) };
  } else {
    const { sourceRoot } = createGDevelopFixture(root, { gdevelopEntries: entries });
    const parseStart = performance.now();
    const extracted = addon ? JSON.parse(addon.gdevelopExtract(sourceRoot, false, false)) :
      { ok: true, value: service.extract({ projectRoot: sourceRoot }) };
    parseMs = performance.now() - parseStart;
    assert.equal(extracted.ok, true);
    assert.equal(extracted.value.extractedEntries, entries);
    const manifest = JSON.parse(fs.readFileSync(extracted.value.manifestPath, 'utf8'));
    delete manifest.createdAt;
    const text = fs.readFileSync(path.join(extracted.value.extractDir, 'gdevelop-text.txt'));
    report = { ok: true, manifestDigest: sha256(JSON.stringify(manifest)), textDigest: sha256(text) };
  }
  return { report, files: [], parseMs, workflowMs: performance.now() - start,
    maxRssMiB: process.resourceUsage().maxRSS / 1024, entries };
}

function measure(engine, runtime) {
  const addon = runtime === 'rust' ? loadRustAddon('engine-napi-rs') : null;
  const inspectTyrano = addon ? root => {
    const result = JSON.parse(addon.tyranoInspect(root));
    assert.equal(result.ok, true);
    return result.value;
  } : require('../.build/app/src/core/validation/engines/tyrano.js').inspectTyranoProject;
  const inspectWolf = addon ? (root, manifest) =>
    JSON.parse(addon.inspectWolfBinaryMappings(root, JSON.stringify(manifest)))
    : require('../.build/app/src/core/validation/engines/wolf.js').inspectWolfBinaryMappings;
  const snapshot = addon ? root => JSON.parse(addon.snapshotDirectory(root, 20000))
    : require('../.build/app/src/core/validation/fileMap.js').snapshotDirectory;

  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-validator-bench-'));
  try {
    if (engine.startsWith('gdevelop-')) return measureGdevelop(engine, addon, root);
    const start = performance.now();
    const fixture = engine === 'wolf' ? createWolfFixture(root, { wolfEntries: 600 })
      : createTyranoFixture(root, { tyranoFiles: 40, tyranoLines: 100 });
    const parseStart = performance.now();
    const report = engine === 'wolf' ? inspectWolf(fixture.sourceRoot, fixture.manifest)
      : inspectTyrano(fixture.sourceRoot);
    const parseMs = performance.now() - parseStart;
    const files = snapshot(fixture.sourceRoot);
    return { report, files, parseMs, workflowMs: performance.now() - start,
      maxRssMiB: process.resourceUsage().maxRSS / 1024, entries: fixture.textEntries };
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

function worker(engine, runtime, addonPath) {
  const args = [__filename, engine, runtime];
  if (addonPath && runtime === 'rust') args.push(addonPath);
  const run = spawnSync(process.execPath, args, {
    encoding: 'utf8', windowsHide: true, timeout: 120000,
  });
  if (run.status !== 0) throw new Error(run.stderr || String(run.error || run.status));
  return JSON.parse(run.stdout);
}

function median(runs, field) {
  const values = runs.map(run => run[field]).sort((a, b) => a - b);
  return Number(values[Math.floor(values.length / 2)].toFixed(2));
}

function compare(engine) {
  const addonPath = engine === 'rpgmv' ? buildRustAddon('engine-napi-rs') : null;
  const runs = { rust: [], node: [] };
  for (let round = 0; round < 5; round++) {
    const pair = {};
    for (const runtime of round % 2 ? ['rust', 'node'] : ['node', 'rust']) {
      pair[runtime] = worker(engine, runtime, addonPath);
      runs[runtime].push(pair[runtime]);
    }
    assert.equal(pair.node.report.ok, true);
    assert.deepEqual(pair.rust.report, pair.node.report);
    assert.deepEqual(pair.rust.files, pair.node.files);
  }
  const result = { engine, entries: runs.node[0].entries, pairs: runs.node.length };
  for (const [runtime, samples] of Object.entries(runs)) {
    result[runtime] = Object.fromEntries(['parseMs', 'workflowMs', 'maxRssMiB'].map(
      field => [field, median(samples, field)]));
  }
  console.log(JSON.stringify(result));
}

if (process.argv.length >= 4) {
  if (process.argv[2] === 'rpgmv') {
    measureRpg(process.argv[3], process.argv[4]).then(result => console.log(JSON.stringify(result)));
  } else {
    console.log(JSON.stringify(measure(process.argv[2], process.argv[3])));
  }
} else {
  const engines = ['tyrano', 'wolf', 'gdevelop-data', 'gdevelop-ast', 'rpgmv'];
  const selected = process.argv[2];
  if (selected && !engines.includes(selected)) throw new Error('Unknown engine benchmark: ' + selected);
  for (const engine of selected ? [selected] : engines) compare(engine);
}
