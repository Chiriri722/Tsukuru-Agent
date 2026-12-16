const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');

const appRoot = path.resolve(__dirname, '..', '..');
const {
  GPL3_COMPATIBLE_LICENSES,
  checkRustSupplyChain,
  collectRustLicenseIssues,
  isLicenseExpressionCompatible,
} = require('../../scripts/check-rust-supply-chain.js');

test('rust workspace Cargo.lock resolves exclusively GPL-3.0-compatible external crates', () => {
  const manifestPath = path.join(appRoot, 'rust', 'Cargo.toml');
  const report = checkRustSupplyChain(manifestPath);
  assert.ok(report.externalPackages > 0, 'rust workspace must resolve external crates');
});

test('generated notices cover every locked external crate and npm runtime package with complete license texts', () => {
  const { buildNotices } = require('../../scripts/generate-notices.js');
  const notices = buildNotices();
  const index = fs.readFileSync(path.join(appRoot, 'NOTICE.md'), 'utf8');
  const lock = fs.readFileSync(path.join(appRoot, 'rust', 'Cargo.lock'), 'utf8');
  const crateIds = lock.split('[[package]]').filter(section => /^source = /m.test(section)).map(section =>
    section.match(/^name = "([^"]+)"/m)[1] + '@' + section.match(/^version = "([^"]+)"/m)[1]);
  assert.equal(crateIds.length, checkRustSupplyChain().externalPackages);
  const runtimeIds = Object.entries(require('../../package-lock.json').packages)
    .filter(([location, pkg]) => location.startsWith('node_modules/') && !pkg.dev)
    .map(([location, pkg]) => location.split('node_modules/').pop() + '@' + pkg.version);
  const referenced = new Set(Array.from(notices.matchAll(/^\[([A-Z]\d+)\]$/gm), match => match[1]));
  const rows = new Map(notices.split('\n').filter(line => line.includes('  ') && line.includes('@'))
    .map(line => [line.split('  ')[0], line]));
  for (const id of [...crateIds, ...runtimeIds]) {
    const refs = Array.from((rows.get(id) ?? '').matchAll(/\[(T\d+)\]/g), match => match[1]);
    assert.ok(refs.length && refs.every(ref => referenced.has(ref)), 'Missing license for ' + id);
    assert.ok(index.includes('`' + id + '`'), 'Missing index entry for ' + id);
  }
  for (const required of ['VoidZero Inc.', 'LongYinan', 'ChenYuheng-MIT', 'Ethiraric-MIT', 'LICENSE-WHATWG']) {
    assert.ok(notices.includes(required), 'Missing attribution for ' + required);
  }
  assert.equal(fs.readFileSync(path.join(appRoot, 'THIRD-PARTY-NOTICES'), 'utf8').replace(/\r\n/g, '\n'), notices);
  assert.ok(!notices.includes(appRoot));
});

test('Rust license policy accepts GPL-3.0-compatible SPDX expressions and rejects incompatible ones', () => {
  assert.equal(isLicenseExpressionCompatible('MIT OR Apache-2.0'), true);
  assert.equal(isLicenseExpressionCompatible('MIT / Apache-2.0'), true);
  assert.equal(isLicenseExpressionCompatible('(MIT)OR(Apache-2.0)'), true);
  assert.equal(isLicenseExpressionCompatible('MIT\tOR\tApache-2.0'), true);
  assert.equal(isLicenseExpressionCompatible('(Apache-2.0) WITH LLVM-exception'), true);
  assert.equal(isLicenseExpressionCompatible('(MIT OR Apache-2.0) AND Unicode-3.0'), true);
  assert.equal(isLicenseExpressionCompatible('MIT OR (Apache-2.0'), false);
  assert.equal(isLicenseExpressionCompatible('GPL-2.0-only'), false);
  assert.equal(isLicenseExpressionCompatible('MIT AND GPL-2.0-only'), false);
  assert.equal(isLicenseExpressionCompatible(''), false);

  const issues = collectRustLicenseIssues(
    [
      { id: 'ok-id', name: 'ok-crate', version: '1.0.0', source: 'registry+https://crates.io', license: 'MIT OR Apache-2.0' },
      { id: 'bad-id', name: 'bad-crate', version: '0.1.0', source: 'registry+https://crates.io', license: 'GPL-2.0-only' },
      { id: 'missing-id', name: 'missing-lic', version: '0.2.0', source: 'registry+https://crates.io', license: null },
      { id: 'vendored-id', name: 'vendored-path', version: '0.1.0', source: null, license: 'GPL-2.0-only' },
      { id: 'local-app-id', name: 'local-app', version: '0.1.0', source: null, license: null },
    ],
    ['local-app-id'],
  );
  assert.equal(issues.length, 3);
  assert.match(issues[0], /bad-crate@0\.1\.0/);
  assert.match(issues[1], /missing-lic@0\.2\.0/);
  assert.match(issues[2], /vendored-path@0\.1\.0/);
});

test('rust/RULES.md and rust/research/README.md stay synchronized with the canonical GPL-3.0 license allowlist', () => {
  const rulesText = fs.readFileSync(path.join(appRoot, 'rust', 'RULES.md'), 'utf8');
  const researchText = fs.readFileSync(path.join(appRoot, 'rust', 'research', 'README.md'), 'utf8');
  for (const spdx of GPL3_COMPATIBLE_LICENSES) {
    const token = `\`${spdx}\``;
    assert.ok(rulesText.includes(token), `rust/RULES.md missing ${token}`);
    assert.ok(researchText.includes(token), `rust/research/README.md missing ${token}`);
  }
});
