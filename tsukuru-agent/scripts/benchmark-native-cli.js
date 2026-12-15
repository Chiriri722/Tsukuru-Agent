// Windows: install the locked Node dependencies and build tsukuru-agent --release first.
// --node-only records the five cold Node samples per workload without a Rust executable.
const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { execFileSync, spawnSync } = require('node:child_process');
const { deflateSync } = require('node:zlib');
const { encode } = require('@msgpack/msgpack');
const asar = require('@electron/asar');
const AdmZip = require('adm-zip');
const { CASE_IDS, PROFILES, createArchiveSource, createGDevelopFixture, createRpgFixture,
  createTyranoFixture, createWolfFixture } = require('./run-benchmarks');

const app = path.resolve(__dirname, '..');
const config = PROFILES.ci;
const capBytes = 40000000;
const translated = '벤치마크 번역';
const hash = data => crypto.createHash('sha256').update(data).digest('hex');
const jsonFile = file => JSON.parse(fs.readFileSync(file, 'utf8'));
const writeJson = (file, value) => fs.writeFileSync(file, JSON.stringify(value));

function buildTrunkNode(directory) {
  const cwd = path.dirname(app);
  const revision = execFileSync('git', ['rev-parse', '--verify', 'main^{commit}'], { cwd, encoding: 'utf8' }).trim();
  const tree = revision + ':' + path.basename(app);
  const zip = path.join(directory, 'trunk.zip');
  const source = path.join(directory, 'trunk');
  execFileSync('git', ['archive', '--format=zip', '--output=' + zip, tree, 'src', 'res', 'scripts/prepare-build.js',
    'package.json', 'package-lock.json', 'tsconfig.json', 'tsconfig.build.json', 'globals.d.ts', 'main.ts',
    'main_update.ts', 'LICENSE', 'NOTICE.md', 'THIRD-PARTY-NOTICES', 'version.json'], { cwd });
  new AdmZip(zip).extractAllTo(source);
  assert.deepStrictEqual(jsonFile(path.join(source, 'package-lock.json')), jsonFile(path.join(app, 'package-lock.json')),
    'Trunk and checkout have different dependency locks; install trunk dependencies separately.');
  execFileSync(process.execPath, ['scripts/prepare-build.js', 'cli'], { cwd: source, stdio: ['ignore', 'pipe', 'pipe'], timeout: 120000 });
  return { revision, cli: path.join(source, '.build/app/src/cli/main.js') };
}

// Query the kernel's process creation and exit times and working-set high-water mark on
// a retained handle. No sampling interval or controller startup is included in the result.
function buildMeter(root) {
  const compiler = path.join(process.env.SystemRoot, 'Microsoft.NET', process.arch === 'ia32' ? 'Framework' : 'Framework64', 'v4.0.30319/csc.exe');
  const source = path.join(root, 'ProcessMeter.cs');
  const meter = path.join(root, 'ProcessMeter.exe');
  fs.writeFileSync(source, String.raw`
using System;
using System.Diagnostics;
using System.ComponentModel;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;

class ProcessMeter {
    [DllImport("psapi.dll", SetLastError = true)]
    static extern bool GetProcessMemoryInfo(IntPtr handle, [In, Out] byte[] counters, int size);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool GetProcessTimes(IntPtr handle, out long created, out long exited, out long kernel, out long user);

    static int Main(string[] args) {
        // Windows filenames cannot contain quotes. All other arguments are fixed CLI tokens.
        var info = new ProcessStartInfo(args[1], String.Join(" ", args.Skip(2).Select(s => "\"" + s + "\"")));
        info.UseShellExecute = false;
        info.CreateNoWindow = true;
        info.RedirectStandardOutput = true;
        info.RedirectStandardError = true;
        info.StandardOutputEncoding = System.Text.Encoding.UTF8;
        info.StandardErrorEncoding = System.Text.Encoding.UTF8;
        using (var p = Process.Start(info)) {
            var handle = p.Handle;
            var stdout = p.StandardOutput.ReadToEndAsync();
            var stderr = p.StandardError.ReadToEndAsync();
            if (!p.WaitForExit(120000)) { p.Kill(); p.WaitForExit(); throw new TimeoutException("CLI timed out"); }
            int size = 8 + 8 * IntPtr.Size;
            var counters = new byte[size];
            BitConverter.GetBytes(size).CopyTo(counters, 0);
            long created, exited, kernel, user;
            if (!GetProcessMemoryInfo(handle, counters, size) || !GetProcessTimes(handle, out created, out exited, out kernel, out user))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            ulong peak = IntPtr.Size == 8 ? BitConverter.ToUInt64(counters, 8) : BitConverter.ToUInt32(counters, 8);
            if (peak == 0 || exited <= created) throw new IOException("Windows did not return valid process metrics");
            double elapsed = (exited - created) / 10000.0;
            File.WriteAllLines(args[0], new string[] { elapsed.ToString("R", CultureInfo.InvariantCulture), peak.ToString() });
            Console.OutputEncoding = new System.Text.UTF8Encoding(false);
            Console.Out.Write(stdout.Result);
            Console.Error.Write(stderr.Result);
            return p.ExitCode;
        }
    }
}
`);
  const build = spawnSync(compiler, ['/nologo', '/optimize+', '/out:' + meter, source], {
    windowsHide: true, encoding: 'utf8', timeout: 30000,
  });
  assert.equal(build.status, 0, build.stdout || build.stderr || String(build.error));
  return meter;
}

