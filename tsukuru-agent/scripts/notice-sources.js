const fs = require('node:fs');
const path = require('node:path');

const ROOT = path.join(__dirname, '..');
const LICENSE_NAMES = ['LICENSE', 'LICENSE.md', 'LICENSE.txt', 'LICENCE', 'COPYING', 'COPYING.md', 'LICENSE-MIT'];

function readText(file) {
  const text = fs.readFileSync(file, 'utf8').replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n').replace(/[ \t]+$/gm, '').trim();
  if (!text || text.includes('\uFFFD') || text.includes('\0')) throw new Error(`Unreadable license text: ${file}`);
  return text;
}

function findLicenseFile(directory) {
  const names = fs.readdirSync(directory, { withFileTypes: true })
    .filter(entry => entry.isFile()).map(entry => entry.name).sort();
  for (const candidate of LICENSE_NAMES) {
    const name = names.includes(candidate) ? candidate : names.find(item => item.toLowerCase() === candidate.toLowerCase());
    if (name) return path.join(directory, name);
  }
  return null;
}

function npmRuntimePackages(lock) {
  const packages = new Map();
  for (const [location, entry] of Object.entries(lock.packages)) {
    if (!location.startsWith('node_modules/') || entry.dev) continue;
    const name = location.split('node_modules/').pop();
    if (!entry.version || !entry.license) throw new Error(`Missing locked version or license for ${name}`);
    const id = `${name}@${entry.version}`;
    if (packages.has(id) && packages.get(id).integrity !== entry.integrity) {
      throw new Error(`Conflicting lockfile integrity for ${id}`);
    }
    packages.set(id, {
      name,
      version: entry.version,
      license: entry.license,
      integrity: entry.integrity,
      directory: path.join(ROOT, location),
      resolved: /^https:\/\//.test(entry.resolved) ? entry.resolved : 'NOASSERTION',
    });
  }
  return [...packages.keys()].sort().map(id => packages.get(id));
}

// Some upstream archives omit their repository-wide license. Keep pinned
// copies under docs/supply-chain/licenses so generation requires no GitHub access.
function pinnedLicense(name) {
  return [[name, readText(path.join(ROOT, 'docs', 'supply-chain', 'licenses', name))]];
}

function npmLicenses(pkg) {
  const id = `${pkg.name}@${pkg.version}`;
  const installed = JSON.parse(fs.readFileSync(path.join(pkg.directory, 'package.json'), 'utf8'));
  if (installed.name !== pkg.name || installed.version !== pkg.version) throw new Error(`Run npm ci for ${id}`);
  const file = findLicenseFile(pkg.directory);
  if (file) return [[path.basename(file), readText(file)]];
  if (id === 'type-fest@2.19.0') return pinnedLicense('type-fest-MIT');
  if (id === 'tr46@0.0.3') return pinnedLicense('tr46-MIT');
  throw new Error(`Missing npm license text for ${id}`);
}

function crateLicenses(pkg, crates) {
  const names = fs.readdirSync(pkg.directory, { withFileTypes: true })
    .filter(entry => entry.isFile() && /^(?:licen[cs]e|copying|notice|copyright)(?:[-._]|$)/i.test(entry.name))
    .map(entry => entry.name).sort();
  if (pkg.name === 'saphyr-parser') {
    // Its root LICENSE explicitly requires both authors' licenses.
    names.push('.licenses/ChenYuheng-MIT', '.licenses/Ethiraric-MIT');
  }
  if (pkg.name === 'r-efi') names.push('AUTHORS');
  if (names.length) return names.map(name => [name, readText(path.join(pkg.directory, name))]);

  const id = `${pkg.name}@${pkg.version}`;
  if (pkg.repository === 'https://github.com/oxc-project/oxc' && pkg.version === '0.158.0') {
    return pinnedLicense('oxc-MIT');
  }
  if (pkg.repository === 'https://github.com/napi-rs/napi-rs' &&
      ['napi@2.16.17', 'napi-build@2.7.0', 'napi-derive@2.16.13', 'napi-derive-backend@1.0.75', 'napi-sys@2.4.0'].includes(id)) {
    return pinnedLicense('napi-rs-MIT');
  }
  // The target libraries and proc macro share their parent crate's license.
  const parent = {
    'pelite-macros@0.1.1': 'pelite@0.10.0',
    'winapi-i686-pc-windows-gnu@0.4.0': 'winapi@0.3.9',
    'winapi-x86_64-pc-windows-gnu@0.4.0': 'winapi@0.3.9',
  }[id];
  const owner = parent && crates.find(item => item.repository === pkg.repository && `${item.name}@${item.version}` === parent);
  if (owner) return crateLicenses(owner, crates);
  throw new Error(`Missing Rust license text for ${id}`);
}

module.exports = { crateLicenses, findLicenseFile, npmLicenses, npmRuntimePackages };
