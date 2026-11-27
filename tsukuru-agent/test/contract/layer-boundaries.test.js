const assert = require('node:assert/strict');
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
    extractImportSpecifiers("import { app } from 'electron';\nimport x from '../js/rpgmv/review';", 'src/core/sample.ts'),
    appRoot,
  );
  assert.equal(coreViolation.length, 2);
  assert.match(coreViolation[0], /must not import electron/);
  assert.match(coreViolation[1], /must not import outer layer/);

  const wolfViolation = checkFileImports(
    'src/js/wolf/extract/sample.ts',
    extractImportSpecifiers("import { sleep } from '../../rpgmv/globalutils';\nconst ext = require('../../libs/extentions');", 'src/js/wolf/extract/sample.ts'),
    appRoot,
  );
  assert.equal(wolfViolation.length, 2);
  assert.match(wolfViolation[0], /must not couple Wolf engine/);
  assert.match(wolfViolation[1], /must not couple Wolf engine/);
});
