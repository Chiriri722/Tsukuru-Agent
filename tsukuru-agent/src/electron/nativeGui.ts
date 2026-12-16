import fs from 'fs';
import path from 'path';
import { createInterface } from 'readline';
import { throwIfSignalAborted } from '../core/operationRuntime';
import { spawnTracked } from '../core/processRegistry';
import { ErrorCodes, Logger, OperationError, ProgressEvent, ProgressSink } from '../core/types';
import type { GuiOperationRequest } from './guiOperationWorker';

export interface NativeGuiHost {
    executable: string;
    signal: AbortSignal;
    progress: ProgressSink;
    logger: Logger;
}

function reportEvent(text: string, progress: ProgressSink): void {
    let event: ProgressEvent;
    try { event = JSON.parse(text); } catch { return; }
    if (!event || typeof event.stage !== 'string' || typeof event.operationId !== 'string' ||
        typeof event.unit !== 'string' || !Number.isFinite(event.completed) || !Number.isFinite(event.total) ||
        event.total < 0 || event.completed < 0 || event.completed > event.total) return;
    progress.report?.(event);
}

function reportLine(line: string, { progress, logger }: NativeGuiHost): void {
    if (line.startsWith('[progress-event] ')) return reportEvent(line.slice(17), progress);
    if (line.startsWith('[progress] ')) {
        const text = line.slice(11);
        if (text === 'done') return progress.done();
        if (/^\d{1,3}%$/.test(text)) return progress.set(Math.min(100, parseInt(text, 10)));
        return progress.setTag?.(text);
    }
    const log = /^\[(warn|info|error|debug)\] (.*)$/.exec(line);
    if (log) logger[log[1] as keyof Logger](log[2]);
}

function internal(): OperationError {
    return new OperationError(ErrorCodes.INTERNAL, 'Rust GUI 작업을 완료하지 못했습니다');
}

function readResponse(text: string, code: number | null, signal: AbortSignal): unknown {
    let response;
    try { response = JSON.parse(text); } catch {
        throwIfSignalAborted(signal, 'gui-worker');
        throw internal();
    }
    if (code === 0 && response?.ok === true && response.result !== undefined) return response.result;
    const error = response?.error;
    if (response?.ok === false && typeof error?.code === 'string' && typeof error.message === 'string') {
        throw new OperationError(error.code, error.message, error.details);
    }
    throw internal();
}

export function runNativeGuiOperation(
    request: GuiOperationRequest,
    host: NativeGuiHost,
    wolfDecryptSucceeded = false,
): Promise<unknown> {
    throwIfSignalAborted(host.signal, 'gui-worker');
    if (!path.isAbsolute(host.executable) || !fs.lstatSync(host.executable, { throwIfNoEntry: false })?.isFile()) {
        throw new OperationError(ErrorCodes.PATH_NOT_FOUND, 'Rust GUI 실행 파일을 찾을 수 없습니다');
    }
    const { operation, payload, settings, oPath } = request;
    const line = JSON.stringify({ operation, payload, settings, oPath, wolfDecryptSucceeded }) + '\n';
    const child = spawnTracked(host.executable, ['gui-worker'], { stdio: 'pipe' });
    return new Promise((resolve, reject) => {
        const messages = createInterface({ input: child.stderr!, crlfDelay: Infinity });
        messages.on('line', text => reportLine(text, host));
        const chunks: Buffer[] = [];
        let size = 0;
        child.stdout!.on('data', (chunk: Buffer) => {
            size += chunk.length;
            if (size <= 32 * 1024 * 1024) chunks.push(chunk);
        });
        // Closing the pipe is also a cancellation signal if Electron exits.
        const cancel = () => child.stdin!.end('cancel\n');
        host.signal.addEventListener('abort', cancel, { once: true });
        child.stdin!.on('error', () => { /* The child can finish before a queued cancel reaches stdin. */ });
        child.once('error', () => reject(internal()));
        child.once('close', code => {
            host.signal.removeEventListener('abort', cancel);
            messages.close();
            try {
                if (size > 32 * 1024 * 1024) throw internal();
                resolve(readResponse(Buffer.concat(chunks).toString('utf8'), code, host.signal));
            } catch (error) { reject(error); }
        });
        child.stdin!.write(line);
        if (host.signal.aborted) cancel();
    });
}
