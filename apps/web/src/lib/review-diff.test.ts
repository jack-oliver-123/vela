/// <reference types="node" />
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, test } from 'vitest';
import { filterReviewFiles, groupReviewDiff, LatestReviewRequest } from './review-diff';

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
