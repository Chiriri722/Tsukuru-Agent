const fs = require('node:fs');
const path = require('node:path');
const ts = require('typescript');

const appRoot = path.resolve(__dirname, '..');

function listTsFiles(rootDir) {
  const files = [];
  if (!fs.existsSync(rootDir)) return files;
  const visit = (dir) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const fullPath = path.join(dir, entry.name);
      if (entry.isDirectory()) visit(fullPath);
      else if (entry.isFile() && entry.name.endsWith('.ts') && !entry.name.endsWith('.d.ts')) {
        files.push(fullPath);
      }
    }
  };
  visit(rootDir);
  return files.sort();
}

function extractImportSpecifiers(source, filePath) {
  const sourceFile = ts.createSourceFile(filePath, source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
  const specifiers = [];
  const visit = (node) => {
    if ((ts.isImportDeclaration(node) || ts.isExportDeclaration(node))
      && node.moduleSpecifier && ts.isStringLiteral(node.moduleSpecifier)) {
      const line = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile)).line + 1;
      specifiers.push({ specifier: node.moduleSpecifier.text, line });
    } else if (ts.isCallExpression(node)
      && ts.isIdentifier(node.expression)
      && node.expression.text === 'require'
      && node.arguments.length === 1
      && ts.isStringLiteral(node.arguments[0])) {
      const line = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile)).line + 1;
      specifiers.push({ specifier: node.arguments[0].text, line });
    }
    ts.forEachChild(node, visit);
  };
  visit(sourceFile);
  return specifiers;
}

function resolveTarget(fromFile, specifier, rootDir) {
  if (!specifier.startsWith('.')) return { kind: 'package', name: specifier };
  const resolved = path.resolve(path.dirname(fromFile), specifier);
  const relative = path.relative(rootDir, resolved).replaceAll('\\', '/').replace(/\.(?:ts|js)$/, '');
  return { kind: 'local', path: relative };
}

function checkFileImports(relativeFile, specifiers, rootDir) {
  const violations = [];
  const fullPath = path.join(rootDir, relativeFile);
  const isCore = relativeFile.startsWith('src/core/');
  const isEngineJs = relativeFile.startsWith('src/js/');
  const isWolf = relativeFile.startsWith('src/js/wolf/');
  const isCli = relativeFile.startsWith('src/cli/') && relativeFile !== 'src/cli/electronMain.ts';

  for (const { specifier, line } of specifiers) {
    const target = resolveTarget(fullPath, specifier, rootDir);
    if (target.kind === 'package') {
      if ((isCore || isEngineJs || isCli) && target.name === 'electron') {
        violations.push(`${relativeFile}:${line} must not import electron`);
      }
      continue;
    }
    const localPath = target.path;
    if ((isCore || isEngineJs || isCli) && (localPath === 'main' || localPath.startsWith('src/electron/'))) {
      violations.push(`${relativeFile}:${line} must not import Electron layer (${localPath})`);
    }
    if (isCore && (localPath.startsWith('src/js/') || localPath.startsWith('src/cli/') || localPath === 'src/utils')) {
      violations.push(`${relativeFile}:${line} must not import outer layer (${localPath})`);
    }
    if (isWolf && (localPath.startsWith('src/js/rpgmv/') || localPath.startsWith('src/js/libs/'))) {
      violations.push(`${relativeFile}:${line} must not couple Wolf engine to ${localPath}`);
    }
  }
  return violations;
}

function collectLayerBoundaryIssues(rootDir = appRoot) {
  const violations = [];
  for (const dir of ['src/core', 'src/js', 'src/cli']) {
    for (const filePath of listTsFiles(path.join(rootDir, dir))) {
      const relative = path.relative(rootDir, filePath).replaceAll('\\', '/');
      const source = fs.readFileSync(filePath, 'utf8');
      const specifiers = extractImportSpecifiers(source, relative);
      violations.push(...checkFileImports(relative, specifiers, rootDir));
    }
  }
  return violations.sort();
}

function checkLayerBoundaries(rootDir = appRoot) {
  const issues = collectLayerBoundaryIssues(rootDir);
  if (issues.length > 0) {
    throw new Error(issues.join('\n'));
  }
}

if (require.main === module) {
  try {
    checkLayerBoundaries();
    process.stdout.write('layer boundaries OK: core, engines, and headless CLI are decoupled from Electron\n');
  } catch (error) {
    process.stderr.write(`layer boundary check failed:\n${error.message}\n`);
    process.exitCode = 1;
  }
}

module.exports = {
  checkFileImports,
  checkLayerBoundaries,
  collectLayerBoundaryIssues,
  extractImportSpecifiers,
};
