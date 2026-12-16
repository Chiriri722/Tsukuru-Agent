import fs from 'fs';
import path from 'path';
import { MessagePort } from 'worker_threads';
import { findLinkedPathComponent } from '../core/pathSafety';
import { throwIfSignalAborted } from '../core/operationRuntime';
import { terminateTrackedProcesses } from '../core/processRegistry';
import { ErrorCodes, OperationError } from '../core/types';
import { decryptWolfArchive } from '../js/wolf/extract/decrypter';
import { getAllFileInDir } from '../utils';
import type { NativeGuiHost } from './nativeGui';

function requestExecutable(port: MessagePort, signal: AbortSignal): Promise<string | null> {
    throwIfSignalAborted(signal, 'wolfdec');
    return new Promise((resolve, reject) => {
        const cleanup = () => {
            signal.removeEventListener('abort', cancel);
            port.off('message', receive);
        };
        const cancel = () => {
            cleanup();
            reject(new OperationError(ErrorCodes.OPERATION_CANCELLED, '작업이 취소되었습니다'));
        };
        const receive = (response: { type: string; executable: string | null; failed?: boolean }) => {
            if (response.type !== 'wolfdec') return;
            cleanup();
            if (response.failed) {
                reject(new OperationError(ErrorCodes.EXTERNAL_BINARY_INTEGRITY, 'WolfDec 검증에 실패했습니다'));
            } else resolve(response.executable);
        };
        signal.addEventListener('abort', cancel, { once: true });
        port.on('message', receive);
        port.postMessage({ type: 'request-wolfdec' });
    });
}

function archives(folder: string, force: boolean): string[] {
    if (!path.isAbsolute(folder) || findLinkedPathComponent(folder) ||
        !fs.lstatSync(folder, { throwIfNoEntry: false })?.isDirectory()) return [];
    if (!force && fs.existsSync(path.join(folder, '_Extract'))) return [];
    const isData = path.basename(folder).toLowerCase() === 'data';
    if (!isData && !fs.existsSync(path.join(folder, 'Data.wolf')) &&
        !fs.existsSync(path.join(folder, 'data')) && !fs.existsSync(path.join(folder, 'Data'))) return [];
    const files = getAllFileInDir(folder, '.wolf');
    // Only the game's adjacent Data.wolf can belong to a selected data folder.
    const adjacent = path.join(path.dirname(folder), 'Data.wolf');
    if (isData && fs.lstatSync(adjacent, { throwIfNoEntry: false })?.isFile()) files.push(adjacent);
    return files;
}

export async function prepareWolfArchives(
    port: MessagePort, payload: { folder: string; config: { force?: boolean } }, host: NativeGuiHost,
): Promise<boolean> {
    const files = archives(payload.folder, payload.config?.force === true);
    if (!files.length) return false;
    const executable = await requestExecutable(port, host.signal);
    if (!executable) {
        host.logger.warn('wolf 아카이브 복호화를 건너뛰었습니다(복호화 도구 부재 또는 실패)');
        return false;
    }
    host.progress.setTag?.('복호화 중');
    host.signal.addEventListener('abort', terminateTrackedProcesses, { once: true });
    try {
        for (const [index, file] of files.entries()) {
            throwIfSignalAborted(host.signal, 'wolfdec');
            host.progress.set(index / files.length * 100);
            // The adapter rechecks the pinned executable immediately before each spawn.
            await decryptWolfArchive(executable, file);
        }
        return true;
    } catch (error) {
        throwIfSignalAborted(host.signal, 'wolfdec');
        throw error;
    } finally {
        host.signal.removeEventListener('abort', terminateTrackedProcesses);
        host.progress.setTag?.('');
    }
}
