import { decodeGitQuotedPath, parseDiff } from './transcript';

type Line = ReturnType<typeof parseDiff>[number];

export interface ReviewDiffFile {
  id: number;
  path: string;
  lines: Line[];
  added: number;
  removed: number;
}

/**
 * One parse pass for the whole review surface (issue #146): the file
 * list, per-file +/- counts, and the flat line list all come from this
 * single grouping, memoized by the caller on the diff text.
 */
export function groupReviewDiff(diff: string) {
  const lines = parseDiff(diff.replace(/\r?\n$/, ''));
  const files: ReviewDiffFile[] = [];
  let file: ReviewDiffFile | undefined;
  for (const line of lines) {
    if (line.kind === 'file') {
      // parseDiff already resolved this file's real path (decoding Git-quoted
      // headers and refining from ---/+++/rename lines); fall back to the raw
      // header only when it could not.
      const path = line.path || line.text.slice('diff --git '.length);
      file = { id: files.length, path, lines: [], added: 0, removed: 0 };
      files.push(file);
    } else if (file && line.kind === ' ' && line.text.startsWith('rename to ')) {
      const raw = line.text.slice('rename to '.length);
      file.path = decodeGitQuotedPath(raw) ?? raw;
    }
    if (file) {
      if (line.kind === '+') file.added++;
      else if (line.kind === '-') file.removed++;
    }
    file?.lines.push(line);
  }
  return { files, lines };
}

export function filterReviewFiles(files: ReviewDiffFile[], query: string) {
  const needle = query.trim().toLowerCase();
  return files.filter((file) => file.path.toLowerCase().includes(needle));
}

// Invalidate responses rather than expecting IPC requests to be abortable.
export class LatestReviewRequest {
  private sequence = 0;

  begin() {
    const sequence = ++this.sequence;
    return () => sequence === this.sequence;
  }

  invalidate() {
    this.sequence++;
  }
}

export interface DiffRefreshTimers {
  now: () => number;
  setTimeout: (run: () => void, delayMs: number) => unknown;
  clearTimeout: (timer: unknown) => void;
}

const defaultTimers: DiffRefreshTimers = {
  now: () => Date.now(),
  setTimeout: (run, delayMs) => setTimeout(run, delayMs),
  clearTimeout: (timer) => clearTimeout(timer as ReturnType<typeof setTimeout>),
};

/**
 * Coalesces bursts of tool-result diff refreshes (issue #146): each
 * request restarts the trailing delay, but a refresh fires at most
 * `maxWaitMs` after the first pending request, so a long tool chain
 * still updates periodically instead of re-pulling the full diff after
 * every single tool result. Manual/settlement refreshes bypass this
 * scheduler and call `cancel` so no duplicate pull follows.
 */
export class DiffRefreshScheduler {
  private timer: unknown = null;
  private firstPendingAt: number | null = null;

  constructor(
    private readonly run: () => void,
    private readonly delayMs = 800,
    private readonly maxWaitMs = 3000,
    private readonly timers: DiffRefreshTimers = defaultTimers,
  ) {}

  get pending() {
    return this.firstPendingAt !== null;
  }

  request() {
    const now = this.timers.now();
    if (this.firstPendingAt === null) this.firstPendingAt = now;
    if (this.timer !== null) this.timers.clearTimeout(this.timer);
    const wait = Math.min(
      this.delayMs,
      Math.max(0, this.firstPendingAt + this.maxWaitMs - now),
    );
    this.timer = this.timers.setTimeout(() => {
      this.timer = null;
      this.firstPendingAt = null;
      this.run();
    }, wait);
  }

  cancel() {
    if (this.timer !== null) this.timers.clearTimeout(this.timer);
    this.timer = null;
    this.firstPendingAt = null;
  }
}

/**
 * Backend disclosure lines appended after the diff body: the truncation
 * marker (with the full byte count and changed-file list) and the
 * hidden protected-file notice. They sit on the last lines, which the
 * line cap collapses away on exactly the oversized diffs they describe,
 * so the view surfaces them in a banner above the diff instead of
 * relying on the tail being visible. Diff content lines are prefixed
 * (+/-/space), so a column-0 bracket line only comes from the backend.
 */
export function diffDisplayNotices(diff: string): string[] {
  return diff
    .split('\n')
    .filter(
      (line) =>
        line.startsWith('[Diff 过大已截断：') ||
        line.startsWith('[已隐藏受保护或仓库配置文件的变更内容：'),
    );
}
