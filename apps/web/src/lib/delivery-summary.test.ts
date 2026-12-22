import { expect, test } from 'vitest';
import { deliverySummary } from './delivery-summary';
import type { TranscriptRow } from './types';

const id = 'a'.repeat(8);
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

test('reports the queried remote PR and CI state instead of claiming unqueried', () => {
  const summary = deliverySummary(task, '', [], {
    number: 26, state: 'open', truncated: false,
    checks: [
      { name: 'checks', state: 'success' },
      { name: 'ade-headless', state: 'failure' },
      { name: 'windows', state: 'in_progress' },
    ],
  });
  expect(summary).toContain('远端 PR / CI：#26 开放，CI 通过 1 项、失败 1 项、其他 1 项');
  expect(summary).not.toContain('未查询');
});

test('does not invent branch, remote verification or a passing result without evidence', () => {
  const result = deliverySummary({ id: 'C:/private', branch: 'token-in-branch', managed: false }, '', []);
  expect(result).toContain('请手动填写');
  expect(result).toContain('0 个文件');
  expect(result).toContain('暂无步骤记录');
  expect(result).not.toMatch(/private|token-in-branch/);
});

test('counts timeout and cancelled separately instead of hiding them in other', () => {
  const summary = deliverySummary(task, '', [
    step('new', 'passed'), step('new', 'timeout'), step('new', 'cancelled'),
  ]);
  expect(summary).toContain('通过 1 项、失败 0 项、进行中 0 项、跳过 0 项、超时 1 项、已取消 1 项、其他 0 项');
});
