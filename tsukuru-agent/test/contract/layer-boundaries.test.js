const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');

const appRoot = path.resolve(__dirname, '..', '..');
const {
  checkFileImports,
  collectLayerBoundaryIssues,
  extractImportSpecifiers,
} = require('../../scripts/check-layer-boundaries.js');

test('core, game engines, and headless CLI have zero imports of Electron or outer layers', () => {
  assert.deepEqual(collectLayerBoundaryIssues(appRoot), []);
});

test('layer boundary checker catches forbidden Electron and cross-engine imports', () => {
  const coreViolation = checkFileImports(
    'src/core/sample.ts',
    extractImportSpecifiers(
      [
        "import { app } from 'electron';",
        "import x from '../js/rpgmv/review';",
        "import e = require('electron/main');",
        "const dyn = import('electron/common');",
        'const tpl = require(`electron`);',
      ].join('\n'),
      'src/core/sample.ts',
    ),
    appRoot,
  );
  assert.equal(coreViolation.length, 5);
  assert.match(coreViolation[0], /must not import electron/);
  assert.match(coreViolation[1], /must not import outer layer/);
  assert.match(coreViolation[2], /must not import electron/);
  assert.match(coreViolation[3], /must not import electron/);
  assert.match(coreViolation[4], /must not import electron/);

  const wolfViolation = checkFileImports(
    'src/js/wolf/extract/sample.ts',
    extractImportSpecifiers("import { sleep } from '../../rpgmv/globalutils';\nconst ext = require('../../libs/extentions');", 'src/js/wolf/extract/sample.ts'),
    appRoot,
  );
  assert.equal(wolfViolation.length, 2);
  assert.match(wolfViolation[0], /must not couple Wolf engine/);
  assert.match(wolfViolation[1], /must not couple Wolf engine/);

  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'tsukuru-layer-js-'));
  try {
    fs.mkdirSync(path.join(tmpRoot, 'src', 'js'), { recursive: true });
    fs.writeFileSync(path.join(tmpRoot, 'src', 'js', 'raw.js'), "require('electron');\n");
    const rawIssues = collectLayerBoundaryIssues(tmpRoot);
    assert.equal(rawIssues.length, 1);
    assert.match(rawIssues[0], /src\/js\/raw\.js:1 must not import electron/);
  } finally {
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  }
});
