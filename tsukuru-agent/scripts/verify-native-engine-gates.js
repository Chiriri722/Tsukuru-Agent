// Run after npm run compile:cli. Uses rust-anything 5.2's generated bridges in a temporary directory.
const { spawnSync } = require('node:child_process');
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { pathToFileURL } = require('node:url');
const { rpgUnits, installOperationErrorBridge } = require('./rpg-native-gate-units');

const app = path.resolve(__dirname, '..');
const scoring = {
  crate: 'tyrano-validation-rs',
  source: 'src/core/validation/scoring',
  fn: 'calculateVerificationScore',
  adapter: `pub fn calculate_verification_score(input: serde_json::Value) -> Result<serde_json::Value, String> {
    tyrano_validation_rs::shared::calculate_verification_score(&input)
}`,
};
const wolf = {
  crate: 'wolf-rs',
  source: 'src/core/validation/engines/wolf',
  fn: 'inspectWolfBinaryMappings',
  adapter: `pub fn inspect_wolf_binary_mappings(data_root: String, manifest: serde_json::Value) -> Result<serde_json::Value, String> {
    wolf_rs::apply::inspect_wolf_binary_mappings(std::path::Path::new(&data_root), &manifest)
}`,
};
const gdevelop = {
  crate: 'gdevelop-rs',
  source: 'src/js/gdevelop/GDevelopCodeProfile',
  fn: 'analyzeGDevelopCodeSource',
  capture: ['test/contract/rust-gdevelop-profile-parity.test.js',
    '^(generated text AST decisions|translated literals preserve|invalid script,)'],
  otherExports: ['analyzeGDevelopCodeProject', 'encodeJavaScriptString', 'rewriteGDevelopCodeSource'],
  adapter: `pub fn analyze_g_develop_code_source(source: String, file: String) -> Result<serde_json::Value, String> {
    let analysis = gdevelop_rs::profile::analyze_source(&source, &file)
        .map_err(|message| format!("SyntaxError: {message}"))?;
    serde_json::to_value(analysis).map_err(|error| error.to_string())
}`,
};
const unpairedLiteral = [String.raw`g.GDAObjects1[0].setString("a\ud800");`, 'surrogate.js'];

function run(command, args, cwd) {
  const result = spawnSync(command, args, { cwd, stdio: 'inherit', windowsHide: true });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${command} ${args[0]} exited with ${result.status ?? result.signal}`);
}

function domainInputs(work, unit) {
  if (unit.inputs) return unit.inputs();
  if (unit === gdevelop) return codeSourceInputs();
  if (unit === scoring) {
    const scores = [49.5, 74.49, 74.5, 89.5, 100].map(value => [{
      extractionCoverage: value, mappingIntegrity: value, reinsertionValidity: value,
      protectedScriptIntegrity: value, containerIntegrity: value, critical: value === 100 ? ['protected'] : [],
    }]);
    return [...scores, [null], [{ critical: false }], [{ critical: 'ab' }], [{ critical: null }]];
  }
  const root = path.join(work, 'wolf-data');
  fs.mkdirSync(root);
  const bytes = Buffer.from('こんにちは\0', 'utf8');
  const header = Buffer.alloc(4);
  header.writeUInt32LE(bytes.length);
  fs.writeFileSync(path.join(root, 'Map001.mps'), Buffer.concat([header, bytes]));
  const entry = {
    id: 'Map001.mps#0', sourceFile: 'Map001.mps', encoding: 'utf8', nullTerminated: true,
    hash: crypto.createHash('sha256').update(bytes.subarray(0, -1)).digest('hex'),
    wolf: { pos1: 0, pos2: 4, pos3: 4 + bytes.length, len: bytes.length },
  };
  const mapped = [entry, { ...entry, hash: '' }, { ...entry, sourceFile: 'missing.mps' },
    { ...entry, wolf: { ...entry.wolf, pos3: 3 } }].map(item => [root, { entries: [item] }]);
  return [...mapped, [root, null], [root, 'text'], [root, { entries: [null, 3, false] }]];
}

function codeSourceInputs() {
  const object = 'gdjs.SceneCode.GDMessageObjects1[i]';
  const scripts = [
    `/* 😀 */ ${object}.setString("일본어와 日本語 😀"); ${object}.setBBText('다음 줄!');`,
    `throw new Error("must never be executed");\r\n${object}.setString("읽기 전용 분석");`,
    `other.setString("ordinary text"); ${object}['setString']('computed call');`,
    `${object}.setString('a.png', 'ignored argument'); ${object}.setString('menu_id');`,
    `${object}.setString(''); ${object}.setString('123'); ${object}.setBBText('　');`,
    `${object}.setString("quoted \\"word\\""); ${object}.setString('line\\nnext');`,
    `#!/usr/bin/env node\n// 그림 🎨\n${object}.setBBText('안녕하세요!');`,
    'const missing = ;',
    '"unfinished',
    'return 1;',
  ];
  return [...scripts.map((source, index) => [source, `장면/code${index}.js`]), unpairedLiteral];
}

