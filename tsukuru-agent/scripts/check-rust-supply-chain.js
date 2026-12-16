const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

const appRoot = path.resolve(__dirname, '..');
const defaultManifest = path.join(appRoot, 'rust', 'Cargo.toml');

const GPL3_COMPATIBLE_LICENSES = new Set([
  'MIT',
  'Apache-2.0',
  'Apache-2.0 WITH LLVM-exception',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'ISC',
  'Zlib',
  'MPL-2.0',
  'Unicode-3.0',
  'Unicode-DFS-2016',
  'CC0-1.0',
  'Unlicense',
  'BSL-1.0',
  'GPL-3.0-only',
  'GPL-3.0-or-later',
  '0BSD',
]);

function hasBalancedParens(expression) {
  let depth = 0;
  for (let i = 0; i < expression.length; i += 1) {
    if (expression[i] === '(') depth += 1;
    else if (expression[i] === ')') depth -= 1;
    if (depth < 0) return false;
  }
  return depth === 0;
}

function stripOuterParens(expression) {
  let value = expression.trim();
  while (value.startsWith('(') && value.endsWith(')')) {
    let depth = 0;
    let wrapsAll = true;
    for (let i = 0; i < value.length; i += 1) {
      if (value[i] === '(') depth += 1;
      else if (value[i] === ')') depth -= 1;
      if (depth === 0 && i < value.length - 1) {
        wrapsAll = false;
        break;
      }
    }
    if (!wrapsAll) break;
    value = value.slice(1, -1).trim();
  }
  return value;
}

function normalizeSpdxSpacing(rawExpression) {
  return rawExpression
    .replace(/\s+/g, ' ')
    .replace(/\(\s+/g, '(')
    .replace(/\s+\)/g, ')')
    .replace(/\)(?=(?:OR|AND|WITH)\b)/g, ') ')
    .replace(/(?<=\b(?:OR|AND|WITH))\(/g, ' (')
    .replace(/\s*\/\s*/g, ' OR ')
    .trim();
}

function splitTopLevel(expression, keyword) {
  const parts = [];
  let depth = 0;
  let start = 0;
  const token = ` ${keyword} `;
  for (let i = 0; i < expression.length; i += 1) {
    const ch = expression[i];
    if (ch === '(') depth += 1;
    else if (ch === ')') depth -= 1;
    else if (depth === 0 && expression.slice(i, i + token.length) === token) {
      parts.push(expression.slice(start, i));
      start = i + token.length;
      i += token.length - 1;
    }
  }
  if (parts.length === 0) return null;
  parts.push(expression.slice(start));
  return parts;
}

function isLicenseExpressionCompatible(rawExpression) {
  if (typeof rawExpression !== 'string' || rawExpression.trim().length === 0) return false;
  const normalized = normalizeSpdxSpacing(rawExpression);
  if (!hasBalancedParens(normalized)) return false;
  return evaluateExpression(normalized);
}

function evaluateExpression(expression) {
  const expr = stripOuterParens(expression);
  if (expr.length === 0) return false;
  const orBranches = splitTopLevel(expr, 'OR');
  if (orBranches) return orBranches.some((branch) => evaluateExpression(branch));
  const andBranches = splitTopLevel(expr, 'AND');
  if (andBranches) return andBranches.every((branch) => evaluateExpression(branch));
  const withParts = splitTopLevel(expr, 'WITH');
  if (withParts && withParts.length === 2) {
    const base = stripOuterParens(withParts[0]);
    const exception = stripOuterParens(withParts[1]);
    return GPL3_COMPATIBLE_LICENSES.has(`${base} WITH ${exception}`);
  }
  return GPL3_COMPATIBLE_LICENSES.has(expr);
}

function collectRustLicenseIssues(packages, workspaceMemberIds = null) {
  const memberSet = workspaceMemberIds ? new Set(workspaceMemberIds) : null;
  const issues = [];
  for (const pkg of packages) {
    const isWorkspaceMember = memberSet
      ? memberSet.has(pkg.id)
      : !pkg.source && !pkg.license;
    if (isWorkspaceMember) continue;
    const license = pkg.license;
    if (!isLicenseExpressionCompatible(license)) {
      issues.push(`${pkg.name}@${pkg.version} has incompatible or missing license: ${String(license)}`);
    }
  }
  return issues.sort();
}

function loadCargoMetadata(manifestPath = defaultManifest) {
  if (!fs.existsSync(manifestPath)) {
    throw new Error(`Rust Cargo.toml not found: ${manifestPath}`);
  }
  const lockPath = path.join(path.dirname(manifestPath), 'Cargo.lock');
  if (!fs.existsSync(lockPath)) {
    throw new Error(`Rust Cargo.lock not found: ${lockPath}`);
  }
  const result = spawnSync('cargo', ['metadata', '--format-version', '1', '--locked', '--all-features', '--manifest-path', manifestPath], {
    cwd: path.dirname(manifestPath),
    encoding: 'utf8',
    windowsHide: true,
    maxBuffer: 16 * 1024 * 1024,
  });
  if (result.status !== 0) {
    throw new Error(`cargo metadata failed: ${result.error?.message || result.stderr || result.stdout}`);
  }
  return JSON.parse(result.stdout);
}

function loadRustInventory(manifestPath = defaultManifest) {
  const metadata = loadCargoMetadata(manifestPath);
  const memberSet = new Set(metadata.workspace_members);
  const crates = metadata.packages.filter(pkg => !memberSet.has(pkg.id));
  const issues = collectRustLicenseIssues(metadata.packages, metadata.workspace_members);
  if (issues.length > 0) {
    throw new Error(issues.join('\n'));
  }
  // Stable notice references and SPDX ids regardless of Cargo's enumeration order.
  crates.sort((left, right) => {
    const a = `${left.name} ${left.version}`;
    const b = `${right.name} ${right.version}`;
    return a < b ? -1 : a > b ? 1 : 0;
  });
  // Cargo ids and manifest paths can contain local paths. Keep them out of generated files.
  return {
    totalPackages: metadata.packages.length,
    crates: crates.map(pkg => ({
      name: pkg.name,
      version: pkg.version,
      license: normalizeSpdxSpacing(pkg.license),
      directory: path.dirname(pkg.manifest_path),
      repository: pkg.repository,
      resolved: pkg.source === 'registry+https://github.com/rust-lang/crates.io-index'
        ? `https://crates.io/api/v1/crates/${pkg.name}/${pkg.version}/download`
        : 'NOASSERTION',
    })),
  };
}

function checkRustSupplyChain(manifestPath = defaultManifest) {
  const inventory = loadRustInventory(manifestPath);
  return { totalPackages: inventory.totalPackages, externalPackages: inventory.crates.length };
}

if (require.main === module) {
  try {
    const manifestArg = process.argv[2] ? path.resolve(process.argv[2]) : defaultManifest;
    const report = checkRustSupplyChain(manifestArg);
    process.stdout.write(`rust supply-chain OK: ${report.externalPackages} external crates verified GPL-3.0-compatible\n`);
  } catch (error) {
    process.stderr.write(`rust supply-chain check failed:\n${error.message}\n`);
    process.exitCode = 1;
  }
}

module.exports = {
  GPL3_COMPATIBLE_LICENSES,
  checkRustSupplyChain,
  collectRustLicenseIssues,
  isLicenseExpressionCompatible,
  loadRustInventory,
};
