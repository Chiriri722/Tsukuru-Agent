const fs = require('node:fs');
const path = require('node:path');
const ts = require('typescript');

const appRoot = path.resolve(__dirname, '..');
const SOURCE_EXTENSIONS = /\.(?:ts|tsx|js|mjs|cjs)$/;

function listSourceFiles(rootDir) {
  const files = [];
  if (!fs.existsSync(rootDir)) return files;
  const visit = (dir) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const fullPath = path.join(dir, entry.name);
      if (entry.isDirectory()) visit(fullPath);
      else if (entry.isFile() && SOURCE_EXTENSIONS.test(entry.name) && !entry.name.endsWith('.d.ts')) {
        files.push(fullPath);
      }
    }
  };
  visit(rootDir);
  return files.sort();
}

function readStaticString(node) {
  if (!node) return null;
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
    return node.text;
  }
  return null;
}

function extractImportSpecifiers(source, filePath) {
  const scriptKind = filePath.endsWith('.tsx')
    ? ts.ScriptKind.TSX
    : (/\.(?:js|mjs|cjs)$/.test(filePath) ? ts.ScriptKind.JS : ts.ScriptKind.TS);
  const sourceFile = ts.createSourceFile(filePath, source, ts.ScriptTarget.Latest, true, scriptKind);
  const specifiers = [];
  const push = (node, specifier) => {
    if (specifier === null) return;
    const line = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile)).line + 1;
    specifiers.push({ specifier, line });
  };
  const visit = (node) => {
    if (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) {
      push(node, readStaticString(node.moduleSpecifier));
    } else if (ts.isImportEqualsDeclaration(node) && ts.isExternalModuleReference(node.moduleReference)) {
      push(node, readStaticString(node.moduleReference.expression));
    } else if (ts.isCallExpression(node) && node.arguments.length === 1) {
      const isRequire = ts.isIdentifier(node.expression) && node.expression.text === 'require';
      const isDynamicImport = node.expression.kind === ts.SyntaxKind.ImportKeyword;
      if (isRequire || isDynamicImport) {
        push(node, readStaticString(node.arguments[0]));
      }
    }
    ts.forEachChild(node, visit);
  };
  visit(sourceFile);
  return specifiers;
}

function resolveTarget(fromFile, specifier, rootDir) {
  if (!specifier.startsWith('.')) return { kind: 'package', name: specifier };
  const resolved = path.resolve(path.dirname(fromFile), specifier);
  const relative = path.relative(rootDir, resolved).replaceAll('\\', '/').replace(SOURCE_EXTENSIONS, '');
  return { kind: 'local', path: relative };
}

function isElectronPackage(name) {
  return name === 'electron' || name.startsWith('electron/');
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
      if ((isCore || isEngineJs || isCli) && isElectronPackage(target.name)) {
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
    for (const filePath of listSourceFiles(path.join(rootDir, dir))) {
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
