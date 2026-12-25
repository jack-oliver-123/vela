/**
 * Bounded, resumable event page loader (issues #314 / #294).
 *
 * Each page is published with a `complete` flag: only when the backend has
 * no further events is the projected state authoritative enough to enable
 * approvals and other actionable rows. A failed page is retried with bounded
 * backoff without requiring a new revision tick.
 */
import type { Event } from '../lib/types';

export const RETRY_BACKOFF_MS = [300, 1000, 3000, 10000] as const;

export type EventPageFetcher = (task: string, cursor: number, limit: number) => Promise<readonly Event[]>;
export type PageHandler = (events: readonly Event[], complete: boolean) => void;

export function createEventProjectionLoader(
  fetchEvents: EventPageFetcher,
  pageSize: number | (() => number),
  initiallyComplete = false,
  onFailure?: (cause: unknown) => void,
) {
  let cursor = 0;
  let running = false;
  let generation = 0;
  let complete = initiallyComplete;
  let timer: ReturnType<typeof setTimeout> | null = null;

  function clearTimer() {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  }

  function stop() {
    generation += 1;
    running = false;
    clearTimer();
  }

  async function load(task: string, onPage: PageHandler, startCursor = 0): Promise<void> {
    generation += 1;
    const currentGeneration = generation;
    clearTimer();
    running = true;
    cursor = startCursor;
    // A task that was already fully projected stays actionable while it
    // catches up incrementally; only a cold load starts incomplete.
    complete = initiallyComplete;
    let attempt = 0;

    const step = async (): Promise<void> => {
      if (generation !== currentGeneration || !running) return;
      const limit = typeof pageSize === 'function' ? pageSize() : pageSize;
      let events: readonly Event[];
      try {
        events = await fetchEvents(task, cursor, limit);
      } catch (cause) {
        if (generation !== currentGeneration || !running) return;
        onFailure?.(cause);
        const delay = RETRY_BACKOFF_MS[Math.min(attempt, RETRY_BACKOFF_MS.length - 1)];
        attempt += 1;
        timer = setTimeout(() => {
          timer = null;
          void step();
        }, delay);
        return;
      }
      if (generation !== currentGeneration || !running) return;
      attempt = 0;
      const last = events.length > 0 ? events[events.length - 1].seq : cursor;
      // Only an empty probe proves the projection has caught up: a short
      // page can still be followed by new events, and a full page certainly
      // can. Never advance the cursor on an empty page or loop forever.
      if (events.length === 0 || last <= cursor) {
        onPage([], true);
        complete = true;
        running = false;
        return;
      }
      onPage(events, complete);
      if (generation !== currentGeneration || !running) return;
      cursor = last;
      await step();
    };

    await step();
  }

  return {
    load,
    stop,
    get complete() { return complete; },
    get cursor() { return cursor; },
  };
}
