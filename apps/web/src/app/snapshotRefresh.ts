import type { RefreshOutcome } from '../lib/operationSync';
import type { Snapshot } from '../lib/types';

export class SnapshotRevision {
  private revision = 0;
  private listeners = new Set<(environment: Snapshot['environment']) => void>();

  read = () => this.revision;

  subscribe = (listener: (environment: Snapshot['environment']) => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  advance(environment: Snapshot['environment']) {
    this.revision++;
    for (const listener of this.listeners) listener(environment);
  }
}

// Only the newest request can publish. A later connected snapshot also
// confirms an earlier operation whose own refresh is still outstanding.
export function createSnapshotRefresh(
  read: () => Promise<Snapshot>,
  publish: (snapshot: Snapshot) => void,
  fail: (cause: unknown, reportError: boolean) => void,
) {
  let latest = 0;
  let confirmed = 0;

  return async (reportError = true): Promise<RefreshOutcome> => {
    const request = ++latest;
    const superseded = (): RefreshOutcome =>
      confirmed > request ? { status: 'refreshed' } : { status: 'superseded' };
    try {
      const snapshot = await read();
      if (request !== latest) return superseded();
      publish(snapshot);
      if (snapshot.environment.disconnected) return { status: 'failed' };
      confirmed = request;
      return { status: 'refreshed' };
    } catch (cause) {
      if (request !== latest) return superseded();
      fail(cause, reportError);
      return { status: 'failed', cause };
    }
  };
}
