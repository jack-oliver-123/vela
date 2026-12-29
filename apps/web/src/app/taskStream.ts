import { applyMemoryCandidate, applyTaskEvents, emptyTaskProjection } from '../lib/taskProjection';
import type { Event, TranscriptRow } from '../lib/types';

const PAGE_SIZE = 1000;

export class TaskStream {
  private state = emptyTaskProjection();
  private listeners = new Set<() => void>();
  private memoryTurns: string[] = [];
  private review = { diffSeq: -1, diffUrgentSeq: -1, rows: [] as TranscriptRow[] };
  private generation = 0;
  private loading = false;
  private replacedInitial = false;
  private dirty = false;
  private loadedOnce = false;
  private retry: ReturnType<typeof setTimeout> | undefined;
  private delay = 300;

  constructor(
    private readonly task: string | null,
    private readonly fetchPage: (task: string, cursor: number, limit: number) => Promise<Event[]>,
  ) {}

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  snapshot = () => this.state;
  loaded = () => this.loadedOnce;
  approvals = () => this.loadedOnce ? this.state.approvals : null;
  candidates = () => this.loadedOnce ? this.memoryTurns : null;
  reviewSnapshot = () => this.review;

  private publish() {
    for (const listener of this.listeners) listener();
  }

  updateMemory(turnId: string, text: string | null) {
    if (!this.task) return;
    const next = applyMemoryCandidate(this.state, this.task, turnId, text);
    if (next === this.state) return;
    this.state = next;
    this.publish();
  }

  stop() {
    this.generation++;
    this.loading = this.dirty = false;
    this.replacedInitial = false;
    this.loadedOnce = false;
    clearTimeout(this.retry);
  }

  async refresh(report: (message: string) => void) {
    if (!this.task) return;
    if (this.loading) {
      if (this.state.task || this.replacedInitial) {
        this.dirty = true;
        return;
      }
      this.replacedInitial = true;
      this.generation++;
    }
    const generation = this.generation;
    this.loading = true;
    clearTimeout(this.retry);
    try {
      for (;;) {
        this.dirty = false;
        const events = await this.fetchPage(this.task, this.state.cursor, PAGE_SIZE);
        if (generation !== this.generation) return;
        const next = applyTaskEvents(this.state, this.task, events);
        if (events.length && next.cursor <= this.state.cursor) throw new Error('会话历史游标没有前进');
        if (next.diffSeq !== this.review.diffSeq) {
          this.review = {
            diffSeq: next.diffSeq, diffUrgentSeq: next.diffUrgentSeq,
            rows: next.rows.filter(row => row.kind === 'verify'),
          };
        }
        if (events.some(event => event.kind.startsWith('memory.'))) {
          this.memoryTurns = next.rows.flatMap(row => row.kind === 'memory' ? [row.turnId] : []);
        }
        const more = events.length === PAGE_SIZE || this.dirty;
        const changed = next !== this.state || !this.loadedOnce;
        this.state = next;
        if (!more) this.loadedOnce = true;
        if (changed || more) this.publish();
        if (!more) break;
      }
      this.delay = 300;
      report('');
    } catch (cause) {
      if (generation !== this.generation) return;
      report(`会话历史读取失败，正在重试。${String(cause)}`);
      this.retry = setTimeout(() => void this.refresh(report), this.delay);
      this.delay = Math.min(this.delay * 2, 10_000);
    } finally {
      if (generation === this.generation) this.loading = false;
    }
  }
}
