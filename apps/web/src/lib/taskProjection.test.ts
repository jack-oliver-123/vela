import { describe, expect, it } from 'vitest';
import {
  applyTaskEvents,
  applyTaskSummaryEvents,
  chatTaskView,
  emptyTaskProjection,
  inboxKind,
  normalizeReasonKind,
} from './taskProjection';
import type { Event, Task } from './types';

const e = (seq: number, kind: string, data: Event['data'] = {}, task = 'task'): Event =>
  ({ seq, task, kind, data });
const state = (seq: number, nextState: string, reason: string) =>
  e(seq, 'task.state_changed', { nextState, reason });
const task = (over: Partial<Task> = {}): Task =>
  ({
    id: 'task',
    state: 'NEEDS_YOU',
    slot: 1,
    terminal_open: false,
    engine: 'vela-builtin',
    ...over,
  }) as Task;

/** 同一事件流喂全量（聊天）与摘要（收件箱）两种形态。 */
function both(events: Event[]) {
  const full = applyTaskEvents(emptyTaskProjection(), 'task', events);
  const summary = applyTaskSummaryEvents('task', events);
  return { full, summary };
}

describe('task projection (issue #241)', () => {
  it('prefers the event reason code over localized display text', () => {
    const { full, summary } = both([
      e(1, 'permission.request', { reqId: 'approval' }),
      e(2, 'task.state_changed', { nextState: 'NEEDS_YOU', reason: '等待确认', reasonCode: 'awaiting-approval' }),
    ]);
    expect(inboxKind(task(), full)).toBe('approval');
    expect(inboxKind(task(), summary)).toBe('approval');
    const failed = both([e(3, 'task.state_changed', {
      nextState: 'NEEDS_YOU', reason: '检查未通过', reasonCode: 'verify-failed',
    })]);
    expect(inboxKind(task(), failed.summary)).toBe('verifyFailed');
    expect(failed.full.reasonKind).toBe(failed.summary.reasonKind);
  });

  it('keeps the approval selection stable while streaming and never mutates a prior selection', () => {
    const before = applyTaskEvents(emptyTaskProjection(), 'task', [e(1, 'permission.request', { reqId: 'a' })]);
    const streaming = applyTaskEvents(before, 'task', [e(2, 'message.delta', { chunk: '正文' })]);
    expect(streaming.approvals).toBe(before.approvals);
    const after = applyTaskEvents(streaming, 'task', [e(3, 'permission.decision', { reqId: 'a' })]);
    expect(after.approvals).toEqual([]);
    expect(before.approvals).toHaveLength(1);
  });

  it('normalizes Chinese reasons in one place; unknown copy degrades to other', () => {
    expect(normalizeReasonKind('验收失败')).toBe('verify-failed');
    expect(normalizeReasonKind('等待批准')).toBe('awaiting-approval');
    expect(normalizeReasonKind('等待审批')).toBe('other');
    expect(normalizeReasonKind('')).toBe('other');
  });

  it('chat and inbox agree on a pending approval from the same event stream', () => {
    const { full, summary } = both([
      e(1, 'permission.request', { reqId: 'req', turnId: 'turn', callId: 'call', target: 'x' }),
      state(2, 'NEEDS_YOU', '等待批准'),
    ]);
    expect(summary).toMatchObject({
      cursor: 2,
      state: 'NEEDS_YOU',
      reasonKind: 'awaiting-approval',
      requests: ['req'],
    });
    expect(full).toMatchObject({
      cursor: summary.cursor,
      state: summary.state,
      reasonKind: summary.reasonKind,
      requests: summary.requests,
    });
    expect(full.approvals.map((approval) => approval.request)).toEqual(['req']);
    expect(inboxKind(task(), summary)).toBe('approval');
    expect(inboxKind(task(), full)).toBe('approval');
    const view = chatTaskView(task(), full);
    expect(view.hasPendingApproval).toBe(true);
    expect(view.eligibleApprovals.map((approval) => approval.request)).toEqual(['req']);
    // NEEDS_YOU + 待审批在聊天里算运行中，与收件箱 approval 结论一致。
    expect(view.running).toBe(true);
  });

  it('chat and inbox agree on a failed verification from the same event stream', () => {
    const { full, summary } = both([
      state(1, 'VERIFYING', '开始验收'),
      e(2, 'verify.result', { runId: 'r', stepIndex: 0, status: 'failed' }),
      state(3, 'NEEDS_YOU', '验收失败'),
    ]);
    expect(summary.reasonKind).toBe('verify-failed');
    expect(full.reasonKind).toBe('verify-failed');
    expect(full.rows.some((row) => row.kind === 'verify' && row.status === 'failed')).toBe(true);
    expect(inboxKind(task(), summary)).toBe('verifyFailed');
    expect(inboxKind(task(), full)).toBe('verifyFailed');
    expect(chatTaskView(task(), full).running).toBe(false);
  });

  it('unknown reason copy degrades to attention instead of guessing a kind', () => {
    const { full, summary } = both([
      e(1, 'permission.request', { reqId: 'req', turnId: 'turn', callId: 'call' }),
      // 后端若改文案，未同步 normalizeReasonKind 前只降级，不误判。
      state(2, 'NEEDS_YOU', '等待审批'),
    ]);
    expect(summary.reasonKind).toBe('other');
    expect(inboxKind(task(), summary)).toBe('attention');
    expect(inboxKind(task(), full)).toBe('attention');
    // 聊天侧审批卡不受 reason 文案影响，仍可逐条处理。
    expect(chatTaskView(task(), full).eligibleApprovals).toHaveLength(1);
  });

  it('leaving NEEDS_YOU clears inbox requests but keeps chat cards until decision', () => {
    const { full, summary } = both([
      e(1, 'permission.request', { reqId: 'req', turnId: 'turn', callId: 'call' }),
      state(2, 'NEEDS_YOU', '等待批准'),
      state(3, 'WORKING', '继续运行'),
    ]);
    expect(summary.requests).toEqual([]);
    expect(full.requests).toEqual([]);
    expect(full.approvals).toHaveLength(1);
    expect(inboxKind(task({ state: 'WORKING' }), summary)).toBeNull();
    const decided = applyTaskEvents(full, 'task', [
      e(4, 'permission.decision', { reqId: 'req' }),
    ]);
    expect(decided.approvals).toEqual([]);
  });

  it('incremental batches reach the same projection as one batch', () => {
    const events = [
      e(1, 'message.delta', { role: 'user', chunk: '你好' }),
      e(2, 'permission.request', { reqId: 'a', turnId: 't', callId: 'c' }),
      e(3, 'permission.request', { reqId: 'b', turnId: 't', callId: 'c2' }),
      state(4, 'NEEDS_YOU', '等待批准'),
      e(5, 'permission.decision', { reqId: 'a' }),
    ];
    const oneShot = both(events);
    const full = applyTaskEvents(
      applyTaskEvents(emptyTaskProjection(), 'task', events.slice(0, 3)),
      'task',
      events.slice(3),
    );
    const summary = applyTaskSummaryEvents(
      'task',
      events.slice(3),
      applyTaskSummaryEvents('task', events.slice(0, 3)),
    );
    expect(full).toEqual(oneShot.full);
    expect(summary).toEqual(oneShot.summary);
    expect(summary.requests).toEqual(['b']);
    expect(inboxKind(task(), summary)).toBe('approval');
  });

  it('summary projection does not materialize chat rows', () => {
    const summary = applyTaskSummaryEvents('task', [
      e(1, 'message.delta', { role: 'agent', chunk: '长'.repeat(1000) }),
      state(2, 'NEEDS_YOU', '验收失败'),
    ]);
    expect(summary).toEqual({
      cursor: 2,
      state: 'NEEDS_YOU',
      reason: '验收失败',
      reasonKind: 'verify-failed',
      requests: [],
    });
  });

  it('chat view ignores approvals from another task or a non-builtin engine', () => {
    const full = applyTaskEvents(emptyTaskProjection(), 'task', [
      e(1, 'permission.request', { reqId: 'req', turnId: 'turn', callId: 'call' }),
      state(2, 'NEEDS_YOU', '等待批准'),
    ]);
    expect(chatTaskView(task({ id: 'other' }), full).eligibleApprovals).toEqual([]);
    expect(chatTaskView(task({ id: 'other' }), full).running).toBe(false);
    const external = chatTaskView(task({ engine: 'acp' }), full);
    expect(external.builtin).toBe(false);
    expect(external.eligibleApprovals).toEqual([]);
    // 非 builtin 仍有待审批卡，运行态判断不变。
    expect(external.hasPendingApproval).toBe(true);
    expect(external.running).toBe(true);
  });
});