function request(operation, projectPath, extra = {}) {
  return { schemaVersion: 2, format: 'auto', operation, projectPath, profile: 'standard', options: {}, patches: [], ...extra };
}

function baselineOperation(cli, req) {
  const proc = spawnSync(process.execPath, [cli, 'run', '--request', '-'], {
    input: JSON.stringify(req), encoding: 'utf8', windowsHide: true, timeout: 120000,
  });
  assert.equal(proc.status, 0, proc.stdout || proc.stderr || String(proc.error));
  const result = JSON.parse(proc.stdout);
  assert.equal(result.ok, true);
  return result;
}

function prepareWolf(root) {
  const { sourceRoot, manifest } = createWolfFixture(root, config);
  const file = 'map.mps';
  const bytes = fs.readFileSync(path.join(sourceRoot, file));
  const extract = path.join(sourceRoot, '_Extract');
  fs.mkdirSync(path.join(extract, 'Texts'), { recursive: true });
  const lines = ['--- ' + file + ' ---'];
  const ext = [];
  const entries = manifest.entries.map((entry, i) => {
    const range = entry.wolf;
    const str = bytes.subarray(range.pos2, range.pos3);
    lines.push(str.subarray(0, -1).toString('utf8'));
    ext.push({ str: { ...range, str }, sourceFile: file, extractFile: 'map',
      endsWithNull: true, textLineNumber: [i + 1], codeStr: '101' });
    return { ...entry, wolf: { ...range, sourceFile: file }, extractFile: 'Texts/map.txt',
      lineStart: i + 1, lineEnd: i + 2, dataPath: '101' };
  });
  writeJson(path.join(extract, 'manifest.json'), { schemaVersion: 1, format: 'wolf', entries });
  fs.writeFileSync(path.join(extract, 'Texts/map.txt'), lines.join('\n'));
  fs.writeFileSync(path.join(extract, '.extracteddata'), deflateSync(encode({ ext, cache: { [file]: bytes }, meta: { ver: 3 } })));
  return request('verify', root);
}

function prepareGdevelop(root, count) {
  const { sourceRoot } = createGDevelopFixture(root, { gdevelopEntries: count });
  fs.writeFileSync(path.join(sourceRoot, 'code0.js'), '// fixture scene');
  return sourceRoot;
}

