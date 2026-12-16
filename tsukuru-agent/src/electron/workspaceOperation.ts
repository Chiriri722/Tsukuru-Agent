import type { BrowserWindow, Dialog, OpenDialogOptions } from 'electron';
import fs from 'fs';
import path from 'path';
import { throwIfSignalAborted } from '../core/operationRuntime';
import { findLinkedPathComponent } from '../core/pathSafety';
import { publicErrorMessage } from '../core/publicError';
import { cancelGuiOperation, runGuiOperation } from './guiWorkerService';
import { guiOperationCancellation } from './operationCancellation';

type Action = 'extract' | 'pack' | 'patch' | 'verify' | 'apply';
type Folder = 'project' | 'source' | 'destination';
interface Picker {
  folder(kind: Folder): Promise<string | undefined>;
  patches(): Promise<string | undefined>;
}

export function workspacePicker(dialog: Dialog, parent: BrowserWindow, english: boolean): Picker {
  const titles = english
    ? { project: 'Select game or workspace', source: 'Select original game', destination: 'Select parent folder for completed game' }
    : { project: '게임 또는 작업 폴더 선택', source: '원본 게임 폴더 선택', destination: '완성본을 저장할 상위 폴더 선택' };
  async function pick(options: OpenDialogOptions) {
    const result = await dialog.showOpenDialog(parent, options);
    return result.canceled ? undefined : result.filePaths[0];
  }
  return {
    folder: kind => pick({ title: titles[kind], properties: ['openDirectory'] }),
    patches: () => pick({
      title: english ? 'Select translation patch' : '번역 패치 선택',
      properties: ['openFile'], filters: [{ name: 'JSON', extensions: ['json'] }],
    }),
  };
}

async function directory(picker: Picker, kind: Folder, signal: AbortSignal) {
  const selected = await picker.folder(kind);
  throwIfSignalAborted(signal, 'select-folder');
  if (!selected) return;
  if (!path.isAbsolute(selected) || !path.basename(selected) ||
      findLinkedPathComponent(selected) || !(await fs.promises.lstat(selected)).isDirectory()) {
    throw new Error('Select a local folder without links.');
  }
  return path.resolve(selected);
}

async function readPatches(file: string) {
  if (!path.isAbsolute(file) || path.extname(file).toLowerCase() !== '.json' || findLinkedPathComponent(file)) {
    throw new Error('Select a JSON patch file without links.');
  }
  const stat = await fs.promises.lstat(file);
  if (!stat.isFile() || stat.size > 8 * 1024 * 1024) throw new Error('Select a JSON file up to 8 MiB.');
  let parsed;
  try {
    parsed = JSON.parse((await fs.promises.readFile(file, 'utf8')).replace(/^\uFEFF/, ''));
  } catch {
    throw new Error('Cannot read JSON patch file.');
  }
  // Only patch entries cross the boundary. Paths, operation and flags come from the main process.
  const entries = Array.isArray(parsed) ? parsed : parsed?.patches;
  if (!Array.isArray(entries)) throw new Error('Expected a JSON array of patches.');
  return entries;
}

async function buildRequest(action: Action, picker: Picker, signal: AbortSignal) {
  const projectPath = await directory(picker, 'project', signal);
  if (!projectPath) return;
  const options: { translationPack?: boolean; containerSourcePath?: string } = {};
  let outputPath: string | undefined;
  let patches = [];
  if (action === 'pack') {
    options.translationPack = true;
    outputPath = projectPath + '_tsukuru';
  } else if (action === 'patch') {
    const file = await picker.patches();
    if (!file) return;
    patches = await readPatches(file);
  } else if (action === 'apply') {
    if (['.tsukuru-rpg-pack.json', '.tsukuru-container.json'].some(name => fs.existsSync(path.join(projectPath, name)))) {
      options.containerSourcePath = await directory(picker, 'source', signal);
      if (!options.containerSourcePath) return;
    }
    const destination = await directory(picker, 'destination', signal);
    if (!destination) return;
    outputPath = path.join(destination, path.basename(projectPath) + '_Completed');
  }
  return {
    schemaVersion: 2, operation: action === 'pack' ? 'extract' : action,
    format: 'auto', profile: 'standard', projectPath, outputPath, options, patches,
  };
}

interface WorkspaceResult {
  ok: boolean;
  artifacts: string[];
  format: string;
  warnings: string[];
  error?: { code: string; message: string };
}

export async function runWorkspaceOperation(action: Action, picker: Picker) {
  const token = guiOperationCancellation.begin(cancelGuiOperation);
  const cancelled = { ok: false, cancelled: true };
  try {
    const request = await buildRequest(action, picker, token.signal);
    if (!request || token.signal.aborted) return cancelled;
    const result = await runGuiOperation({
      operation: 'workspace', payload: request, settings: {}, oPath: globalThis.oPath ?? '',
    }) as WorkspaceResult;
    if (result.ok) {
      const artifacts = result.artifacts.map(file => path.basename(file));
      return { ok: true, format: result.format, artifacts, warnings: result.warnings.length };
    }
    if (token.signal.aborted) return cancelled;
    return { ok: false, error: { code: result.error?.code, message: publicErrorMessage(new Error(result.error?.message)) } };
  } catch (error) {
    if (token.signal.aborted) return cancelled;
    return { ok: false, error: { message: publicErrorMessage(error) } };
  } finally {
    guiOperationCancellation.finish(token.id);
  }
}
