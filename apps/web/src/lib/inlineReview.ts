import { handoffContent, type SessionDraft } from './sessionHandoff';

export interface ReviewAnchor {
  path: string;
  side: 'old' | 'new';
  line: number;
}

export interface ReviewDraft {
  id: number;
  anchor: ReviewAnchor;
  comment: string;
  stale: boolean;
}

export interface ReviewRow {
  anchor?: ReviewAnchor;
  old: number | null;
  new: number | null;
  kind: '+' | '-' | ' ';
}

const emptyDrafts: readonly ReviewDraft[] = [];
const MAX_WINDOW_DRAFTS = 100;
export const MAX_REVIEW_COMMENT_LENGTH = 1000;

export function safeReviewPath(path: string): boolean {
  return !!path && !/^[A-Za-z]:/.test(path) && !/[\\\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/.test(path) &&
    path.split('/').every((part) => part && part !== '.' && part !== '..');
}

function decodeGitPath(value: string): string | null {
  if (!value.startsWith('"')) return value.split('\t', 1)[0];
  const match = /^"((?:[^"\\]|\\.)*)"\t?$/.exec(value);
  if (!match) return null;
  const input = match[1];
  const bytes: number[] = [];
  const encoder = new TextEncoder();
  for (let i = 0; i < input.length; i++) {
    const char = input[i];
    if (char !== '\\') {
      const unicode = String.fromCodePoint(input.codePointAt(i)!);
      bytes.push(...encoder.encode(unicode));
      i += unicode.length - 1;
      continue;
    }
    const octal = /^[0-7]{3}/.exec(input.slice(i + 1));
    if (octal) {
      const byte = Number.parseInt(octal[0], 8);
      if (byte > 255) return null;
      bytes.push(byte);
      i += 3;
    } else if (input[i + 1] === '\\' || input[i + 1] === '"') {
      bytes.push(input.charCodeAt(++i));
    } else {
      return null; // named C escapes encode control characters and are not exportable
    }
  }
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(Uint8Array.from(bytes));
  } catch {
    return null;
  }
}

function headerPath(header: string, prefix: 'a/' | 'b/'): string | null {
  const raw = decodeGitPath(header);
  if (!raw?.startsWith(prefix)) return null;
  const path = raw.slice(2);
  return safeReviewPath(path) ? path : null;
}

export function inlineReviewRows(diff: string): ReadonlyMap<number, ReviewRow> {
  const rows = new Map<number, ReviewRow>();
  let oldPath: string | null = null;
  let newPath: string | null = null;
  let withinFile = false;
  let hunk: { old: number; new: number; oldCount: number; newCount: number } | null = null;
  for (const [index, text] of diff.replace(/\r?\n$/, '').split(/\r?\n/).entries()) {
    if (text.startsWith('diff --git ')) {
      withinFile = true;
      oldPath = newPath = null;
      hunk = null;
      continue;
    }
    if (!withinFile) continue;
    if (text.startsWith('@@')) {
      const range = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(?: |$)/.exec(text);
      hunk = range ? {
        old: Number(range[1]), oldCount: Number(range[2] ?? '1'),
        new: Number(range[3]), newCount: Number(range[4] ?? '1'),
      } : null;
      if (hunk && !Object.values(hunk).every(Number.isSafeInteger)) hunk = null;
      continue;
    }
    if (!hunk) {
      if (text.startsWith('--- ')) oldPath = headerPath(text.slice(4), 'a/');
      else if (text.startsWith('+++ ')) newPath = headerPath(text.slice(4), 'b/');
      continue;
    }

    const kind = text[0];
    if (kind === '\\') continue; // Git's no-final-newline sentinel has no line number.
    const consumesOld = kind === '-' || kind === ' ';
    const consumesNew = kind === '+' || kind === ' ';
    if ((!consumesOld && !consumesNew) || (consumesOld && hunk.oldCount < 1) ||
        (consumesNew && hunk.newCount < 1)) {
      hunk = null;
      continue;
    }
    const old = consumesOld ? hunk.old++ : null;
    const next = consumesNew ? hunk.new++ : null;
    if (consumesOld) hunk.oldCount--;
    if (consumesNew) hunk.newCount--;
    const side: ReviewAnchor['side'] = kind === '-' ? 'old' : 'new';
    const path = side === 'old' ? oldPath : newPath;
    const line = side === 'old' ? old : next;
    const anchor = path && line && Number.isSafeInteger(line) ? { path, side, line } : undefined;
    rows.set(index, { anchor, old, new: next, kind: kind as ReviewRow['kind'] });
    if (hunk.oldCount === 0 && hunk.newCount === 0) hunk = null;
  }
  return rows;
}

export function reviewAnchorLabel(anchor: ReviewAnchor) {
  return `${anchor.path} ${anchor.side === 'old' ? '旧行' : '新行'} ${anchor.line}`;
}

export function exportReviewFeedback(drafts: readonly ReviewDraft[]): string {
  return drafts.filter(({ anchor, stale }) => !stale && safeReviewPath(anchor.path))
    .map(({ anchor, comment }) =>
      `${reviewAnchorLabel(anchor)}\n${comment.split('\n').map((line) => `  ${line}`).join('\n')}`,
    ).join('\n\n');
}

export interface ReviewDraftPlacement {
  subscribe: (listener: () => void) => () => void;
  read: () => SessionDraft;
  apply: (expected: number, text: string, append: boolean) => boolean;
}

export function formatReviewPlacement(drafts: readonly ReviewDraft[]): string | null {
  const body = exportReviewFeedback(drafts);
  return body ? handoffContent(`行审查反馈\n\n${body}`) : null;
}

// Drafts live only in this window and are isolated by the owning worktree.
export class InlineDraftStore {
  private slots = new Map<string, { diff: string | null; drafts: readonly ReviewDraft[] }>();
  private listeners = new Set<() => void>();
  private nextId = 0;

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  read(scope: string): readonly ReviewDraft[] {
    return this.slots.get(scope)?.drafts ?? emptyDrafts;
  }

  private update(scope: string, diff: string | null, drafts: readonly ReviewDraft[]) {
    if (drafts.length > 0) this.slots.set(scope, { diff, drafts });
    else this.slots.delete(scope);
    for (const listener of this.listeners) listener();
  }

  observe(scope: string, diff: string) {
    const entry = this.slots.get(scope);
    if (entry && entry.diff !== null && entry.diff !== diff) {
      this.update(scope, null, entry.drafts.map((draft) => draft.stale ? draft : { ...draft, stale: true }));
    }
  }

  add(scope: string, diff: string, anchor: ReviewAnchor, comment: string): boolean {
    if (!safeReviewPath(anchor.path) ||
        [...this.slots.values()].reduce((count, entry) => count + entry.drafts.length, 0) >= MAX_WINDOW_DRAFTS) {
      return false;
    }
    this.observe(scope, diff);
    this.update(scope, diff, [...this.read(scope), { id: ++this.nextId, anchor, comment, stale: false }]);
    return true;
  }

  edit(scope: string, id: number, comment: string) {
    const entry = this.slots.get(scope);
    if (entry) this.update(scope, entry.diff, entry.drafts.map((draft) =>
      draft.id === id ? { ...draft, comment } : draft,
    ));
  }

  remove(scope: string, id: number) {
    const entry = this.slots.get(scope);
    if (!entry) return;
    const drafts = entry.drafts.filter((draft) => draft.id !== id);
    this.update(scope, drafts.every((draft) => draft.stale) ? null : entry.diff, drafts);
  }
}

export const inlineDraftStore = new InlineDraftStore();