async function prepareArchive(id, root, cli) {
  const { sourceRoot } = createArchiveSource(root, config);
  const wrapper = path.join(root, 'game');
  const workspace = path.join(root, 'workspace');
  const output = path.join(root, 'output');
  const isAsar = id === 'asar';
  const archive = path.join(wrapper, isAsar ? 'resources/app.asar' : 'package.nw');
  fs.mkdirSync(path.dirname(archive), { recursive: true });
  if (isAsar) {
    fs.mkdirSync(path.join(sourceRoot, 'data'));
    fs.mkdirSync(path.join(sourceRoot, 'js'));
    fs.writeFileSync(path.join(sourceRoot, 'js/rpg_core.js'), '// fixture runtime');
    writeJson(path.join(sourceRoot, 'data/Actors.json'), [null, { id: 1, name: 'Actor' }]);
    writeJson(path.join(sourceRoot, 'data/System.json'), { gameTitle: 'Benchmark', encryptionKey: '' });
    await asar.createPackage(sourceRoot, archive);
  } else {
    fs.cpSync(prepareGdevelop(root, 1), sourceRoot, { recursive: true });
    const zip = new AdmZip();
    zip.addLocalFolder(sourceRoot);
    zip.writeZip(archive);
  }
  baselineOperation(cli, request('extract', wrapper, { outputPath: workspace }));
  const manifest = jsonFile(path.join(workspace, isAsar ? 'data/Extract/manifest.json' : '_Extract/manifest.json'));
  const entry = isAsar ? manifest.entries.find(e => e.id === 'Actors.json#1.name') : manifest.entries[0];
  assert.ok(entry, 'Expected a translatable entry in the archive');
  baselineOperation(cli, request('patch', workspace, { patches: [{ id: entry.id, expectedHash: entry.hash, text: translated }] }));
  return request('apply', workspace, { outputPath: output, options: { containerSourcePath: wrapper } });
}

async function prepare(id, root, cli) {
  fs.mkdirSync(root);
  if (id === 'wolf') return prepareWolf(root);
  if (id === 'gdevelop') return request('extract', prepareGdevelop(root, config.gdevelopEntries));
  if (id === 'rpgmv') {
    createRpgFixture(root, config);
  } else if (id === 'tyrano') {
    const { sourceRoot } = createTyranoFixture(root, config);
    fs.mkdirSync(path.join(root, 'data'));
    fs.renameSync(sourceRoot, path.join(root, 'data/scenario'));
  } else {
    return prepareArchive(id, root, cli);
  }
  baselineOperation(cli, request('extract', root));
  return request('verify', root);
}

function treeEntries(root, prefix = '') {
  const files = [];
  for (const dirent of fs.readdirSync(root, { withFileTypes: true })) {
    const rel = prefix + dirent.name;
    const file = path.join(root, dirent.name);
    if (dirent.isDirectory()) files.push(...treeEntries(file, rel + '/'));
    else {
      assert.ok(dirent.isFile(), file);
      files.push([rel, hash(fs.readFileSync(file))]);
    }
  }
  return files.sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
}

function archiveDigest(id, file) {
  const isAsar = id === 'asar';
  const archive = isAsar ? null : new AdmZip(file);
  if (isAsar) asar.uncache(file);
  const names = isAsar ? asar.listPackage(file).map(name => name.replaceAll('\\', '/').replace(/^\/+/, ''))
    .filter(name => !asar.statFile(file, name).files) : archive.getEntries().filter(e => !e.isDirectory).map(e => e.entryName);
  const read = name => isAsar ? asar.extractFile(file, name) : archive.readFile(name);
  const rows = names.sort().map(name => [name, hash(read(name))]);
  assert.equal(rows.filter(([name]) => name.startsWith('assets/')).length, config.archiveFiles);
  const unchanged = hash(Buffer.alloc(config.archiveBytes, 0x61));
  for (let i = 0; i < config.archiveFiles; i++) {
    assert.equal(rows.find(([name]) => name === 'assets/file-' + String(i).padStart(5, '0') + '.txt')?.[1], unchanged);
  }
  const text = read(isAsar ? 'data/Actors.json' : 'data.js').toString('utf8');
  assert.ok(text.includes(translated), 'Missing translated archive content');
  return hash(JSON.stringify(rows));
}

