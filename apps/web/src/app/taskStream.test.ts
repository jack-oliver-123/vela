import { describe, expect, it, vi } from 'vitest';
import type { Event } from '../lib/types';
import { TaskStream } from './taskStream';

const event = (seq: number, kind = 'message.delta', data: Event['data'] = { chunk: String(seq) }): Event =>
  ({ task: 'a', seq, kind, data });

describe('task stream', () => {
  it('permits a fresh initial read and ignores the stalled result after it arrives', async () => {
    let release!: (events: Event[]) => void;
    const read = vi.fn<() => Promise<Event[]>>()
      .mockImplementationOnce(() => new Promise(resolve => { release = resolve; }))
      .mockResolvedValueOnce([event(1)]);
    const stream = new TaskStream('a', read);
    const report = vi.fn();
    const stale = stream.refresh(report);
    await stream.refresh(report);
    release([event(99)]);
    await stale;
    expect(stream.snapshot().cursor).toBe(1);
    expect(report).toHaveBeenCalledTimes(1);
  });

  it('coalesces a burst during an incremental read and keeps unrelated selections stable', async () => {
    let release!: (events: Event[]) => void;
    const read = vi.fn<(_task: string, cursor: number) => Promise<Event[]>>()
      .mockResolvedValueOnce([event(2, 'permission.request', { reqId: 'req' })])
      .mockImplementationOnce(() => new Promise(resolve => { release = resolve; }))
      .mockResolvedValueOnce([event(15)]);
    const stream = new TaskStream('a', read);
    const report = vi.fn();
    await stream.refresh(report);
    const approvals = stream.approvals();
    const review = stream.reviewSnapshot();
    const pending = stream.refresh(report);
    for (let tick = 0; tick < 20; tick++) void stream.refresh(report);
    expect(read).toHaveBeenCalledTimes(2);
    release([event(7)]);
    await pending;
    expect(read.mock.calls.map(([, cursor]) => cursor)).toEqual([0, 2, 7]);
    expect(stream.approvals()).toBe(approvals);
    expect(stream.reviewSnapshot()).toBe(review);
    expect(stream.snapshot().rows.at(-1)).toEqual({ kind: 'agent', text: '715' });
  });

  it('never exposes intermediate approvals, retries the failed cursor and cancels on stop', async () => {
    vi.useFakeTimers();
    try {
      const page = Array.from({length: 1000}, (_, index) => event(index + 1));
      page[0] = event(1, 'permission.request', { reqId: 'old' });
      const read = vi.fn<() => Promise<Event[]>>()
        .mockResolvedValueOnce(page)
        .mockRejectedValueOnce(new Error('offline'))
        .mockResolvedValueOnce([event(1002, 'permission.decision', { reqId: 'old' })])
        .mockRejectedValueOnce(new Error('offline'));
      const stream = new TaskStream('a', read);
      const report = vi.fn();
      const seen: (number | undefined)[] = [];
      stream.subscribe(() => seen.push(stream.approvals()?.length));
      await stream.refresh(report);
      expect(stream.loaded()).toBe(false);
      expect(report).toHaveBeenLastCalledWith(expect.stringContaining('offline'));
      await vi.advanceTimersByTimeAsync(300);
      expect(read).toHaveBeenLastCalledWith('a', 1000, 1000);
      expect(seen).not.toContain(1);
      expect(stream.approvals()).toEqual([]);
      expect(report).toHaveBeenLastCalledWith('');
      await stream.refresh(report);
      stream.stop();
      await vi.runAllTimersAsync();
      expect(read).toHaveBeenCalledTimes(4);
    } finally {
      vi.useRealTimers();
    }
  });

  it('keeps confirmed approvals during incremental catch-up and failures', async () => {
    vi.useFakeTimers();
    try {
      let release!: (events: Event[]) => void;
      const read = vi.fn<(_task: string, cursor: number) => Promise<Event[]>>()
        .mockResolvedValueOnce([event(1, 'permission.request', { reqId: 'req' })])
        .mockRejectedValueOnce(new Error('offline'))
        .mockImplementationOnce(() => new Promise(resolve => { release = resolve; }))
        .mockResolvedValueOnce([]);
      const stream = new TaskStream('a', read);
      const report = vi.fn();
      await stream.refresh(report);
      const approvals = stream.approvals();
      const candidates = stream.candidates();
      expect(approvals?.length).toBe(1);
      expect(stream.loaded()).toBe(true);
      const seen: (ReturnType<TaskStream['approvals']>)[] = [];
      stream.subscribe(() => seen.push(stream.approvals()));

      await stream.refresh(report);
      expect(report).toHaveBeenLastCalledWith(expect.stringContaining('offline'));
      expect(stream.approvals()).toBe(approvals);
      expect(stream.candidates()).toBe(candidates);

      await vi.advanceTimersByTimeAsync(300);
      void stream.refresh(report);
      expect(stream.approvals()).toBe(approvals);
      release([event(2)]);
      await vi.runAllTimersAsync();
      expect(stream.approvals()).toBe(approvals);
      expect(stream.loaded()).toBe(true);
      expect(report).toHaveBeenLastCalledWith('');
      expect(seen.every(item => item === approvals)).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it('keeps cold-start approvals hidden until a decided request is caught up (#314)', async () => {
    const first = Array.from({ length: 1000 }, (_, index) =>
      index === 0 ? event(1, 'permission.request', { reqId: 'req' }) : event(index + 1));
    const second = Array.from({ length: 1000 }, (_, index) =>
      index === 0 ? event(1001, 'permission.decision', { reqId: 'req' }) : event(1001 + index));
    let releaseFirst!: (events: Event[]) => void;
    let releaseSecond!: (events: Event[]) => void;
    let releaseEmpty!: (events: Event[]) => void;
    const read = vi.fn<(_task: string, cursor: number) => Promise<Event[]>>()
      .mockImplementationOnce(() => new Promise(resolve => { releaseFirst = resolve; }))
      .mockImplementationOnce(() => new Promise(resolve => { releaseSecond = resolve; }))
      .mockImplementationOnce(() => new Promise(resolve => { releaseEmpty = resolve; }));
    const stream = new TaskStream('a', read);
    const report = vi.fn();
    const pending = stream.refresh(report);
    releaseFirst(first);
    await Promise.resolve();
    await Promise.resolve();
    expect(stream.complete()).toBe(false);
    expect(stream.approvals()).toBeNull();
    releaseSecond(second);
    await Promise.resolve();
    await Promise.resolve();
    expect(stream.complete()).toBe(false);
    expect(stream.approvals()).toBeNull();
    releaseEmpty([]);
    await pending;
    expect(stream.complete()).toBe(true);
    expect(stream.approvals()).toEqual([]);
  });

  it('shrinks the page on a recoverable oversize reply and resumes the same cursor (#164)', async () => {
    const reduced = Array.from({ length: 100 }, (_, index) => event(index + 1));
    const read = vi.fn<(_task: string, _cursor: number, limit: number) => Promise<Event[]>>()
      .mockRejectedValueOnce(new Error('核心消息过大：请缩小读取范围后重试'))
      .mockResolvedValueOnce(reduced)
      .mockResolvedValueOnce([]);
    const stream = new TaskStream('a', read);
    const report = vi.fn();
    await stream.refresh(report);
    expect(read.mock.calls.map(([, cursor, limit]) => [cursor, limit])).toEqual([
      [0, 1000], [0, 100], [100, 100],
    ]);
    expect(stream.complete()).toBe(true);
    expect(report).toHaveBeenNthCalledWith(1, expect.stringContaining('缩小分页'));
    expect(report).toHaveBeenLastCalledWith('');
  });
});
