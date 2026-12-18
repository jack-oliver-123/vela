import { expect, test } from 'vitest';
import { applyEvents, emptyTranscript } from './transcript';
import { verifyRuns, type VerifyRow } from './verify-history';

test('groups real normalized result events by run and keeps first-event ordering on step updates', () => {
  const event = (seq: number, runId: string, status: string, artifactPaths: string[] = []) => ({
    seq, task: 'abc', kind: 'verify.result',
    data: { runId, status, artifactPaths, stepIndex: 0 },
  });
  const transcript = applyEvents(emptyTranscript(), 'abc', [
    event(1, 'old', 'running'),
    event(2, 'new', 'passed', ['new.txt']),
    event(3, 'old', 'failed', ['old.txt']),
  ]);
  const runs = verifyRuns(transcript.rows.filter((row): row is VerifyRow => row.kind === 'verify'));
  expect(runs.map(({ id, number, steps }) => [id, number, steps[0].status, steps[0].files])).toEqual([
    ['new', 2, 'passed', ['new.txt']],
    ['old', 1, 'failed', ['old.txt']],
  ]);
});
