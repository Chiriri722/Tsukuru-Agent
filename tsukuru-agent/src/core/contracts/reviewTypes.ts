import type { GlossaryTerm } from '../schema';

export interface ReviewEntry {
    id: string;
    sourceFile: string;
    dataPath: string;
    extractFile: string;
    lineStart: number;
    lineEnd: number;
    category: 'dialogue' | 'choice' | 'database' | 'system' | 'plugin' | 'script' | 'note' | 'other';
    source: string | null;
    text: string;
    sourceHash: string | null;
    currentHash: string;
    state: 'source-preserved' | 'changed' | 'unsupported';
    supported: boolean;
    contextStatus: 'available' | 'unavailable' | 'not-applicable';
    groupId?: string;
    command?: {
        code: number;
        index: number;
        listPath: string;
        indent?: number;
        eventIndex?: number;
        pageIndex?: number;
    };
}

export interface ReviewGroup {
    id: string;
    file: string;
    listPath: string;
    headerIndex: number;
    lines: { id: string; source: string }[];
    omittedLines: number;
    contextHash: string;
    speaker: {
        status: 'explicit' | 'unknown';
        name?: string;
        basis: '101.parameters.4' | 'dynamic-name' | 'no-explicit-name';
    };
}

export interface RpgReviewReport {
    schemaVersion: 1;
    kind: 'rpg-review';
    workspaceHash: string;
    totalEntries: number;
    omittedEntries: number;
    entries: ReviewEntry[];
    groups: ReviewGroup[];
    preview?: {
        mode: 'offline';
        approved: false;
        sourceLanguage: string;
        targetLanguage: string;
        entryIds: string[];
        glossaryVersion: string | null;
        glossaryHash: string;
        terms: GlossaryTerm[];
        omittedTerms: number;
        requestHash: string;
    };
}
