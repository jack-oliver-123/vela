import { describe, expect, it, vi } from 'vitest';
import type { Snapshot } from '../lib/types';
import { createSnapshotRefresh } from './snapshotRefresh';

function snapshot(generation: number, disconnected = false): Snapshot {
  return {
    environment: {
      generation, disconnected, home: 'home', environment: '', distros: [],
      distroError: null, mcpError: null, version: 'test',
    },
    repositories: [], tasks: [], engines: [], mcpServers: [], mcpTemplates: [],
    bots: [], botTasks: [],
  };
}

function setup() {
  const read = vi.fn<() => Promise<Snapshot>>();
  const publish = vi.fn();
  const fail = vi.fn();
  return { read, publish, fail, refresh: createSnapshotRefresh(read, publish, fail) };
}

describe('snapshot refresh coordination', () => {
  it('ignores stale data without confirming an operation while the newer read is pending', async () => {
    const { read, refresh, publish } = setup();
    read.mockResolvedValueOnce(snapshot(1)).mockResolvedValueOnce(snapshot(2));
    const first = refresh(false);
    const second = refresh();
    expect(await first).toEqual({ status: 'superseded' });
    expect(await second).toEqual({ status: 'refreshed' });
    expect(publish).toHaveBeenCalledExactlyOnceWith(snapshot(2));
  });

  it('uses a newer success to confirm a late failure without surfacing a stale error', async () => {
    const { read, refresh, publish, fail } = setup();
    let reject!: (cause: Error) => void;
    read.mockReturnValueOnce(new Promise<Snapshot>((_, rejectRead) => { reject = rejectRead; }))
      .mockResolvedValueOnce(snapshot(2));
    const first = refresh();
    await refresh();
    reject(new Error('stale'));
    expect(await first).toEqual({ status: 'refreshed' });
    expect(publish).toHaveBeenCalledExactlyOnceWith(snapshot(2));
    expect(fail).not.toHaveBeenCalled();
  });

  it('publishes disconnected snapshots without confirming older operations', async () => {
    const { read, refresh, publish } = setup();
    let resolve!: (value: Snapshot) => void;
    read.mockReturnValueOnce(new Promise<Snapshot>((resolveRead) => { resolve = resolveRead; }))
      .mockResolvedValueOnce(snapshot(2, true));
    const first = refresh(false);
    expect(await refresh()).toEqual({ status: 'failed' });
    resolve(snapshot(1));
    expect(await first).toEqual({ status: 'superseded' });
    expect(publish).toHaveBeenCalledExactlyOnceWith(snapshot(2, true));
  });

  it('reports a failed operation refresh only through the requested error channel', async () => {
    const { read, refresh, publish, fail } = setup();
    const cause = new Error('offline');
    read.mockRejectedValueOnce(cause);
    expect(await refresh(false)).toEqual({ status: 'failed', cause });
    expect(fail).toHaveBeenCalledExactlyOnceWith(cause, false);
    expect(publish).not.toHaveBeenCalled();
  });
});
