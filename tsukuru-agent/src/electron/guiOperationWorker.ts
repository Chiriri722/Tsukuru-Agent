import os from 'os';
import { parentPort, workerData } from 'worker_threads';
import { redactSensitivePaths } from '../core/diagnostics';
import { throwIfSignalAborted } from '../core/operationRuntime';
import {
    setTrackedProcessObserver,
    terminateTrackedProcessesAndWait,
} from '../core/processRegistry';
import { Logger, ProgressEvent, ProgressSink, toOperationError } from '../core/types';
import { runNativeGuiOperation } from './nativeGui';
import { prepareWolfArchives } from './guiWolfDec';
import { replaceAllStringsAtomic } from './atomicTextReplace';
import { portVersionTranslationsNative } from './versionPort';

export type GuiOperationKind =
    | 'workspace'
    | 'rpg-extract'
    | 'rpg-apply'
    | 'wolf-extract'
    | 'wolf-apply'
    | 'change-all-strings'
    | 'version-port';

export interface GuiOperationRequest {
    operation: GuiOperationKind;
    payload: any;
    settings: { [key: string]: unknown };
    oPath: string;
}

interface GuiWorkerData {
    request: GuiOperationRequest;
    cancelBuffer: SharedArrayBuffer;
    nativePath: string;
}

const data = workerData as GuiWorkerData;
const port = parentPort!;
const cancelFlag = new Int32Array(data.cancelBuffer);
setTrackedProcessObserver((event) => port.postMessage({ type: 'child-process', ...event }));
const controller = new AbortController();
function control(message: { type: string }): void {
    if (message.type === 'cancel') controller.abort({ kind: 'cancelled' });
}
port.on('message', control);
const sensitivePaths = [
    { path: data.request.payload.dir ?? data.request.payload.folder ?? data.request.payload.projectPath, label: 'project' },
    { path: data.request.oPath, label: 'runtime' },
    { path: os.tmpdir(), label: 'temp' },
].filter((entry) => typeof entry.path === 'string' && entry.path.length > 0);

const progress: ProgressSink = {
    set: (percent) => port.postMessage({ type: 'progress', percent }),
    done: () => port.postMessage({ type: 'progress', percent: 100 }),
    setTag: (tag) => port.postMessage({ type: 'tag', tag }),
    report: (event: ProgressEvent) => port.postMessage({ type: 'progress-event', event }),
};

const logger: Logger = {
    info: (message) => log('info', message),
    warn: (message) => log('warn', message),
    error: (message) => log('error', message),
    debug: (message) => log('debug', message),
};

function log(level: string, message: string): void {
    port.postMessage({ type: 'log', level, message: redactSensitivePaths(message, sensitivePaths) });
}

function sharedCancellationSignal(): AbortSignal {
    return {
        get aborted() { return Atomics.load(cancelFlag, 0) === 1; },
        get reason() { return { kind: 'cancelled' }; },
        onabort: null,
        throwIfAborted() {
            if (Atomics.load(cancelFlag, 0) === 1) throw new Error('operation cancelled');
        },
        addEventListener() { /* shared memory is polled at operation checkpoints */ },
        removeEventListener() { /* no-op */ },
        dispatchEvent() { return true; },
    } as AbortSignal;
}

async function execute(): Promise<unknown> {
    const signal = sharedCancellationSignal();
    const host = { executable: data.nativePath, progress, logger, signal: controller.signal };
    try {
        throwIfSignalAborted(signal, 'gui-worker');
        const operation = data.request.operation;
        if (operation === 'workspace' || operation === 'rpg-extract' || operation === 'rpg-apply' || operation === 'wolf-apply') {
            return await runNativeGuiOperation(data.request, host);
        }
        if (operation === 'wolf-extract') {
            const decrypted = await prepareWolfArchives(port, data.request.payload, host);
            throwIfSignalAborted(signal, 'wolf-extract');
            return await runNativeGuiOperation(data.request, host, decrypted);
        }
        if (operation === 'change-all-strings') {
            const { dataRoot, search, replacement } = data.request.payload;
            return replaceAllStringsAtomic(dataRoot, search, replacement, {
                signal,
                onProgress: (percent) => progress.set(percent),
            });
        }
        if (operation === 'version-port') {
            return await portVersionTranslationsNative(data.request.payload, host);
        }
        throw new Error(`unsupported GUI worker operation: ${String(operation)}`);
    } finally {
        port.off('message', control);
        await terminateTrackedProcessesAndWait();
        setTrackedProcessObserver(undefined);
    }
}

void execute().then(
    (result) => port.postMessage({ type: 'result', result }),
    (error) => {
        const operationError = toOperationError(error);
        port.postMessage({ type: 'error', error: operationError.toJSON() });
    },
);
