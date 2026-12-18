import type { TranscriptRow } from './types';

export type VerifyRow = Extract<TranscriptRow, { kind: 'verify' }>;

// Reducer rows are ordered by first event appearance (events.seq); updates of
// a step replace it in place, and therefore cannot reorder historical runs.
export function verifyRuns(rows: readonly VerifyRow[]) {
  const runs = new Map<string, VerifyRow[]>();
  for (const row of rows) {
    if (!row.run) continue;
    const run = runs.get(row.run);
    if (run) run.push(row);
    else runs.set(row.run, [row]);
  }
  return [...runs.entries()].map(([id, steps], index) => ({ id, steps, number: index + 1 })).reverse();
}
