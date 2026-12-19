import type { Event, Task } from './types';

export type InboxKind = 'approval' | 'verifyFailed' | 'attention' | 'review';
export type InboxDestination = 'conversation' | 'verify' | 'review';

export interface InboxEventState {
  cursor: number;
  state: string;
  reason: string;
  request: string | null;
}

const REVIEW_SOFT_LIMIT = 3;

export function reviewBacklog(tasks: readonly Pick<Task, 'state'>[], available: boolean): number | null {
  if (!available) return null;
  const count = tasks.filter(({ state }) => state === 'READY_FOR_REVIEW').length;
  return count > REVIEW_SOFT_LIMIT ? count : null;
}

export function inboxTasks(tasks: readonly Task[]) {
  return tasks.filter(({ state }) => state === 'NEEDS_YOU' || state === 'READY_FOR_REVIEW')
    .sort((a, b) => Number(b.state === 'NEEDS_YOU') - Number(a.state === 'NEEDS_YOU') || b.updated - a.updated);
}

export function applyInboxEvents(
  taskId: string,
  events: readonly Event[],
  previous: InboxEventState = { cursor: 0, state: '', reason: '', request: null },
): InboxEventState {
  const next = { ...previous };
  for (const event of events) {
    if (event.task !== taskId || event.seq <= next.cursor) continue;
    next.cursor = event.seq;
    const data = event.data ?? {};
    if (event.kind === 'permission.request' && typeof data.reqId === 'string') {
      next.request = data.reqId || null;
    } else if (event.kind === 'permission.decision' && data.reqId === next.request) {
      next.request = null;
    } else if (event.kind === 'task.state_changed') {
      next.state = typeof data.nextState === 'string' ? data.nextState : '';
      next.reason = typeof data.reason === 'string' ? data.reason : '';
      if (next.state !== 'NEEDS_YOU') next.request = null;
    }
  }
  return next;
}

export async function readInboxPages(
  taskId: string,
  previous: InboxEventState | undefined,
  read: (cursor: number) => Promise<{ events: Event[]; hasMore: boolean }>,
  stopped: () => boolean,
): Promise<InboxEventState | null> {
  let detail = previous;
  while (!stopped()) {
    const cursor = detail?.cursor ?? 0;
    const page = await read(cursor);
    if (stopped()) return null;
    detail = applyInboxEvents(taskId, page.events, detail);
    if (!page.hasMore) return detail;
    if (detail.cursor <= cursor) throw new Error('待办事件页未推进');
  }
  return null;
}

export function inboxKind(task: Pick<Task, 'state'>, detail?: InboxEventState): InboxKind | null {
  if (task.state === 'READY_FOR_REVIEW') return 'review';
  if (task.state !== 'NEEDS_YOU') return null;
  if (detail?.state === 'NEEDS_YOU') {
    if (detail.reason === '验收失败') return 'verifyFailed';
    if (detail.reason === '等待批准' && detail.request) return 'approval';
  }
  return 'attention';
}

export const inboxDestination: Record<InboxKind, InboxDestination> = {
  approval: 'conversation',
  attention: 'conversation',
  verifyFailed: 'verify',
  review: 'review',
};
