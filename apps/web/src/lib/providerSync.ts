import { api } from './api';

let inflight: Promise<void> | null = null;

/** Ask the desktop host to push provider metadata and host-held keys into
 * the WSL core's in-memory cache over the authenticated bridge before a turn.
 * The frontend never reads or transmits provider secrets. */
export function syncProvidersForWsl(): Promise<void> {
  if (inflight) return inflight;
  inflight = api.syncProviders().finally(() => {
    inflight = null;
  });
  return inflight;
}
