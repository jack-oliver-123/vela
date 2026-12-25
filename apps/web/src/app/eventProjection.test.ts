import { describe, expect, it, vi } from 'vitest';
import type { Event } from '../lib/types';
import { createEventProjectionLoader, RETRY_BACKOFF_MS } from './eventProjection';

function requestEvent(seq: number, reqId = 'req-1'): Event {
  return {
    seq,
    task: 'task-1',
    kind: 'permission.request',
    data: { reqId, target: 'shell.exec', turnId: 'turn-1' },
  };
}

function decisionEvent(seq: number, reqId = 'req-1'): Event {
  return {
    seq,
    task: 'task-1',
    kind: 'permission.decision',
    data: { reqId, decision: 'allow_once' },
  };
}

describe('createEventProjectionLoader (#314/#294)', () => {
  it('marks history incomplete between pages and removes already-decided approvals once caught up', async () => {
    const fetchEvents = vi.fn(async (_task: string, cursor: number, _limit: number): Promise<Event[]> => {
      if (cursor === 0) return [requestEvent(1)];
      if (cursor === 1) return [decisionEvent(2)];
      return [];
    });
    const loader = createEventProjectionLoader(fetchEvents, 1);
    const events: Event[][] = [];
    const completes: boolean[] = [];
    let done: () => void = () => {};
    const finished = new Promise<void>((resolve) => { done = resolve; });
    const onPage = (page: readonly Event[], complete: boolean) => {
      events.push([...page]);
      completes.push(complete);
      if (complete) done();
    };
    const running = loader.load('task-1', onPage);
    await finished;
    await running;
    expect(events).toHaveLength(3);
    expect(events[0][0].kind).toBe('permission.request');
    expect(events[1][0].kind).toBe('permission.decision');
    expect(events[2]).toHaveLength(0);
    expect(completes).toEqual([false, false, true]);
    expect(loader.complete).toBe(true);
    expect(fetchEvents).toHaveBeenCalledTimes(3);
  });

  it('applying request and decision pages in order clears the approval', async () => {
    const { applyEvents, emptyTranscript } = await import('../lib/transcript');
    let state = applyEvents(emptyTranscript(), 'task-1', [requestEvent(1)]);
    expect(state.approvals).toHaveLength(1);
    state = applyEvents(state, 'task-1', [decisionEvent(2)]);
    expect(state.approvals).toHaveLength(0);
  });

  it('retries a failed event page without a new revision and only reports complete after catching up (#294)', async () => {
    vi.useFakeTimers();
    try {
      let attempts = 0;
      const fetchEvents = vi.fn(async (_task: string, cursor: number, _limit: number): Promise<Event[]> => {
        attempts += 1;
        if (attempts === 1) throw new Error('IPC 瞬时失败');
        if (cursor === 0) return [requestEvent(1)];
        if (cursor === 1) return [decisionEvent(2)];
        return [];
      });
      const loader = createEventProjectionLoader(fetchEvents, 1000);
      const completes: boolean[] = [];
      let done: () => void = () => {};
      const finished = new Promise<void>((resolve) => { done = resolve; });
      const running = loader.load('task-1', (_page, complete) => {
        completes.push(complete);
        if (complete) done();
      });
      await Promise.resolve();
      await Promise.resolve();
      expect(attempts).toBe(1);
      expect(loader.complete).toBe(false);
      await vi.advanceTimersByTimeAsync(RETRY_BACKOFF_MS[0]);
      await finished;
      await running;
      expect(attempts).toBe(4);
      expect(completes).toEqual([false, false, true]);
      expect(loader.complete).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });
});
