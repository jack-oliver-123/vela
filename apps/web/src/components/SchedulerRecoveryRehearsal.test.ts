import { expect, it } from 'vitest';
import { validateSchedulerRehearsal } from './SchedulerRecoveryRehearsal';

const nodes = [
  { id: 'start', title: '编写', role: '', dependsOn: [] },
  { id: 'check', title: '验收', role: '', dependsOn: ['start'] },
  { id: 'other', title: '文档', role: '', dependsOn: [] },
];
const result = {
  interruptedNode: 'start',
  beforeRestart: [
    { id: 'start', status: 'running' },
    { id: 'check', status: 'awaiting_dependencies' },
    { id: 'other', status: 'ready' },
  ],
  afterRestart: [
    { id: 'start', status: 'unreconciled' },
    { id: 'check', status: 'blocked' },
    { id: 'other', status: 'ready' },
  ],
  readyAfterRestart: ['other'],
};

it('accepts the source snapshot and reports a ready independent step', () => {
  expect(validateSchedulerRehearsal(result, nodes)).toEqual(result);
  expect(validateSchedulerRehearsal({ ...result, readyAfterRestart: [] }, nodes).readyAfterRestart).toEqual([]);
});

it('rejects unrelated, duplicate or unknown result rows and does not present false recovery', () => {
  for (const patch of [
    { interruptedNode: 'unrelated' },
    { beforeRestart: result.beforeRestart.slice(1) },
    { beforeRestart: [result.beforeRestart[2], ...result.beforeRestart.slice(1)] },
    { afterRestart: [{ id: 'start', status: 'succeeded' }, ...result.afterRestart.slice(1)] },
    { afterRestart: [{ id: 'start', status: '__proto__' }, ...result.afterRestart.slice(1)] },
    { readyAfterRestart: ['start'] },
    { readyAfterRestart: ['other', 'other'] },
  ]) expect(() => validateSchedulerRehearsal({ ...result, ...patch }, nodes)).toThrow();
});
