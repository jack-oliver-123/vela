/// <reference types="node" />
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, test } from 'vitest';
import {
  diffDisplayNotices,
  DiffRefreshScheduler,
  filterReviewFiles,
  groupReviewDiff,
  LatestReviewRequest,
} from './review-diff';

test('navigates and filters actual worktree changes, including a spaced filename and a late file', () => {
  const cwd = mkdtempSync(join(tmpdir(), 'vela-review-'));
  const git = (...args: string[]) => execFileSync('git', ['-c', 'core.quotePath=false', ...args], { cwd, encoding: 'utf8' });
  try {
    git('init', '-q');
    writeFileSync(join(cwd, 'a.txt'), 'before\n');
    writeFileSync(join(cwd, 'z 中文.txt'), 'before\n');
    git('add', '.');
    writeFileSync(join(cwd, 'a.txt'), 'after\n'.repeat(2100));
    writeFileSync(join(cwd, 'z 中文.txt'), 'changed  \n');
    const { files, lines } = groupReviewDiff(git('diff', '--no-ext-diff'));
    expect(lines.length).toBeGreaterThan(2000);
    expect(files.map((file) => file.path)).toEqual(['a.txt', 'z 中文.txt']);
    const filtered = filterReviewFiles(files, ' Z 中文 ');
    expect(filtered).toHaveLength(1);
    expect(filtered[0].lines.filter((line) => line.kind === '+').map((line) => line.text))
      .toEqual(['+changed  ']);
    expect(filterReviewFiles(files, 'missing')).toEqual([]);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test('a quoted Git header cannot inherit the previous file name', () => {
  const { files } = groupReviewDiff('diff --git a/foo b/foo\ndiff --git "a/tab\\tfile" "b/tab\\tfile"');
  // The quoted \t escape decodes to the real filename, tab included.
  expect(files.map((file) => file.path)).toEqual(['foo', 'tab\tfile']);
  expect(filterReviewFiles(files, 'tab\tfile')).toHaveLength(1);
});

test('hunk content starting with ++ or -- keeps its kind and line numbers', () => {
  const { files } = groupReviewDiff([
    'diff --git a/a.txt b/a.txt',
    '--- a/a.txt',
    '+++ b/a.txt',
    '@@ -10,3 +20,3 @@',
    '--- a/fake',
    '+++ b/fake',
    ' same',
  ].join('\n'));
  expect(files).toHaveLength(1);
  expect(files[0].path).toBe('a.txt');
  expect(files[0].lines.filter((line) => line.kind === '+' || line.kind === '-')
    .map((line) => [line.kind, line.old, line.new]))
    .toEqual([['-', 10, null], ['+', null, 20]]);
  expect(files[0].lines.at(-1)).toMatchObject({ kind: ' ', old: 11, new: 21 });
});

test('only the latest live request can update the review', async () => {
  const requests = new LatestReviewRequest();
  const rendered: string[] = [];
  const stale = requests.begin();
  const latest = requests.begin();
  await Promise.resolve('latest').then((result) => { if (latest()) rendered.push(result); });
  await Promise.resolve('stale').then((result) => { if (stale()) rendered.push(result); });
  const pending = requests.begin();
  requests.invalidate();
  await Promise.resolve('after invalidation').then((result) => { if (pending()) rendered.push(result); });
  expect(rendered).toEqual(['latest']);
});

test('grouping counts added and removed lines per file in the same pass', () => {
  const { files } = groupReviewDiff([
    'diff --git a/a.txt b/a.txt',
    '--- a/a.txt',
    '+++ b/a.txt',
    '@@ -1,2 +1,3 @@',
    ' same',
    '-old',
    '+new',
    '+more',
    'diff --git a/b.txt b/b.txt',
    '--- a/b.txt',
    '+++ b/b.txt',
    '@@ -1 +1 @@',
    '-x',
    '+y',
  ].join('\n'));
  expect(files.map((file) => [file.path, file.added, file.removed])).toEqual([
    ['a.txt', 2, 1],
    ['b.txt', 1, 1],
  ]);
});

function fakeTimers() {
  let now = 0;
  let nextId = 1;
  const pending = new Map<number, { at: number; run: () => void }>();
  return {
    timers: {
      now: () => now,
      setTimeout: (run: () => void, delayMs: number) => {
        const id = nextId++;
        pending.set(id, { at: now + delayMs, run });
        return id;
      },
      clearTimeout: (timer: unknown) => {
        pending.delete(timer as number);
      },
    },
    advance(ms: number) {
      now += ms;
      for (const [id, entry] of [...pending]) {
        if (entry.at <= now) {
          pending.delete(id);
          entry.run();
        }
      }
    },
  };
}

test('diff refresh scheduler coalesces a burst of tool results into one pull', () => {
  const clock = fakeTimers();
  let pulls = 0;
  const scheduler = new DiffRefreshScheduler(() => { pulls++; }, 800, 3000, clock.timers);
  scheduler.request();
  clock.advance(400);
  scheduler.request();
  clock.advance(400);
  scheduler.request();
  clock.advance(799);
  expect(pulls).toBe(0);
  clock.advance(1);
  expect(pulls).toBe(1);
  expect(scheduler.pending).toBe(false);
});

test('diff refresh scheduler caps the wait during a continuous tool chain', () => {
  const clock = fakeTimers();
  let pulls = 0;
  const scheduler = new DiffRefreshScheduler(() => { pulls++; }, 800, 3000, clock.timers);
  scheduler.request();
  for (let step = 0; step < 7; step++) {
    clock.advance(400);
    scheduler.request();
  }
  // 2.8s elapsed with requests every 400ms: the max-wait cap fires at 3s
  // even though the trailing delay never elapses.
  clock.advance(199);
  expect(pulls).toBe(0);
  clock.advance(1);
  expect(pulls).toBe(1);
});

test('cancelling the scheduler drops the pending pull (manual refresh supersedes)', () => {
  const clock = fakeTimers();
  let pulls = 0;
  const scheduler = new DiffRefreshScheduler(() => { pulls++; }, 800, 3000, clock.timers);
  scheduler.request();
  scheduler.cancel();
  clock.advance(5000);
  expect(pulls).toBe(0);
  expect(scheduler.pending).toBe(false);
});

test('truncation and hidden-file notices are surfaced from the diff tail', () => {
  const diff = [
    'diff --git a/big.txt b/big.txt',
    '+[Diff 过大已截断：内容行伪造的标记不算披露]',
    ' [已隐藏受保护或仓库配置文件的变更内容：上下文行也不算]',
    '[Diff 过大已截断：完整 Diff 共 3000000 字节，此处仅显示前 2097152 字节；改动文件共 2 个：big.txt、late.txt]',
    '[已隐藏受保护或仓库配置文件的变更内容：.env]',
  ].join('\n');
  expect(diffDisplayNotices(diff)).toEqual([
    '[Diff 过大已截断：完整 Diff 共 3000000 字节，此处仅显示前 2097152 字节；改动文件共 2 个：big.txt、late.txt]',
    '[已隐藏受保护或仓库配置文件的变更内容：.env]',
  ]);
  expect(diffDisplayNotices('diff --git a/a b/a\n+hello')).toEqual([]);
});
