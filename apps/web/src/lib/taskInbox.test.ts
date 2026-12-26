import { describe, expect, it } from 'vitest';
import {
  applyInboxEvents, inboxDestination, inboxKind, inboxTasks, InboxDetailLoader, reviewBacklog,
  type InboxDetails,
} from './taskInbox';
import type { Event, Task } from './types';

const t = (id: string, state: string, updated = 0) => ({ id, state, updated }) as Task;
const e = (seq: number, kind: string, data: Event['data'], task = 'task'): Event =>
  ({ seq, task, kind, data });
const state = (seq: number, nextState: string, reason: string) =>
  e(seq, 'task.state_changed', { nextState, reason });

describe('task inbox', () => {
  it('gently flags a known review backlog strictly above three, not approval or other states', () => {
    const review = Array.from({ length: 4 }, (_, i) => t(`review-${i}`, 'READY_FOR_REVIEW'));
    const other = [t('verify', 'VERIFYING'), t('attention', 'NEEDS_YOU'), t('sleep', 'SLEEPING_DONE')];
    expect(reviewBacklog([...review.slice(0, 3), ...other], true)).toBeNull();
    expect(reviewBacklog([...review, ...other], true)).toBe(4);
    expect(reviewBacklog([...review, ...other], false)).toBeNull();
  });

  it('surfaces only current action states, with attention ahead of review and newest first', () => {
    const tasks = [
      t('review', 'READY_FOR_REVIEW', 20),
      t('verify', 'VERIFYING', 40),
      t('older', 'NEEDS_YOU', 10),
      t('newer', 'NEEDS_YOU', 30),
      t('work', 'WORKING', 45),
      t('done', 'SLEEPING_DONE', 50),
    ];
    expect(inboxTasks(tasks).map(({ id }) => id)).toEqual(['newer', 'older', 'review']);
    expect(inboxDestination[inboxKind(tasks[0])!]).toBe('review');
  });

  it('uses an actual pending permission event, never task state alone', () => {
    const task = t('task', 'NEEDS_YOU');
    const approval = applyInboxEvents('task', [
      e(1, 'permission.request', { reqId: 'req' }),
      state(2, 'NEEDS_YOU', '等待批准'),
    ]);
    expect(inboxKind(task, approval)).toBe('approval');
    expect(inboxDestination.approval).toBe('conversation');
    expect(inboxKind(task)).toBe('attention');
    const resolved = applyInboxEvents('task', [e(3, 'permission.decision', { reqId: 'req' })], approval);
    expect(resolved).toMatchObject({ cursor: 3, requests: [] });
    expect(inboxKind(task, resolved)).toBe('attention');
  });

  it('keeps the approval badge until every pending request is decided (issue #156)', () => {
    const task = t('task', 'NEEDS_YOU');
    const queued = applyInboxEvents('task', [
      e(1, 'permission.request', { reqId: 'first' }),
      e(2, 'permission.request', { reqId: 'second' }),
      e(3, 'permission.request', { reqId: 'first' }),
      state(4, 'NEEDS_YOU', '等待批准'),
    ]);
    expect(queued.requests).toEqual(['first', 'second']);
    const afterSecond = applyInboxEvents('task', [
      e(5, 'permission.decision', { reqId: 'second' }),
    ], queued);
    expect(afterSecond.requests).toEqual(['first']);
    expect(inboxKind(task, afterSecond)).toBe('approval');
    const resolved = applyInboxEvents('task', [
      e(6, 'permission.decision', { reqId: 'first' }),
    ], afterSecond);
    expect(resolved.requests).toEqual([]);
    expect(inboxKind(task, resolved)).toBe('attention');
  });

  it('routes an explicitly failed current verification to Verify, not a historical failed step', () => {
    const task = t('task', 'NEEDS_YOU');
    const events = applyInboxEvents('task', [
      state(1, 'VERIFYING', '开始验收'),
      e(2, 'verify.result', { status: 'failed' }),
      state(3, 'NEEDS_YOU', '验收失败'),
    ]);
    expect(inboxKind(task, events)).toBe('verifyFailed');
    expect(inboxDestination.verifyFailed).toBe('verify');
    expect(inboxKind(task, applyInboxEvents('task', [state(4, 'VERIFYING', '重新验收')], events))).toBe('attention');
  });

  it('isolates tasks and ignores repeated event pages; unmatched permission decisions do not clear', () => {
    const previous = applyInboxEvents('task', [
      e(1, 'permission.request', { reqId: 'req' }),
      state(2, 'NEEDS_YOU', '等待批准'),
    ]);
    const next = applyInboxEvents('task', [
      state(2, 'WORKING', '旧游标'),
      e(3, 'permission.decision', { reqId: 'unrelated' }),
      e(4, 'task.state_changed', { nextState: 'READY_FOR_REVIEW' }, 'other'),
    ], previous);
    expect(next).toEqual({ cursor: 3, requests: ['req'], state: 'NEEDS_YOU', reason: '等待批准', reasonKind: 'awaiting-approval' });
    expect(inboxKind({ state: 'WORKING' }, next)).toBeNull();
  });
});

