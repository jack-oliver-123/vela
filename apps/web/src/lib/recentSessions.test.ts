import { expect, test } from 'vitest';
import { canRememberSession, pruneSessions, recentSessionsFor, rememberSession, type SessionVisit } from './recentSessions';
import type { Task } from './types';

const alpha = (id: string): SessionVisit => ({scope:'windows', repo:'alpha', id});
const task = (id: string, repo = 'alpha', state = 'READY_FOR_REVIEW'): Task => ({id, repo, state} as Task);

test('a visit requires the selected task, exact connected scope and successful transcript', () => {
  const visit = alpha('r1');
  const key = JSON.stringify(['windows','r1']);
  expect(canRememberSession(visit, 'windows', task('r1'), key, true)).toBe(true);
  for (const [scope, current, transcript, ready] of [
    ['windows', task('r1'), null, true],
    ['windows', task('r1'), key, false],
    ['wsl', task('r1'), key, true],
    ['windows', task('r1', 'beta'), key, true],
    ['windows', task('r2'), key, true],
    ['windows', task('r1', 'alpha', 'ARCHIVED'), key, true],
  ] as const) expect(canRememberSession(visit, scope, current, transcript, ready)).toBe(false);
});

test('reviewed routes have bounded MRU and missing tasks are pruned only from their environment', () => {
  const local = Array.from({length: 8}, (_,i) => alpha(String(i)));
  const other = {...alpha('7'), scope:'wsl'};
  const project = {...alpha('8'), repo:'beta'};
  let trail = new Array<SessionVisit>() as readonly SessionVisit[];
  for (const visit of [...local, other, project, alpha('4')]) trail = rememberSession(trail, visit);
  const tasks = [...local.map(({id}) => task(id)),task('8','beta')];
  expect(recentSessionsFor(trail,'windows','alpha',tasks)).toEqual(['4','7','6','5','3','2']);
  expect(recentSessionsFor(trail,'windows','beta',tasks)).toEqual(['8']);
  const pruned = pruneSessions(trail,'windows',[task('4'),task('7','alpha','ARCHIVING')]);
  expect(recentSessionsFor(pruned,'windows','alpha',tasks)).toEqual(['4']);
  expect(recentSessionsFor(pruned,'wsl','alpha',tasks)).toEqual(['7']);
  expect(recentSessionsFor(pruned,null,'alpha',tasks)).toEqual([]);
});