function pinUnpairedLiteralDecision(dir) {
  const records = fs.readFileSync(path.join(dir, 'cases.jsonl'), 'utf8').trimEnd().split('\n').map(line => JSON.parse(line));
  const record = records.find(row => row.fn === gdevelop.fn
    && row.args[0] === unpairedLiteral[0] && row.args[1] === unpairedLiteral[1]);
  const candidate = {
    file: unpairedLiteral[1], value: { $utf16: [97, 0xd800] }, start: 27, end: 36,
    quote: '"', callee: 'setString', candidateIndex: 0,
  };
  assert.deepEqual(record?.ok, {
    safeCandidates: [candidate], approvedContextCandidates: [candidate], ambiguousCandidates: [],
  }, 'Acorn behavior changed for the approved unpaired-surrogate difference');
  const decision = {
    fn: gdevelop.fn, args: unpairedLiteral,
    actual: { error: 'Unpaired UTF-16 surrogate in surrogate.js. Code editing is disabled for this file (1:27)', error_type: 'SyntaxError' },
    reason: 'The Rust profile rejects the entire file when a literal contains an unpaired UTF-16 surrogate.',
  };
  fs.writeFileSync(path.join(dir, 'known-diffs.jsonl'), JSON.stringify(decision) + '\n');
}

function compiledSource(unit) {
  return path.join(app, '.build/app', unit.source + '.js');
}

function captureTestCommand(work, unit, captureDir) {
  // The suite imports compiled CommonJS. Transpile the temporary instrumented TS under that same module URL.
  const capture = path.join(captureDir, 'capture-tests.cjs');
  const tsconfig = JSON.stringify(path.join(app, 'tsconfig.build.json'));
  const source = JSON.stringify(path.join(work, unit.source + '.ts'));
  fs.writeFileSync(capture, `const ts = require(${JSON.stringify(require.resolve('typescript'))});
const fs = require('node:fs');
const config = ts.getParsedCommandLineOfConfigFile(${tsconfig}, {}, ts.sys);
require('node:module').registerHooks({ load(url, context, next) {
  if (url !== ${JSON.stringify(pathToFileURL(compiledSource(unit)).href)}) return next(url, context);
  process.once('exit', code => { if (code === 0) fs.writeFileSync(${JSON.stringify(path.join(captureDir, 'tests-passed'))}, 'passed'); });
  const script = ts.transpileModule(fs.readFileSync(${source}, 'utf8'), { fileName: ${source}, compilerOptions: config.options });
  return { shortCircuit: true, format: 'commonjs', source: script.outputText };
} });\n`);
  return ['--from-tests', '--', process.execPath, '--require', capture, '--test',
    '--test-name-pattern=' + unit.capture[1], path.join(app, unit.capture[0])];
}

