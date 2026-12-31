import type { Event, Task } from './types';

const MAX_TASKS = 12;
export const EVENT_WINDOW = 1000;
const REFRESH_INTERVAL = 2000;
const CONCURRENCY = 3;

export function overviewTaskIds(tasks: Task[], selectedTaskId: string | null) {
  const recent = [...tasks].sort((a, b) => b.updated - a.updated).slice(0, MAX_TASKS);
  const ids = recent.map(task => task.id);
  if (selectedTaskId && !ids.includes(selectedTaskId) && tasks.some(task => task.id === selectedTaskId)) {
    ids[ids.length - 1] = selectedTaskId;
  }
  return ids;
}

export interface OverviewSample {
  eventsByTask: Record<string, Event[]>;
  truncated: number;
  failed: number;
}

// One loader per environment generation. Revisions received during a read share
// one trailing refresh, even if the set of recently active tasks changes.
export class ObservabilityLoader {
  private cache = new Map<string, { events: Event[]; truncated: boolean }>();
  private pending: string[] | null = null;
  private timer?: ReturnType<typeof setTimeout>;
  private nextRead = 0;
  private loading = false;
  private stopped = false;

  constructor(
    private readonly readTail: (id: string, cursor: number, limit: number) => Promise<Event[]>,
    private readonly publish: (sample: OverviewSample) => void,
  ) {}

  refresh(ids: string[]) {
    this.stopped = false;
    this.pending = ids;
    if (this.loading || this.timer !== undefined) return;
    const wait = this.nextRead === 0 ? 0 : Math.max(0, this.nextRead - Date.now());
    this.timer = setTimeout(() => void this.load(), wait);
  }

  stop() {
    this.stopped = true;
    this.pending = null;
    clearTimeout(this.timer);
    this.timer = undefined;
    this.nextRead = 0;
  }

  private async load() {
    this.timer = undefined;
    const ids = this.pending;
    if (!ids) return;
    this.pending = null;
    this.loading = true;
    this.nextRead = Date.now() + REFRESH_INTERVAL;
    const sample: OverviewSample = { eventsByTask: {}, truncated: 0, failed: 0 };
    for (const id of this.cache.keys()) {
      if (!ids.includes(id)) this.cache.delete(id);
    }
    const queue = [...ids];
    const worker = async () => {
      while (!this.stopped && queue.length) {
        const id = queue.shift()!;
        const previous = this.cache.get(id);
        const cursor = previous?.events.at(-1)?.seq ?? 0;
        try {
          // One extra row distinguishes a full window from a truncated one.
          const page = await this.readTail(id, cursor, EVENT_WINDOW + 1);
          if (this.stopped) return;
          const rows = previous ? previous.events.concat(page) : page;
          const truncated = previous?.truncated || rows.length > EVENT_WINDOW;
          const events = truncated ? rows.slice(-EVENT_WINDOW) : rows;
          this.cache.set(id, { events, truncated });
          sample.eventsByTask[id] = events;
          if (truncated) sample.truncated++;
        } catch {
          // Exclude failed reads from totals, but keep the last cursor for retry.
          sample.failed++;
        }
      }
    };
    await Promise.all(Array.from({ length: CONCURRENCY }, worker));
    this.loading = false;
    if (this.stopped) return;
    this.publish(sample);
    if (this.pending) this.refresh(this.pending);
  }
}