function verifyRun(id, result) {
  assert.equal(result.ok, true);
  assert.equal(result.schemaVersion, 2);
  assert.equal(result.stats.performance.operationId.length > 0, true);
  assert.ok(Number.isFinite(result.stats.performance.elapsedMs));
  for (const ms of Object.values(result.stats.performance.stageTimings)) assert.ok(Number.isFinite(ms) && ms >= 0);
  // Preserve stage names, resource counts and deterministic fields in comparisons.
  result.stats.performance.operationId = '<id>';
  result.stats.performance.elapsedMs = 0;
  for (const key of Object.keys(result.stats.performance.stageTimings)) result.stats.performance.stageTimings[key] = 0;
  if ('elapsedMs' in result.stats) {
    assert.ok(Number.isFinite(result.stats.elapsedMs));
    result.stats.elapsedMs = 0;
  }
  if (result.stats.resources?.freeTempBytes != null) {
    assert.ok(result.stats.resources.freeTempBytes >= 0);
    result.stats.resources.freeTempBytes = 0;
  }
  let artifacts;
  if (id === 'asar' || id === 'nwjs') {
    artifacts = archiveDigest(id, result.artifacts[1]);
  } else if (id === 'gdevelop') {
    const manifest = jsonFile(result.artifacts[1]);
    assert.equal(manifest.entries.length, config.gdevelopEntries);
    assert.ok(typeof manifest.createdAt === 'string' && Number.isFinite(Date.parse(manifest.createdAt)));
    delete manifest.createdAt;
    const textFile = path.join(result.artifacts[0], 'gdevelop-text.txt');
    artifacts = { manifest, text: hash(fs.readFileSync(textFile)) };
  } else {
    assert.ok(result.validation.ok);
    const min = { wolf: config.wolfEntries, tyrano: config.tyranoFiles * config.tyranoLines, rpgmv: config.rpgMaps * config.rpgCommands }[id];
    assert.ok(result.validation.entriesChecked >= min, id + ' verified only ' + result.validation.entriesChecked);
  }
  return { result, artifacts };
}

function measured(runtime, binary, cli, reqFile, meter, log) {
  const env = { ...process.env };
  if (runtime === 'rust') env.RUST_ANYTHING_FALLBACK_LOG = log;
  const metricsFile = log + '-' + runtime + '.metrics';
  const command = runtime === 'node' ? [process.execPath, cli] : [binary];
  const proc = spawnSync(meter, [metricsFile, ...command, 'run', '--request', reqFile], {
    windowsHide: true, env, encoding: 'utf8', timeout: 150000, maxBuffer: 8388608,
  });
  assert.equal(proc.status, 0, proc.stdout || proc.stderr || String(proc.error));
  const [elapsedMs, peakRssBytes] = fs.readFileSync(metricsFile, 'utf8').trim().split(/\r?\n/).map(Number);
  assert.ok(elapsedMs > 0 && peakRssBytes > 0);
  if (runtime === 'rust') assert.equal(fs.readFileSync(log, 'utf8'), '', 'Native CLI called the original');
  return { result: JSON.parse(proc.stdout), elapsedMs, peakRssBytes };
}

function median(samples) {
  return Object.fromEntries(['elapsedMs', 'peakRssBytes'].map(key => {
    const sorted = samples.map(sample => sample[key]).sort((a, b) => a - b);
    return [key, sorted[Math.floor(sorted.length / 2)]];
  }));
}

