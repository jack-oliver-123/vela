import { taskState } from './taskState';
import type { Event, Task } from './types';

export type InboxKind = 'approval' | 'verifyFailed' | 'attention' | 'review';
export type InboxDestination = 'conversation' | 'verify' | 'review';

export interface InboxEventState {
  cursor: number;
  state: string;
  reason: string;
  /** 待审批 reqId 队列（到达顺序）；同任务可多条（issue #156）。 */
  requests: string[];
}

const REVIEW_SOFT_LIMIT = 3;

export function reviewBacklog(tasks: readonly Pick<Task, 'state'>[], available: boolean): number | null {
  if (!available) return null;
  const count = tasks.filter(({ state }) => taskState(state).canReview).length;
  return count > REVIEW_SOFT_LIMIT ? count : null;
}

export function inboxTasks(tasks: readonly Task[]) {
  return tasks.filter(task => inboxKind(task) !== null)
    .sort((a, b) => Number(taskState(b.state).needsYou) - Number(taskState(a.state).needsYou) || b.updated - a.updated);
}

export function applyInboxEvents(
  taskId: string,
  events: readonly Event[],
  previous: InboxEventState = { cursor: 0, state: '', reason: '', requests: [] },
): InboxEventState {
  const next = { ...previous, requests: [...previous.requests] };
  for (const event of events) {
    if (event.task !== taskId || event.seq <= next.cursor) continue;
    next.cursor = event.seq;
    const data = event.data ?? {};
    if (event.kind === 'permission.request' && typeof data.reqId === 'string') {
      if (data.reqId && !next.requests.includes(data.reqId)) next.requests.push(data.reqId);
    } else if (event.kind === 'permission.decision') {
      next.requests = next.requests.filter((request) => request !== data.reqId);
    } else if (event.kind === 'task.state_changed') {
      next.state = typeof data.nextState === 'string' ? data.nextState : '';
      next.reason = typeof data.reason === 'string' ? data.reason : '';
      if (!taskState(next.state).needsYou) next.requests = [];
    }
  }
  return next;
}

export function inboxKind(task: Pick<Task, 'state'>, detail?: InboxEventState): InboxKind | null {
  const meta = taskState(task.state);
  if (meta.canReview) return 'review';
  if (!meta.needsYou) return null;
  if (detail && taskState(detail.state).needsYou) {
    if (detail.reason === '验收失败') return 'verifyFailed';
    if (detail.reason === '等待批准' && detail.requests.length > 0) return 'approval';
  }
  return 'attention';
}

export const inboxDestination: Record<InboxKind, InboxDestination> = {
  approval: 'conversation',
  attention: 'conversation',
  verifyFailed: 'verify',
  review: 'review',
};

export type InboxDetail = InboxEventState | 'unavailable';
export type InboxDetails = ReadonlyMap<string, InboxDetail>;

/**
 * 收件箱详情增量加载（issue #125）。
 *
 * 旧实现把 refreshTick 当 revision：每次快照刷新都整体失效详情，
 * 徽章从待审批/验收失败降为需要处理，点击目的地随之变化；且快照
 * 等全部任务读完才发布，单个慢任务阻塞全部详情；某任务读取失败
 * 还会丢弃其旧缓存，下轮 cursor 回 0 全量重读。
 *
 * 这里按任务增量更新：刷新期间继续展示已确认的旧详情，某个任务
 * 读完立即逐个发布，不等其他任务；读取失败保留旧详情与 cursor，
 * 下轮只读增量（从未成功读过的任务才标记 unavailable 并在下轮
 * 重试）。刷新撞上在飞读取时不重启、不重复并发，只合并为读完后
 * 的一次增量重读。scope（环境）变化才清空缓存，在飞的旧 scope
 * 结果一律丢弃。
 */
export class InboxDetailLoader {
  private scope: string | null = null;
  private generation = 0;
  private details = new Map<string, InboxDetail>();
  private queue: string[] = [];
  private queued = new Set<string>();
  private inFlight = new Set<string>();
  private dirty = new Set<string>();

  constructor(
    private readonly fetchEvents: (taskId: string, cursor: number) => Promise<readonly Event[]>,
    private readonly onPublish: (scope: string, details: InboxDetails) => void,
    private readonly concurrency = 3,
  ) {}

  /** 当前 scope 的详情快照；scope 不匹配（环境已切换）返回 null。 */
  snapshot(scope: string): InboxDetails | null {
    return this.scope === scope ? new Map(this.details) : null;
  }

  /**
   * 请求刷新这些任务的详情。已在飞的任务只标记为待重读（多次
   * 刷新合并为一次），已排队的任务不重复排队；其余任务按
   * concurrency 上限逐个读取并逐个发布。
   */
  refresh(scope: string, taskIds: readonly string[]): void {
    if (scope !== this.scope) {
      this.scope = scope;
      this.generation += 1;
      this.details = new Map();
      this.queue = [];
      this.queued.clear();
      this.inFlight.clear();
      this.dirty.clear();
      this.publish();
    }
    for (const taskId of taskIds) {
      if (this.inFlight.has(taskId)) this.dirty.add(taskId);
      else if (!this.queued.has(taskId)) {
        this.queued.add(taskId);
        this.queue.push(taskId);
      }
    }
    this.pump();
  }

  private publish(): void {
    if (this.scope !== null) this.onPublish(this.scope, new Map(this.details));
  }

  private pump(): void {
    while (this.inFlight.size < this.concurrency && this.queue.length > 0) {
      const taskId = this.queue.shift()!;
      this.queued.delete(taskId);
      this.inFlight.add(taskId);
      void this.load(taskId, this.generation);
    }
  }

  private async load(taskId: string, generation: number): Promise<void> {
    const cached = this.details.get(taskId);
    const previous = cached && cached !== 'unavailable' ? cached : undefined;
    try {
      const events = await this.fetchEvents(taskId, previous?.cursor ?? 0);
      if (generation !== this.generation) return;
      this.details.set(taskId, applyInboxEvents(taskId, events, previous));
      this.publish();
    } catch {
      if (generation !== this.generation) return;
      // 失败保留已确认的旧详情与 cursor；从未读成功过才降级标记。
      if (!previous) {
        this.details.set(taskId, 'unavailable');
        this.publish();
      }
    } finally {
      if (generation === this.generation) {
        this.inFlight.delete(taskId);
        if (this.dirty.delete(taskId) && !this.queued.has(taskId)) {
          this.queued.add(taskId);
          this.queue.push(taskId);
        }
        this.pump();
      }
    }
  }
}
