import type { Task } from './types';

export interface SessionVisit { scope: string; repo: string; id: string }

const GLOBAL_LIMIT = 48;
const PROJECT_LIMIT = 6;
const sameProject = (left: SessionVisit, right: SessionVisit) => left.scope === right.scope && left.repo === right.repo;

function usable(task: Pick<Task, 'state'>) {
  return task.state !== 'ARCHIVED' && task.state !== 'ARCHIVING';
}

export function rememberSession(trail: readonly SessionVisit[], target: SessionVisit): readonly SessionVisit[] {
  const [first] = trail;
  if (first && sameProject(first, target) && first.id === target.id) return trail;
  let projectCount = 1;
  return [target, ...trail.filter((item) => {
    if (!sameProject(item, target)) return true;
    if (item.id === target.id || projectCount >= PROJECT_LIMIT) return false;
    projectCount++;
    return true;
  })].slice(0, GLOBAL_LIMIT);
}

export function pruneSessions(trail: readonly SessionVisit[], scope: string, tasks: readonly Task[]): readonly SessionVisit[] {
  const byId = new Map(tasks.map((task) => [task.id, task]));
  const next = trail.filter((item) => {
    if (item.scope !== scope) return true;
    const task = byId.get(item.id);
    return task && task.repo === item.repo && usable(task);
  });
  return next.length === trail.length ? trail : next;
}

export function recentSessionsFor(
  trail: readonly SessionVisit[], scope: string | null, repo: string | null, tasks: readonly Task[],
): readonly string[] {
  if (!scope || !repo) return [];
  return pruneSessions(trail, scope, tasks)
    .filter((item) => item.scope === scope && item.repo === repo)
    .map((item) => item.id);
}

export function canRememberSession(
  visit: SessionVisit, currentScope: string | null, currentTask: Pick<Task, 'id' | 'repo' | 'state'> | null,
  activeTranscriptKey: string | null, ready: boolean,
): boolean {
  return ready && !!currentTask && usable(currentTask) && visit.scope === currentScope
    && visit.repo === currentTask.repo && visit.id === currentTask.id
    && activeTranscriptKey === JSON.stringify([visit.scope, visit.id]);
}
