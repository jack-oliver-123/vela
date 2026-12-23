import { expect, it } from 'vitest';
import { taskCapabilities, taskState, taskStateOptions } from './taskState';

const capabilities = (state: string, slot: number | null = 0, terminal_open = false, approval = false) =>
  taskCapabilities({ state, slot, terminal_open }, approval);

it('uses the same labels for filters, badges and status dots', () => {
  const expected = [
    ['WORKING', '运行中', 'info', 'bg-info breathe'],
    ['NEEDS_YOU', '需要你', 'warning', 'bg-amber'],
    ['VERIFYING', '验收中', 'info', 'bg-cyan'],
    ['READY_FOR_REVIEW', '待审查', 'secondary', 'bg-success'],
    ['SLEEPING_DONE', '已休眠', 'outline', 'bg-sleeping'],
  ];
  expect(taskStateOptions).toEqual(expected.map(([state, label]) => [state, label]));
  for (const [state, label, variant, dot] of expected) {
    expect(taskState(state)).toMatchObject({ label, variant, dot });
  }
});

it('keeps active turns and pending approvals running and prevents sleep', () => {
  for (const state of ['WORKING', 'VERIFYING']) {
    expect(capabilities(state)).toMatchObject({ running: true, canSleep: false, canWake: false });
  }
  expect(capabilities('NEEDS_YOU', 0, false, true)).toMatchObject({ running: true, canSleep: false });
  expect(capabilities('NEEDS_YOU')).toMatchObject({ needsYou: true, running: false, canSleep: true });
  expect(capabilities('NEEDS_YOU', null)).toMatchObject({ canWake: false, canSleep: false });
});

it('allows waking only unassigned sleeping tasks and keeps them in recents', () => {
  expect(capabilities('SLEEPING_DONE', null)).toMatchObject({
    canWake: true, canSleep: false, canRemember: true, canReceiveHandoff: false,
  });
  expect(capabilities('SLEEPING_DONE')).toMatchObject({ canWake: false, canSleep: false });
  for (const state of ['ARCHIVING', 'ARCHIVED']) {
    expect(taskState(state)).toMatchObject({ canRemember: false, canReceiveHandoff: false });
  }
});

it('requires an assigned review task with a closed terminal for batch verification', () => {
  expect(capabilities('READY_FOR_REVIEW')).toMatchObject({
    canReview: true, canBatchVerify: true, canReceiveHandoff: true, canSleep: true,
  });
  expect(capabilities('READY_FOR_REVIEW', null).canBatchVerify).toBe(false);
  expect(capabilities('READY_FOR_REVIEW', 0, true).canBatchVerify).toBe(false);
  expect(capabilities('VERIFYING').canBatchVerify).toBe(false);
});

it.each(['FUTURE_STATE', 'constructor'])('displays %s as a neutral raw label', state => {
  expect(capabilities(state)).toMatchObject({
    label: state, variant: 'outline', dot: 'bg-border-strong', canReview: false, canBatchVerify: false,
  });
});
