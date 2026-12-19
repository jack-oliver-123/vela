import { describe, expect, it } from 'vitest';
import { applyInboxEvents, inboxDestination, inboxKind, inboxTasks, readInboxPages, reviewBacklog } from './taskInbox';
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
    expect(resolved).toMatchObject({ cursor: 3, request: null });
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
    expect(next).toEqual({ cursor: 3, request: 'req', state: 'NEEDS_YOU', reason: '等待批准' });
    expect(inboxKind({ state: 'WORKING' }, next)).toBeNull();
  });
});

it('folds inbox event pages in order without exposing superseded approval state', async () => {
  const cursors: number[] = [];
  const pages = [
    {events: [state(1, 'NEEDS_YOU', '等待批准'), e(2, 'permission.request', {reqId:'old'})], hasMore: true},
    {events: [e(3, 'permission.decision', {reqId:'old'}), state(4, 'NEEDS_YOU', '验收失败')], hasMore: false},
  ];
  const detail = await readInboxPages('task', undefined, async (cursor) => {
    cursors.push(cursor);
    return pages.shift()!;
  }, () => false);
  expect(cursors).toEqual([0, 2]);
  expect(detail?.request).toBeNull();
  expect(inboxKind(t('task', 'NEEDS_YOU'), detail ?? undefined)).toBe('verifyFailed');
});

it('does not loop on an unchanged cursor or consume a cancelled response', async () => {
  await expect(readInboxPages('task', undefined, async () => ({events: [], hasMore: true}), () => false))
    .rejects.toThrow('未推进');
  let stopped = false;
  expect(await readInboxPages('task', undefined, async () => {
    stopped = true;
    return { events: [state(1, 'NEEDS_YOU', '验收失败')], hasMore: true };
  }, () => stopped)).toBeNull();
});
