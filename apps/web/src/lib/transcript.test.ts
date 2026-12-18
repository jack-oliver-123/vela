import { describe, expect, it } from 'vitest';
import { applyEvents, emptyTranscript, parseDiff } from './transcript';
import type { Event } from './types';

function event(seq: number, kind: string, data: Record<string, unknown> = {}): Event {
  return { seq, task: 't1', kind, data };
}

describe('applyEvents', () => {
  it('merges agent deltas and keeps user messages separate', () => {
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'message.delta', { role: 'user', chunk: '你好' }),
      event(2, 'message.delta', { role: 'agent', chunk: '你' }),
      event(3, 'message.delta', { role: 'agent', chunk: '好' }),
    ]);
    expect(state.cursor).toBe(3);
    expect(state.rows).toEqual([
      { kind: 'user', text: '你好' },
      { kind: 'agent', text: '你好' },
    ]);
  });

  it('ignores replayed events at or below the cursor', () => {
    const first = applyEvents(emptyTranscript(), 't1', [
      event(1, 'message.delta', { role: 'user', chunk: '一次' }),
    ]);
    const second = applyEvents(first, 't1', [
      event(1, 'message.delta', { role: 'user', chunk: '一次' }),
      event(2, 'message.delta', { role: 'agent', chunk: '收到' }),
    ]);
    expect(second.cursor).toBe(2);
    expect(second.rows).toHaveLength(2);
  });

  it('tracks approval requests and decisions', () => {
    const pending = applyEvents(emptyTranscript(), 't1', [
      event(1, 'permission.request', {
        reqId: 'req-1',
        ruleName: 'write_file',
        target: 'a.txt',
        reason: '写入需要批准',
        allowSessionOption: true,
      }),
    ]);
    expect(pending.approval).toMatchObject({
      request: 'req-1',
      rule: 'write_file',
      session: true,
    });
    const decided = applyEvents(pending, 't1', [
      event(2, 'permission.decision', { reqId: 'req-1', decision: 'allow_once' }),
    ]);
    expect(decided.approval).toBeNull();
  });

  it('updates tool call status and verify rows in place', () => {
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'tool.call', { callId: 'c1', summaryLabel: 'read_file' }),
      event(2, 'tool.result', { callId: 'c1', status: 'completed', durationMs: 12 }),
      event(3, 'verify.result', {
        runId: 'r1',
        stepIndex: 0,
        stepName: '测试',
        tier: 'fast',
        status: 'running',
        artifactPaths: [],
      }),
      event(4, 'verify.result', {
        runId: 'r1',
        stepIndex: 0,
        stepName: '测试',
        tier: 'fast',
        status: 'passed',
        durationMs: 50,
        artifactPaths: ['report.txt'],
      }),
    ]);
    expect(state.rows[0]).toMatchObject({ kind: 'tool', status: 'completed · 12ms' });
    expect(state.rows[1]).toMatchObject({
      kind: 'verify',
      status: 'passed',
      files: ['report.txt'],
    });
    expect(state.rows).toHaveLength(2);
  });

  it('removes pending queued instructions once acknowledged', () => {
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'prompt.queued', { queueId: 'q1', text: '稍后继续' }),
      event(2, 'prompt.steered', { steerId: 'q1', text: '稍后继续' }),
    ]);
    expect(state.rows).toEqual([{ kind: 'user', text: '本轮插话 · 稍后继续' }]);
  });
});

describe('parseDiff', () => {
  it('tracks added and removed line numbers', () => {
    const lines = parseDiff(
      ['diff --git a/a.txt b/a.txt', '@@ -1,2 +1,2 @@', '-old', '+new', ' same'].join('\n'),
    );
    expect(lines[2]).toMatchObject({ kind: '-', old: 1, new: null });
    expect(lines[3]).toMatchObject({ kind: '+', old: null, new: 1 });
    expect(lines[4]).toMatchObject({ kind: ' ', old: 2, new: 2 });
  });
});

describe('task and approval isolation', () => {
  const pending = applyEvents(emptyTranscript(), 't1', [
    event(80, 'message.delta', { role: 'user', chunk: '旧消息' }),
    event(81, 'permission.request', { reqId: 'r1', target: 'mcp:prompt_send:t1' }),
  ]);

  it('starts a fresh cursor even when a refresh interrupts the first fetch', () => {
    const next = applyEvents(pending, 't2', [
      { ...event(1, 'message.delta', { role: 'agent', chunk: '新回复' }), task: 't2' },
      event(82, 'permission.request', { reqId: 'late' }),
    ]);
    expect(next.cursor).toBe(1);
    expect(next.approval).toBeNull();
    expect(next.rows).toEqual([{ kind: 'agent', text: '新回复' }]);
    expect(applyEvents(pending, 't2', []).cursor).toBe(0);
  });

  it('dismisses only the matching request on denial', () => {
    const stale = applyEvents(pending, 't1', [
      event(82, 'permission.decision', { reqId: 'old', decision: 'deny' }),
    ]);
    expect(stale.approval?.request).toBe('r1');
    expect(applyEvents(stale, 't1', [
      event(83, 'permission.decision', { reqId: 'r1', decision: 'deny' }),
    ]).approval).toBeNull();
  });
});
