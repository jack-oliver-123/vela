import { taskState } from './taskState';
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

    const meta = taskState(task.state);
    if (meta.running) running.push(task);
    else if (meta.needsYou) needsYou.push(task);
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

export type SnapshotStatus = 'loading' | 'ready' | 'failed';

/**
 * What to show when a task is selected but absent from the current list
 * (issue #102). A refresh still in flight (e.g. right after creating the
 * task) is genuinely loading; once the latest snapshot has settled without
 * the task — refresh failed, or the environment is disconnected so the
 * selection is retained against an incomplete list — it is unavailable and
 * must offer retry / return-home instead of loading forever. A settled,
 * connected snapshot clears such a selection via retainedTaskSelection, so
 * 'ready' here is only a transient frame and also reads as loading.
 */
export function missingTaskView(
  selectedId: string | null,
  present: boolean,
  snapshot: SnapshotStatus,
  busy: boolean,
): 'none' | 'loading' | 'unavailable' {
  if (!selectedId || present) return 'none';
  return busy || snapshot !== 'failed' ? 'loading' : 'unavailable';
}