describe('inbox detail loader (issue #125)', () => {
  type Call = {
    taskId: string;
    cursor: number;
    resolve: (events: Event[]) => void;
    reject: (cause: unknown) => void;
  };
  const tick = () => new Promise((resolve) => setTimeout(resolve, 0));
  const setup = (concurrency?: number) => {
    const calls: Call[] = [];
    const published: InboxDetails[] = [];
    const loader = new InboxDetailLoader(
      (taskId, cursor) => new Promise<Event[]>((resolve, reject) => {
        calls.push({ taskId, cursor, resolve, reject });
      }),
      (_scope, details) => published.push(details),
      concurrency,
    );
    return { calls, published, loader };
  };
  const failedVerify = (taskId: string) => [state(3, 'NEEDS_YOU', '验收失败')].map(
    (event) => ({ ...event, task: taskId }),
  );

  it('publishes each task as it completes; a slow task does not block others', async () => {
    const { calls, published, loader } = setup();
    loader.refresh('env', ['slow', 'fast']);
    expect(calls.map(({ taskId }) => taskId)).toEqual(['slow', 'fast']);
    calls[1].resolve(failedVerify('fast'));
    await tick();
    const latest = published.at(-1)!;
    expect(latest.has('slow')).toBe(false);
    const fast = latest.get('fast');
    expect(inboxKind(t('fast', 'NEEDS_YOU'), fast === 'unavailable' ? undefined : fast)).toBe('verifyFailed');
    calls[0].resolve([]);
    await tick();
    expect(published.at(-1)!.has('slow')).toBe(true);
  });

  it('keeps confirmed details during refresh and coalesces refreshes during flight', async () => {
    const { calls, loader } = setup();
    loader.refresh('env', ['task']);
    calls[0].resolve(failedVerify('task'));
    await tick();
    // 快照刷新（revision 变化）触发重读时，旧详情不失效：徽章与目的地不变。
    loader.refresh('env', ['task']);
    loader.refresh('env', ['task']);
    loader.refresh('env', ['task']);
    expect(calls).toHaveLength(2);
    expect(calls[1].cursor).toBe(3);
    const during = loader.snapshot('env')!.get('task');
    expect(inboxKind(t('task', 'NEEDS_YOU'), during === 'unavailable' ? undefined : during)).toBe('verifyFailed');
    expect(inboxDestination.verifyFailed).toBe('verify');
    // 在飞期间的多次刷新只合并为读完后的一次增量重读，不重启、不并发重复。
    calls[1].resolve([]);
    await tick();
    expect(calls).toHaveLength(3);
    expect(calls[2].cursor).toBe(3);
    calls[2].resolve([]);
    await tick();
    expect(calls).toHaveLength(3);
  });

  it('retains the old detail and cursor when a refresh read fails', async () => {
    const { calls, loader } = setup();
    loader.refresh('env', ['task']);
    calls[0].resolve(failedVerify('task'));
    await tick();
    loader.refresh('env', ['task']);
    calls[1].reject(new Error('boom'));
    await tick();
    const retained = loader.snapshot('env')!.get('task');
    expect(retained).toMatchObject({ cursor: 3, reason: '验收失败' });
    expect(inboxKind(t('task', 'NEEDS_YOU'), retained === 'unavailable' ? undefined : retained)).toBe('verifyFailed');
    // 下轮从旧 cursor 增量重读，而不是回 0 全量重读。
    loader.refresh('env', ['task']);
    expect(calls.at(-1)).toMatchObject({ taskId: 'task', cursor: 3 });
    calls.at(-1)!.resolve([]);
    await tick();
  });

  it('marks never-loaded tasks unavailable and retries them on the next refresh', async () => {
    const { calls, loader } = setup();
    loader.refresh('env', ['task']);
    calls[0].reject(new Error('boom'));
    await tick();
    expect(loader.snapshot('env')!.get('task')).toBe('unavailable');
    loader.refresh('env', ['task']);
    expect(calls.at(-1)).toMatchObject({ taskId: 'task', cursor: 0 });
    calls.at(-1)!.resolve(failedVerify('task'));
    await tick();
    expect(loader.snapshot('env')!.get('task')).toMatchObject({ cursor: 3, reason: '验收失败' });
  });

  it('discards cache and in-flight results when the scope changes', async () => {
    const { calls, loader } = setup();
    loader.refresh('env-a', ['task']);
    calls[0].resolve(failedVerify('task'));
    await tick();
    loader.refresh('env-a', ['task']);
    // 环境切换：旧 scope 在飞结果不得写入新 scope，cursor 从 0 重读。
    loader.refresh('env-b', ['task']);
    expect(loader.snapshot('env-a')).toBeNull();
    expect(loader.snapshot('env-b')!.has('task')).toBe(false);
    expect(calls.at(-1)).toMatchObject({ taskId: 'task', cursor: 0 });
    calls[1].resolve([state(9, 'NEEDS_YOU', '等待批准')]);
    await tick();
    expect(loader.snapshot('env-b')!.has('task')).toBe(false);
    calls.at(-1)!.resolve(failedVerify('task'));
    await tick();
    expect(loader.snapshot('env-b')!.get('task')).toMatchObject({ cursor: 3, reason: '验收失败' });
  });

  it('caps concurrent reads and drains the queue', async () => {
    const { calls, loader } = setup(2);
    loader.refresh('env', ['a', 'b', 'c']);
    expect(calls.map(({ taskId }) => taskId)).toEqual(['a', 'b']);
    calls[0].resolve([]);
    await tick();
    expect(calls.map(({ taskId }) => taskId)).toEqual(['a', 'b', 'c']);
    calls[1].resolve([]);
    calls[2].resolve([]);
    await tick();
    expect(loader.snapshot('env')!.size).toBe(3);
  });
});
