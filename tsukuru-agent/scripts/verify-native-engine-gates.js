// Run after npm run compile:cli. Uses rust-anything 5.2's generated bridges in a temporary directory.
const { spawnSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { pathToFileURL } = require('node:url');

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

function run(command, args, cwd) {
  const result = spawnSync(command, args, { cwd, stdio: 'inherit', windowsHide: true });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${command} ${args[0]} exited with ${result.status ?? result.signal}`);
}

function domainInputs(work, unit) {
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

function compiledSource(unit) {
  return path.join(app, '.build/app', unit.source + '.js');
}

function checkUnit(unit, work, loader) {
  const dir = path.join(work, unit.crate + '-proof');
  run('rust-anything', ['bridge', work, unit.source + '.ts', '--out', dir,
    '--name', unit.crate + '-proof', '--allocator', 'rusty_alloc'], work);
  const manifest = path.join(dir, 'Cargo.toml');
  const dep = JSON.stringify(path.join(app, 'rust', unit.crate).split(path.sep).join('/'));
  fs.appendFileSync(manifest, `\n[dependencies.${unit.crate}]\npath = ${dep}\n`);
  fs.writeFileSync(path.join(dir, 'src/port.rs'), '#![forbid(unsafe_code)]\n' + unit.adapter + '\n');
  run('cargo', ['fmt', '--manifest-path', manifest], work);

  const inputs = path.join(dir, 'domain.jsonl');
  fs.writeFileSync(inputs, domainInputs(work, unit).map(args => JSON.stringify({ fn: unit.fn, args })).join('\n') + '\n');
  run('rust-anything', ['record', dir, '--module', compiledSource(unit), '--inputs', inputs, '--messages'], work);
  run('rust-anything', ['build', dir], work);
  run('rust-anything', ['diff', dir], work);
  run('rust-anything', ['fuzz', dir, loader, '--seed', '60607'], work);
  run('rust-anything', ['gate', dir, loader, '--held-out-seed', '60701'], work);
}

function main() {
  const units = [scoring, wolf];
  for (const unit of units) {
    if (!fs.existsSync(compiledSource(unit))) throw new Error('Run npm run compile:cli before the native engine gates.');
  }
  const work = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-native-gates-'));
  try {
    // bridge and gate append provenance to the root they analyze.
    fs.cpSync(path.join(app, 'src'), path.join(work, 'src'), { recursive: true });
    for (const file of ['package.json', 'tsconfig.json']) fs.copyFileSync(path.join(app, file), path.join(work, file));
    // Fuzz and gate have no --module switch. Resolve those two original TS modules to their compiled CLI code.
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