async function runCase(id, temp, meter, binary, cli, iterations, nodeOnly) {
  const root = path.join(temp, id);
  const req = await prepare(id, root, cli);
  const reqFile = path.join(temp, id + '-request.json');
  writeJson(reqFile, req);
  const inputHash = hash(JSON.stringify(treeEntries(req.projectPath)));
  const archiveSourceHash = req.options.containerSourcePath && hash(JSON.stringify(treeEntries(req.options.containerSourcePath)));
  const samples = { node: [], rust: [] };
  let expected;
  for (let i = 0; i < iterations; i++) {
    const pair = nodeOnly ? ['node'] : i % 2 ? ['rust', 'node'] : ['node', 'rust'];
    for (const runtime of pair) {
      const log = path.join(temp, id + '-fallback-' + i + '.log');
      const { result, ...metrics } = measured(runtime, binary, cli, reqFile, meter, log);
      const actual = verifyRun(id, result);
      if (expected) assert.deepStrictEqual(actual, expected);
      else expected = actual;
      // Each next child sees the same input path, bytes and absent output as the first.
      const generated = req.outputPath || (id === 'gdevelop' && path.join(req.projectPath, '_Extract'));
      if (generated) fs.rmSync(generated, { recursive: true });
      assert.equal(hash(JSON.stringify(treeEntries(req.projectPath))), inputHash, 'Input changed: ' + id);
      if (archiveSourceHash) assert.equal(hash(JSON.stringify(treeEntries(req.options.containerSourcePath))), archiveSourceHash);
      samples[runtime].push(metrics);
    }
  }
  const node = median(samples.node);
  const row = { id, operation: req.operation, inputHash, archiveSourceHash,
    entries: expected.result.stats.entries, artifactEvidence: expected.artifacts && hash(JSON.stringify(expected.artifacts)),
    node, samples };
  if (!nodeOnly) {
    row.rust = median(samples.rust);
    row.elapsedReduction = 1 - row.rust.elapsedMs / node.elapsedMs;
    row.rssReduction = 1 - row.rust.peakRssBytes / node.peakRssBytes;
    row.checks = { medianRssReduction: row.rssReduction >= 0.5,
      everyRustPeakBelow40MB: samples.rust.every(s => s.peakRssBytes < capBytes) };
    if (['wolf', 'asar', 'nwjs'].includes(id)) row.checks.medianElapsedReduction = row.elapsedReduction >= 0.4;
    row.pass = Object.values(row.checks).every(Boolean);
  }
  return row;
}

async function main() {
  const args = process.argv.slice(2);
  const nodeOnly = args.includes('--node-only');
  const iterations = args.includes('--smoke') ? 1 : 5;
  assert.equal(process.platform, 'win32', 'The process meter requires Windows.');
  const binaryIndex = args.indexOf('--binary');
  const binary = binaryIndex >= 0 ? path.resolve(args[binaryIndex + 1]) : path.join(app, 'rust/target/release/tsukuru-agent.exe');
  if (!nodeOnly) assert.ok(fs.existsSync(binary), 'Build the Rust release binary or supply --binary <path>.');
  const nativeSha256 = nodeOnly ? null : hash(fs.readFileSync(binary));
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-cli-bench-'));
  // Keep the isolated trunk build under the checkout so normal Node module resolution finds
  // the matching lockfile's dependencies, without modifying the checkout's compiler output.
  const tmpRoot = path.join(app, 'tmp');
  fs.mkdirSync(tmpRoot, { recursive: true });
  const trunkBuild = fs.mkdtempSync(path.join(tmpRoot, 'cli-benchmark-trunk-'));
  let nodeRevision;
  const cases = [];
  try {
    const pinnedBinary = path.join(temp, 'tsukuru-agent.exe');
    if (!nodeOnly) {
      fs.copyFileSync(binary, pinnedBinary, fs.constants.COPYFILE_EXCL);
      assert.equal(hash(fs.readFileSync(pinnedBinary)), nativeSha256, 'Release binary changed while copying');
    }
    const baseline = buildTrunkNode(trunkBuild);
    nodeRevision = baseline.revision;
    const meter = buildMeter(temp);
    const caseIndex = args.indexOf('--case');
    const selected = caseIndex >= 0 ? [args[caseIndex + 1]] : CASE_IDS;
    for (const id of selected) {
      assert.ok(CASE_IDS.includes(id), 'Unknown benchmark case: ' + id);
      try {
        const row = await runCase(id, temp, meter, pinnedBinary, baseline.cli, iterations, nodeOnly);
        cases.push(row);
        console.error(id, JSON.stringify({ node: row.node, rust: row.rust, pass: row.pass }));
      } catch (error) {
        cases.push({ id, pass: false, error: error.message });
        console.error(id, error.message);
      }
    }
  } finally {
    fs.rmSync(temp, { recursive: true, force: true, maxRetries: 3 });
    fs.rmSync(trunkBuild, { recursive: true, force: true, maxRetries: 3 });
  }
  console.log(JSON.stringify({ profile: 'ci', iterations, mode: nodeOnly ? 'node-only' : 'interleaved',
    platform: process.platform, arch: process.arch, nodeVersion: process.version,
    nodeRevision, nativeSha256, cases }, null, 2));
  if (cases.some(row => row.pass === false)) process.exitCode = 1;
}

main().catch(error => { console.error(error); process.exitCode = 1; });
