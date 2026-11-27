import { removeSync } from "fs-extra";
import path from "path";
import { ctx } from '../../../core/context';
import { spawnTracked } from '../../../core/processRegistry';
import { verifyExternalBinary } from '../../../core/externalBinaryPolicy';

export type WolfDecrypterResolver = () => Promise<string | null>;

let wolfDecrypterResolver: WolfDecrypterResolver | null = null;

export function registerWolfDecrypterResolver(resolver: WolfDecrypterResolver | null): void {
    wolfDecrypterResolver = resolver;
}

async function checkDecrypter(): Promise<string | null> {
    if (!wolfDecrypterResolver) {
        return null;
    }
    try {
        return await wolfDecrypterResolver();
    } catch {
        return null;
    }
}

function setProgressBar(now: number, max: number, multipl = 100) {
    ctx().progress.set((now / max) * multipl);
}

function DecryptFile(decrypter: string, file: string) {
    return new Promise<void>((resolve, reject) => {
        const command = verifyExternalBinary('wolfdec-v0.3', decrypter);
        const child = spawnTracked(command, [file], { cwd: path.dirname(file), timeoutMs: 60_000 })
        child.once('error', reject);
        child.once('exit', (code) => {
            if (code !== 0) {
                reject(new Error(`WolfDec exited with code ${String(code)}`));
                return;
            }
            removeSync(file)
            resolve()
        })
    })
}


export async function wolfDecrypt(files: string[]) {
    const decrypter = await checkDecrypter();
    if (decrypter !== null) {
        ctx().progress.setTag?.(`복호화 중`);
        let i = 0;
        for (const file of files) {
            setProgressBar(i, files.length)
            ctx().logger.debug(`Wolf decrypting: ${path.basename(file)}`)
            await DecryptFile(decrypter, file)
            i += 1
        }
        ctx().progress.setTag?.(``);
        return true
    }
    else {
        return false
    }
}
