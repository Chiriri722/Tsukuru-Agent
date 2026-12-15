// Run the recorded CLI and selected repository workflows against the native RPG engine.
// The published entry point is unchanged. The preload exists only inside this verification run.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const { buildRustAddon } = require('./load-rust-addon');

const app = path.resolve(__dirname, '..');
const compiled = path.join(app, '.build', 'app', 'src');

function installEngine(addon, record) {
  const { OperationError } = require(path.join(compiled, 'core/types'));
  const { throwIfSignalAborted } = require(path.join(compiled, 'core/operationRuntime'));
  const moduleAt = name => require(path.join(compiled, name));
  function call(name, ...args) {
    record(name);
    const response = JSON.parse(addon[name](...args));
    if (response.ok) return response.value;
    const { code, message, details } = response.error;
    throw new OperationError(code, message, details);
  }

  const service = moduleAt('js/rpgmv/RpgMakerService').RpgMakerService;
  for (const [operation, name] of [['extract', 'rpgExtract'], ['apply', 'rpgApply']]) {
    service.prototype[operation] = async function (options) {
      throwIfSignalAborted(this.context.signal, 'rpg-' + operation);
      const observe = (kind, value) => {
        if (kind === 'percent') this.context.progress.set(value);
        if (kind === 'tag') this.context.progress.setTag?.(value);
        if (kind === 'warning') this.context.logger.warn(value);
        return this.context.signal?.aborted === true;
      };
      return call(name, JSON.stringify({ ...options, settings: this.context.rpg.settings }), observe);
    };
  }
  moduleAt('core/validation/engines/rpg').inspectRpgProject =
    (root, manifest) => call('rpgInspect', root, JSON.stringify(manifest));
  moduleAt('js/rpgmv/outputValidation').assertRpgPluginSourceMatchesBackup =
    root => call('rpgAssertPluginSourceMatchesBackup', root);
  const mappings = moduleAt('js/rpgmv/edtool');
  mappings.readFile = file => call('rpgReadMapping', file);
  mappings.read = root => mappings.readFile(path.join(root, '.extracteddata'));
  mappings.serialize = data => {
    record('rpgSerializeMapping');
    return addon.rpgSerializeMapping(JSON.stringify(data));
  };
  moduleAt('cli/manifestRecovery').recoverRpgManifest =
    (root, main, options) => call('rpgRecover', root, JSON.stringify(main), JSON.stringify(options));
  moduleAt('js/rpgmv/review').buildRpgReview =
    (plan, manifest, translations, options) => call('rpgReview', JSON.stringify({
      buckets: plan.buckets, backups: Object.fromEntries(plan.backups),
    }), JSON.stringify(manifest), JSON.stringify(translations), JSON.stringify(options));
}

function run(command, args, options = {}) {
  const result = spawnSync(command, args, {
    cwd: app, encoding: 'utf8', windowsHide: true, maxBuffer: 16 * 1024 * 1024, ...options,
  });
  if (result.stderr) process.stderr.write(result.stderr);
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(result.stdout || command + ' failed: ' + result.status);
  return result.stdout;
}

function main() {
  const bin = path.join('rust', 'target', 'release',
    process.platform === 'win32' ? 'tsukuru-agent.exe' : 'tsukuru-agent');
  run('cargo', ['build', '--release', '--locked', '--manifest-path', 'rust/Cargo.toml', '-p', 'tsukuru-agent']);
  const addon = buildRustAddon('engine-napi-rs');
  const tempRoot = path.join(app, 'tmp');
  fs.mkdirSync(tempRoot, { recursive: true });
  const scratch = fs.mkdtempSync(path.join(tempRoot, 'rpg-replay-'));
  const trace = path.join(scratch, 'calls.jsonl');
  const preload = path.join(scratch, 'engine.cjs');
  const launcher = path.join(scratch, 'front.cjs');
  try {
    fs.writeFileSync(preload, `require(${JSON.stringify(__filename)}).installEngine(
  require(${JSON.stringify(addon)}),
  name => require('node:fs').appendFileSync(${JSON.stringify(trace)}, JSON.stringify(name) + '\\n')
);\n`);
    // These tests exercise both the compact MV/MZ workflow and the ASAR dictionary path.
    process.stdout.write(run(process.execPath, ['--require', preload, '--test',
      'test/integration/rpg-translation-pack.test.js', 'test/integration/rpg-review.test.js']));
    process.stdout.write(run(process.execPath, ['--require', preload, '--test',
      '--test-name-pattern=atomically imports an RPG translation dictionary',
      'test/e2e/agent-workflows.test.js']));
    fs.writeFileSync(trace, '');
    // The recorder can give each case an empty environment. Put the preload in the
    // front door's own child environment and retain its normal fallback accounting.
    fs.writeFileSync(launcher, `const { spawnSync } = require('node:child_process');
const env = { ...process.env, RUST_ANYTHING_UNIT_CLI_OPS: 'original',
  NODE_OPTIONS: ${JSON.stringify('--require="' + preload.replaceAll('\\', '/') + '"')} };
const result = spawnSync(${JSON.stringify(path.resolve(app, bin))}, process.argv.slice(2),
  { stdio: 'inherit', windowsHide: true, env });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;\n`);
    const build = 'node ' + path.relative(app, launcher).split(path.sep).join('/');
    const replay = JSON.parse(run('rust-anything', ['app', 'replay', '.', '--build', build, '--json']));
    assert.equal(replay.passed, replay.total);
    assert.equal(replay.skipped, 0);
    const calls = fs.readFileSync(trace, 'utf8').trim().split('\n').map(line => JSON.parse(line));
    for (const name of ['rpgExtract', 'rpgApply', 'rpgInspect', 'rpgRecover', 'rpgReview', 'rpgReadMapping', 'rpgSerializeMapping']) {
      assert.ok(calls.includes(name), 'no native call recorded for ' + name);
    }
    const counts = Object.fromEntries([...new Set(calls)].map(name =>
      [name, calls.filter(call => call === name).length]));
    console.log(JSON.stringify({ replay: replay.passed, fallback: replay.fallback, nativeCalls: counts }));
    const drift = JSON.parse(run('rust-anything', ['app', 'drift', '.', '--build', build, '--json']));
    assert.equal(drift.drifted, false);
    console.log(JSON.stringify({ drifted: drift.drifted }));
  } finally {
    fs.rmSync(scratch, { recursive: true, force: true });
  }
}

if (require.main === module) {
  try { main(); } catch (error) { console.error(error); process.exitCode = 1; }
}

module.exports = { installEngine };
