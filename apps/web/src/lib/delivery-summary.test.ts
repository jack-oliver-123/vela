import { expect, test } from 'vitest';
import { deliverySummary } from './delivery-summary';
import type { TranscriptRow } from './types';

const id = 'a'.repeat(32);
const task = { id, branch: `vela/task-${id}`, managed: true };
const step = (run: string, status: string): Extract<TranscriptRow, { kind: 'verify' }> => ({
  kind: 'verify', run, status, key: `${run}:${status}`, step: 0, name: 'private-step',
  tier: 'full', duration: 0, exit: null, hook: false, optional: false,
  log: 'TOP_SECRET_TOKEN', files: ['C:/Users/alice/test.log'],
});

test('summarizes the actual Git headers and latest local evidence without leaking details', () => {
  const summary = deliverySummary(task,
    'diff --git a/main.ts b/main.ts\n+TOP_SECRET_TOKEN\ndiff --git a/other b/other\n',
    [step('old', 'passed'), step('new', 'failed'), step('new', 'running')]);
  expect(summary).toContain(task.branch);
  expect(summary).toContain('2 个文件');
  expect(summary).toContain('通过 0 项、失败 1 项、进行中 1 项');
  expect(summary).toContain('远端 PR / CI：未查询');
  expect(summary).not.toMatch(/SECRET|test\.log|private-step|main\.ts/);
});

test('does not invent branch, remote verification or a passing result without evidence', () => {
  const result = deliverySummary({ id: 'C:/private', branch: 'token-in-branch', managed: false }, '', []);
  expect(result).toContain('请手动填写');
  expect(result).toContain('0 个文件');
  expect(result).toContain('暂无步骤记录');
  expect(result).not.toMatch(/private|token-in-branch/);
});
