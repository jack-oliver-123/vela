import type { EnvironmentInfo, Repository, Task } from './types';

export function organizerKey(env: EnvironmentInfo | null): string | null {
  return env?.home ? 'vela:organizer:v1:' + JSON.stringify([env.environment, env.home]) : null;
}

export function readFavorites(storage: Pick<Storage, 'getItem'>, key: string): string[] {
  const raw = storage.getItem(key);
  if (raw === null) return [];
  const parsed: unknown = JSON.parse(raw);
  if (!Array.isArray(parsed) || !parsed.every((id) => typeof id === 'string' && id.length > 0)) {
    throw new Error('收藏数据格式不受支持');
  }
  return [...new Set(parsed)];
}

export function toggleFavorite(ids: readonly string[], id: string): string[] {
  return ids.includes(id) ? ids.filter((item) => item !== id) : [...ids, id];
}

export function organizedTasks(
  groups: { running: Task[]; needsYou: Task[]; recent: Task[] },
  repos: readonly Repository[],
  favorites: readonly string[],
  byProject: boolean,
) {
  const urgent = [...groups.needsYou];
  const running = byProject ? [] : groups.running;
  const candidates = byProject ? [...groups.running, ...groups.recent] : groups.recent;
  const pinned = new Set(favorites);
  const favorite = candidates.filter((task) => pinned.has(task.id));
  const remaining = candidates.filter((task) => !pinned.has(task.id));
  const projects = new Map<string, { id: string; title: string; tasks: Task[] }>();
  if (byProject) {
    const names = new Map(repos.map((repo) => [repo.id, repo.name]));
    for (const task of remaining) {
      let project = projects.get(task.repo);
      if (!project) {
        project = { id: task.repo, title: names.get(task.repo) ?? task.repo, tasks: [] };
        projects.set(task.repo, project);
      }
      project.tasks.push(task);
    }
  }
  return { urgent, running, favorite, remaining: byProject ? [] : remaining, projects: [...projects.values()] };
}
