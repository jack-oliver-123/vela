import { describe, expect, it } from 'vitest';
import { EVENT_WINDOW, ObservabilityLoader, overviewTaskIds } from './observabilityLoader';
import type { Event, Task } from './types';

function task(id: string, updated: number): Task {
  return {
    id,
    repo: 'r1',
    title: id,
    state: 'WORKING',
    path: '',
    branch: 'main',
    base: 'main',
    slot: 0,
    ports: {},
    managed: true,
    engine: 'vela-builtin',
    updated,
    accepting_prompts: true,
    terminal_open: false,
  };
}

function event(seq: number, kind = 'kernel.usage'): Event {
  return { seq, task: 't1', kind, data: { input: seq } };
}

interface Sample {
  events: Record<string, Event[]>;
  truncated: number;
  failed: number;
}

// The loader throttles refreshes through setTimeout; collect each publish
// directly instead of guessing how long a timer will take.
function harness(readTail: (id: string, cursor: number, limit: number) => Promise<Event[]>) {
  const samples: Sample[] = [];
  const waiters: ((sample: Sample) => void)[] = [];
  const loader = new ObservabilityLoader(readTail, raw => {
    const sample: Sample = { ...raw, events: raw.eventsByTask };
    samples.push(sample);
    const pending = waiters.splice(0);
    if (pending.length === 1) samples.shift();
    for (const waiter of pending) waiter(sample);
  });
  return {
    loader,
    samples,
    next: () => new Promise<Sample>(resolve => {
      if (samples.length) resolve(samples.shift()!);
      else waiters.push(resolve);
    }),
  };
}

describe('ObservabilityLoader', () => {
  it('限制任务数，始终保留当前会话', () => {
    const tasks = Array.from({ length: 14 }, (_, index) => task(`t${index}`, index));
    expect(overviewTaskIds(tasks, null)).toHaveLength(12);
    expect(overviewTaskIds(tasks, null)).toContain('t13');
    expect(overviewTaskIds(tasks, 't0')).toContain('t0');
    expect(overviewTaskIds(tasks, 't0')).toHaveLength(12);
  });

  it('游标只读最新增量，并把超出窗口的历史标记为已截断', async () => {
    const history = Array.from({ length: 1000 }, (_, i) => event(i + 1));
    let newest: Event[] = history;
    const cursors: number[] = [];
    const { loader, next } = harness(async (id, cursor, limit) => {
      expect(id).toBe('t1');
      cursors.push(cursor);
      return newest.filter(row => row.seq > cursor).slice(-limit);
    });

    loader.refresh(['t1']);
    const first = await next();
    expect(cursors).toEqual([0]);
    expect(first.truncated).toBe(0);
    expect(first.events.t1.at(-1)?.seq).toBe(1000);

    newest = [...history, event(1001)];
    loader.refresh(['t1']);
    const second = await next();
    expect(cursors).toEqual([0, 1000]);
    expect(second.events.t1.at(-1)?.seq).toBe(1001);
    expect(second.truncated).toBe(1);

    newest = [...history, event(1001), event(1002)];
    loader.refresh(['t1']);
    const third = await next();
    expect(cursors).toEqual([0, 1000, 1001]);
    expect(third.events.t1.at(-1)?.seq).toBe(1002);
    expect(third.events.t1).toHaveLength(EVENT_WINDOW);
    expect(third.truncated).toBe(1);
    loader.stop();
  });

  it('高频刷新合并为单次读取，失败时保留已确认游标', async () => {
    let calls = 0;
    let fail = false;
    const cursors: number[] = [];
    const { loader, next } = harness(async (_id, cursor) => {
      calls++;
      cursors.push(cursor);
      if (fail) throw new Error('fixture: read failed');
      return [event(cursor + 1)];
    });

    for (let i = 0; i < 6; i++) loader.refresh(['t1']);
    await new Promise(resolve => setTimeout(resolve, 30));
    const first = await next();
    expect(calls).toBe(1);
    expect(first.events.t1.map(row => row.seq)).toEqual([1]);

    fail = true;
    loader.refresh(['t1']);
    expect((await next()).failed).toBe(1);

    fail = false;
    loader.refresh(['t1']);
    const recovered = await next();
    expect(cursors).toEqual([0, 1, 1]);
    expect(recovered.events.t1.map(row => row.seq)).toEqual([1, 2]);
    loader.stop();
  });
});
