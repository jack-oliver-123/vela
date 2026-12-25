import { expect, it } from 'vitest';
import {
  markVerificationBatchInterrupted,
  type VerificationBatchState,
} from './verificationBatch';

const running: VerificationBatchState = {
  runId: 'run',
  phase: 'running',
  revision: 4,
  steps: [
    ['a', 'running'],
    ['b', 'blocked'],
    ['c', 'succeeded'],
  ],
};

it('presents an ended batch still recorded as running as interrupted, keeping confirmed results', () => {
  expect(markVerificationBatchInterrupted(running)).toEqual({
    runId: 'run',
    phase: 'interrupted',
    revision: 4,
    steps: [
      ['a', 'unreconciled'],
      ['b', 'blocked'],
      ['c', 'succeeded'],
    ],
  });
  // The stored record is not mutated.
  expect(running.phase).toBe('running');
  expect(running.steps[0][1]).toBe('running');
});

it('leaves settled and interrupted batches unchanged', () => {
  const settled: VerificationBatchState = { ...running, phase: 'settled' };
  const interrupted: VerificationBatchState = { ...running, phase: 'interrupted' };
  expect(markVerificationBatchInterrupted(settled)).toBe(settled);
  expect(markVerificationBatchInterrupted(interrupted)).toBe(interrupted);
});
