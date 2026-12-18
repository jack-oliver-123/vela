/// <reference types="node" />
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, test } from 'vitest';
import { exportReviewFeedback, formatReviewPlacement, InlineDraftStore, inlineReviewRows } from './inlineReview';

test('anchors genuine Git rows including a quoted Unicode path, a +++ source line and context', () => {
  const cwd = mkdtempSync(join(tmpdir(), 'vela-inline-review-'));
  const git = (...args: string[]) => execFileSync('git', args, { cwd, encoding: 'utf8' });
  try {
    git('init', '-q');
    git('config', 'core.quotePath', 'true');
    const file = join(cwd, '验收 文件.md');
    writeFileSync(file, 'unchanged\nold text\nlast context\n');
    git('add', '.');
    writeFileSync(file, 'unchanged\n++source text\nlast context\n');
    const diff = git('diff', '--no-ext-diff');
    const rows = [...inlineReviewRows(diff).values()];
    expect(rows).toEqual([
      {kind:' ', old:1, new:1, anchor:{path:'验收 文件.md',side:'new',line:1}},
      {kind:'-', old:2, new:null, anchor:{path:'验收 文件.md',side:'old',line:2}},
      {kind:'+', old:null, new:2, anchor:{path:'验收 文件.md',side:'new',line:2}},
      {kind:' ', old:3, new:3, anchor:{path:'验收 文件.md',side:'new',line:3}},
    ]);
  } finally {
    rmSync(cwd, { recursive:true, force:true });
  }
});

test('anchors a deleted line on the old path and never exports absolute or escaping paths', () => {
  const diff = [
    'diff --git a/removed b/removed', '--- a/removed', '+++ /dev/null',
    '@@ -10 +0,0 @@', '-made obsolete', '\\ No newline at end of file',
    'diff --git a/fake b/fake', '--- a/fake', '+++ b/../../secret.txt',
    '@@ -0,0 +1 @@', '+secret',
    'diff --git a/file b/file', '--- a/file', '+++ b/C:/secret.txt',
    '@@ -0,0 +2 @@', '+secret2',
  ].join('\n');
  const rows = [...inlineReviewRows(diff).values()];
  expect(rows.map((row) => row.anchor)).toEqual([{path:'removed',side:'old',line:10}, undefined, undefined]);
});

test('anchors use respective old and new paths in a renamed patch', () => {
  const diff = [
    'diff --git a/before b/after', 'rename from before', 'rename to after',
    '--- a/before', '+++ b/after', '@@ -3 +5 @@', '-old text', '+new text',
  ].join('\n');
  expect([...inlineReviewRows(diff).values()].map((row) => row.anchor)).toEqual([
    {path:'before',side:'old',line:3}, {path:'after',side:'new',line:5},
  ]);
});

test('drafts are scoped, remain editable, and never reactivate an old anchor after working diff changes', () => {
  const store = new InlineDraftStore();
  const anchor = { path:'src/app.ts', side:'new' as const, line:8 };
  expect(store.add('task A', 'diff original', anchor, 'first note')).toBe(true);
  expect(store.add('task B', 'other task diff', anchor, 'separate note')).toBe(true);
  expect(exportReviewFeedback(store.read('task A'))).toBe('src/app.ts 新行 8\n  first note');
  store.observe('task A', 'diff original');
  expect(store.read('task A')[0].stale).toBe(false);
  store.observe('task A', 'changed source at same coordinates');
  store.observe('task A', 'diff original');
  const old = store.read('task A')[0];
  store.edit('task A', old.id, 'updated note');
  expect(store.read('task A')[0]).toMatchObject({ stale:true, comment:'updated note' });
  expect(exportReviewFeedback(store.read('task A'))).toBe('');
  expect(exportReviewFeedback(store.read('task B'))).toContain('separate note');
  expect(store.add('task A', 'diff original', anchor, 'new anchored note')).toBe(true);
  expect(exportReviewFeedback(store.read('task A'))).toBe('src/app.ts 新行 8\n  new anchored note');
  store.remove('task A', old.id);
  expect(store.read('task A')).toHaveLength(1);
});

test('message preview includes only valid anchored review text and rejects an oversized excerpt', () => {
  const good = { id:1, anchor:{path:'src/app.ts', side:'new' as const, line:8}, comment:'修正边界', stale:false };
  const stale = { ...good, id:2, comment:'旧评论', stale:true };
  const unsafe = { ...good, id:3, anchor:{...good.anchor,path:'C:/hidden'}, comment:'不展示' };
  expect(formatReviewPlacement([stale, unsafe])).toBeNull();
  expect(formatReviewPlacement([good, stale, unsafe])).toBe('行审查反馈\n\nsrc/app.ts 新行 8\n  修正边界');
  expect(formatReviewPlacement([{ ...good, comment:'x'.repeat(8000) }])).toBeNull();
});
