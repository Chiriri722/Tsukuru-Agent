import iconv from 'iconv-lite';
import { ctx } from './context';

export function decodeEncoding(buffer: Uint8Array): string {
    if (ctx().wolf.metadata.ver === 2) {
        return iconv.decode(Buffer.from(buffer), 'Shift_JIS');
    }
    return Buffer.from(buffer).toString('utf-8');
}
