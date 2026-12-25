export type VerificationBatchStatus =
  | 'ready'
  | 'awaiting_dependencies'
  | 'blocked'
  | 'running'
  | 'unreconciled'
  | 'failed'
  | 'succeeded';

export type VerificationBatchState = {
  runId: string;
  phase: 'running' | 'settled' | 'interrupted';
  revision: number;
  steps: [string, VerificationBatchStatus][];
};

// The executor call has ended but the last known record still says running
// (for example its interrupted settle could not be written, and re-reading
// it failed too). That is not work still in progress: present the batch as
// interrupted with unknown steps marked unreconciled, so a new batch can be started
// without restarting the app. Confirmed step results are kept as they are.
export function markVerificationBatchInterrupted(
  batch: VerificationBatchState,
): VerificationBatchState {
  if (batch.phase !== 'running') return batch;
  return {
    ...batch,
    phase: 'interrupted',
    steps: batch.steps.map(([id, status]): [string, VerificationBatchStatus] => [
      id,
      status === 'running' ? 'unreconciled' : status,
    ]),
  };
}