function checkUnit(unit, work, loader) {
  const proofName = (unit.id ?? unit.crate) + '-proof';
  const dir = path.join(work, proofName);
  run('rust-anything', ['bridge', work, unit.source + '.ts', '--out', dir,
    '--name', proofName, '--allocator', 'rusty_alloc',
    ...(unit.otherExports ?? []).flatMap(name => ['--keep', name])], work);
  const manifest = path.join(dir, 'Cargo.toml');
  const dep = JSON.stringify(path.join(app, 'rust', unit.crate).split(path.sep).join('/'));
  fs.appendFileSync(manifest, `\n[dependencies.${unit.crate}]\npath = ${dep}\n`);
  fs.writeFileSync(path.join(dir, 'src/port.rs'), '#![forbid(unsafe_code)]\n' + unit.adapter + '\n');
  if (rpgUnits.includes(unit)) installOperationErrorBridge(dir, unit.fn);
  run('cargo', ['fmt', '--manifest-path', manifest], work);

  const inputs = path.join(dir, 'domain.jsonl');
  fs.writeFileSync(inputs, domainInputs(work, unit).map(args => JSON.stringify({ fn: unit.fn, args })).join('\n') + '\n');
  run('rust-anything', ['record', dir, '--module', compiledSource(unit), '--inputs', inputs, '--messages',
    ...(unit.capture ? captureTestCommand(work, unit, dir) : [])], work);
  if (unit.capture) {
    assert.ok(fs.existsSync(path.join(dir, 'tests-passed')), `${unit.fn} capture tests did not pass`);
    assert.ok(fs.readFileSync(path.join(dir, 'test-inputs.jsonl'), 'utf8').trim(), `No test calls captured for ${unit.fn}`);
  }
  if (unit === gdevelop) pinUnpairedLiteralDecision(dir);
  run('rust-anything', ['build', dir], work);
  run('rust-anything', ['diff', dir], work);
  run('rust-anything', ['fuzz', dir, loader, '--seed', '60607'], work);
  if (rpgUnits.includes(unit)) {
    const generator = 'rpg-native-gate-units.js';
    fs.copyFileSync(path.join(__dirname, generator), path.join(work, generator));
    run('rust-anything', ['fuzz', dir, loader, '--generator', 'node ' + generator + ' ' + unit.id, '--seed', '90901'], work);
  }
  run('rust-anything', ['gate', dir, loader, '--held-out-seed', '60701',
    ...(unit === gdevelop ? ['--accept-known-diffs', '1'] : [])], work);
}

function main() {
  const allUnits = [scoring, wolf, gdevelop, ...rpgUnits];
  const requested = process.argv.slice(2);
  for (const name of requested) {
    if (!allUnits.some(unit => unit.crate === name || unit.id === name)) throw new Error(`Unknown proof crate: ${name}`);
  }
  const units = requested.length ? allUnits.filter(unit => requested.includes(unit.crate) || requested.includes(unit.id)) : allUnits;
  for (const unit of units) {
    if (!fs.existsSync(compiledSource(unit))) throw new Error('Run npm run compile:cli before the native engine gates.');
  }
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-native-gates-'));
  try {
    // bridge and gate append provenance to the root they analyze.
    fs.cpSync(path.join(app, 'src'), path.join(work, 'src'), { recursive: true });
    for (const file of ['package.json', 'tsconfig.json']) fs.copyFileSync(path.join(app, file), path.join(work, file));
    // Fuzz and gate have no --module switch. Resolve the original TS modules to their compiled CLI code.
    const modules = units.map(unit => [
      pathToFileURL(path.join(work, unit.source + '.ts')).href,
      pathToFileURL(compiledSource(unit)).href,
    ]);
    const filename = path.join(work, 'compiled-original.mjs');
    fs.writeFileSync(filename, `import { registerHooks } from 'node:module';
const modules = new Map(${JSON.stringify(modules)});
registerHooks({ resolve(specifier, context, next) {
  return modules.has(specifier) ? { shortCircuit: true, url: modules.get(specifier) } : next(specifier, context);
} });\n`);
    const failures = [];
    for (const unit of units) {
      try {
        checkUnit(unit, work, '--node-arg=--import=' + pathToFileURL(filename).href);
      } catch (error) {
        failures.push(`${unit.fn}: ${error.message}`);
      }
    }
    if (failures.length) throw new Error(failures.join('\n'));
  } finally {
    fs.rmSync(work, { recursive: true, force: true, maxRetries: 3 });
  }
}

if (require.main === module) {
  try { main(); } catch (error) {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
  }
}
