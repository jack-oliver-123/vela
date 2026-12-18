import type { Repository, Task } from './types';

const normalize = (value: string) => value.normalize('NFKC').toLowerCase();

export function taskNavigation(
  tasks: readonly Task[],
  repos: readonly Repository[],
  query: string,
  repoId: string,
) {
  const names = new Map(repos.map((repo) => [repo.id, repo.name]));
  const tokens = normalize(query).trim().split(/\s+/).filter(Boolean);
  const running: Task[] = [];
  const needsYou: Task[] = [];
  const recent: Task[] = [];

  for (const task of tasks) {
    if (repoId && task.repo !== repoId) continue;
    const searchable = [task.title, names.get(task.repo) ?? task.repo, task.branch].map(normalize);
    if (!tokens.every((token) => searchable.some((field) => field.includes(token)))) continue;

    if (task.state === 'WORKING' || task.state === 'VERIFYING') running.push(task);
    else if (task.state === 'NEEDS_YOU') needsYou.push(task);
    else recent.push(task);
  }

  return {
    running,
    needsYou,
    recent,
    count: running.length + needsYou.length + recent.length,
    first: running[0] ?? needsYou[0] ?? recent[0],
  };
}

/**
 * Keep the selected task only while it exists in the current environment's
 * task list. After an environment switch (local/WSL) the old id is absent and
 * must clear instead of leaving the session view loading forever. While
 * disconnected the list may be incomplete, so the selection is retained.
 */
export function retainedTaskSelection(
  selectedId: string | null,
  tasks: readonly Task[],
  disconnected: boolean,
): string | null {
  if (!selectedId || disconnected) return selectedId;
  return tasks.some((task) => task.id === selectedId) ? selectedId : null;
}
