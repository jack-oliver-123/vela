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
    expect(pending.approval).not.toHaveProperty('turnId');
    expect(pending.approval).not.toHaveProperty('callId');
    const decided = applyEvents(pending, 't1', [
      event(2, 'permission.decision', { reqId: 'req-1', decision: 'allow_once' }),
    ]);
    expect(decided.approval).toBeNull();
  });

  it('takes nonblank identifiers only from the current approval request', () => {
    const ids = { turnId: 'turn', callId: 'call' };
    const pending = applyEvents(emptyTranscript(), 't1', [
      event(1, 'permission.request', { reqId: 'kernel-call', ...ids }),
      event(2, 'permission.decision', { reqId: 'other', turnId: 'other', callId: 'other' }),
    ]);
    expect(pending.approval).toMatchObject(ids);
    const next = applyEvents(pending, 't1', [
      event(3, 'permission.request', { reqId: 'legacy', turnId: ' \n', callId: 5 }),
      event(4, 'message.delta', { ...ids, role: 'user', chunk: '允许这一次' }),
    ]);
    expect(next.approval).not.toHaveProperty('turnId');
    expect(next.approval).not.toHaveProperty('callId');
  });

  it('replays only the interrupt explanation and never tool output or the decision as a message', () => {
    const reason = '审批拒绝：rule-1010 · 禁止建任务';
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'tool.call', { callId: 'ok', summaryLabel: 'vela_task' }),
      event(2, 'tool.result', { callId: 'ok', status: 'completed', outputPreview: 'secret' }),
      event(3, 'tool.call', { callId: 'no', summaryLabel: 'vela_create' }),
      event(4, 'permission.request', { reqId: 'kernel-no', turnId: 'turn', callId: 'no' }),
      event(5, 'permission.decision', { reqId: 'kernel-no', decision: 'deny', rule: 'rule-1010', reason: '禁止建任务' }),
      event(6, 'tool.result', { callId: 'no', status: 'failed', outputPreview: reason }),
      event(7, 'kernel.interrupt', { kind: 'model_error', reason }),
      event(8, 'message.delta', { role: 'system', chunk: reason }),
    ]);
    expect(state.approval).toBeNull();
    expect(state.rows).toEqual([
      { kind: 'tool', call: 'ok', label: 'vela_task', status: 'completed · 0ms' },
      { kind: 'tool', call: 'no', label: 'vela_create', status: 'failed · 0ms' },
      { kind: 'system', text: `模型中断：${reason}` },
    ]);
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

  it('settles a queued prompt only once through real handoff and queued user receipt', () => {
    const instruction = { queueId: 'q1', text: '稍后继续' };
    const queued = applyEvents(emptyTranscript(), 't1', [event(1, 'prompt.queued', instruction)]);
    expect(queued.rows).toEqual([{ kind: 'pending', id: 'q1', label: '已排队 · 稍后继续' }]);
    const handoff = applyEvents(queued, 't1', [
      { ...event(30, 'prompt.dispatching', instruction), task: 'other' },
      event(2, 'prompt.dispatching', instruction),
    ]);
    expect(handoff.cursor).toBe(2);
    expect(handoff.rows).toEqual([{ kind: 'pending', id: 'q1', label: '交接中 · 稍后继续' }]);
    const receipt = event(3, 'message.delta', {
      role: 'user', chunk: instruction.text, turnId: instruction.queueId,
      queueId: instruction.queueId, queued: true,
    });
    const delivered = applyEvents(handoff, 't1', [receipt, receipt, event(2, 'prompt.dispatching', instruction)]);
    expect(delivered.cursor).toBe(3);
    expect(delivered.rows).toEqual([{ kind: 'user', text: '稍后继续' }]);
  });

  it('settles uncertain handoff and distinguishes cancelled queued messages without a user receipt', () => {
    const unknown = { queueId: 'q1', text: '已交接的追问' };
    const second = { queueId: 'q2', text: '追问第二条' };
    const third = { queueId: 'q3', text: '追问第三条' };
    const reason = '进程中断';
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'prompt.queued', unknown),
      event(2, 'prompt.queued', second),
      event(3, 'prompt.queued', third),
      event(4, 'prompt.dispatching', unknown),
      event(5, 'prompt.delivery_unknown', { ...unknown, reason }),
      event(6, 'prompt.cancelled', { ...second, reason }),
      event(7, 'prompt.cancelled', { ...third, reason }),
      event(8, 'prompt.cancelled', { queueId: 'old', reason }),
    ]);
    expect(state.rows).toEqual([
      { kind: 'system', text: '无法确认追问是否送达，未自动重发：已交接的追问 · 进程中断' },
      { kind: 'system', text: '排队消息未发送：追问第二条 · 进程中断' },
      { kind: 'system', text: '排队消息未发送：追问第三条 · 进程中断' },
      { kind: 'system', text: '排队消息未发送：进程中断' },
    ]);
  });

  it('keeps steering acknowledged separately from the queue protocol', () => {
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'prompt.queued', { queueId: 'q1', text: '稍后继续' }),
      event(2, 'prompt.steer_requested', { steerId: 's1', text: '先看这里' }),
      event(3, 'prompt.steered', { steerId: 's1', text: '先看这里' }),
    ]);
    expect(state.rows).toEqual([
      { kind: 'pending', id: 'q1', label: '已排队 · 稍后继续' },
      { kind: 'user', text: '本轮插话 · 先看这里' },
    ]);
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

it('keeps approval content metadata from the request event', () => {
  const state = applyEvents(emptyTranscript(), 't1', [
    event(1, 'permission.request', {
      reqId: 'r1',
      target: 'kernel:write_file:AGENTS.md',
      allowSessionOption: false,
      detail: { kind: 'write_file', bytes: 8, sha256: 'abc', sensitive: true, previewTruncated: false },
    }),
  ]);
  expect(state.approval?.session).toBe(false);
  expect(state.approval?.detail).toEqual({
    kind: 'write_file', bytes: 8, sha256: 'abc', sensitive: true, previewTruncated: false,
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
