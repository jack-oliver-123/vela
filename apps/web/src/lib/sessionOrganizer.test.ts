import { describe, expect, it } from 'vitest';
import { organizedTasks, organizerKey, readFavorites, toggleFavorite } from './sessionOrganizer';
import type { EnvironmentInfo, Repository, Task } from './types';

const task = (id: string, repo: string) => ({ id, repo }) as Task;
const repos = [{ id: 'a', name: 'Alpha' }, { id: 'b', name: 'Beta' }] as Repository[];
const env = (environment: string, home: string) => ({ environment, home }) as EnvironmentInfo;

describe('侧栏会话组织', () => {
  it('按项目分组不丢失待办，也不重复收藏或猜测同名项目', () => {
    const groups = {
      needsYou: [task('approval', 'a')],
      running: [task('work', 'b')],
      recent: [task('favorite', 'a'), task('recent', 'a'), task('unknown', 'gone')],
    };
    const view = organizedTasks(groups, repos, ['approval', 'favorite', 'not-loaded'], true);
    expect(view.urgent.map(({ id }) => id)).toEqual(['approval']);
    expect(view.favorite.map(({ id }) => id)).toEqual(['favorite']);
    expect(view.projects.map(({ title, tasks }) => [title, tasks.map(({ id }) => id)]))
      .toEqual([['Beta', ['work']], ['Alpha', ['recent']], ['gone', ['unknown']]]);
    const status = organizedTasks(groups, repos, ['work'], false);
    expect(status.running).toEqual(groups.running);
    expect(status.remaining).toEqual(groups.recent);
  });

  it('按环境和数据根隔离收藏，读旧项目列表之外的收藏也不自动删除', () => {
    const windows = organizerKey(env('', 'home'))!;
    const wsl = organizerKey(env('Ubuntu', 'home'))!;
    expect(windows).not.toBe(wsl);
    expect(windows).not.toBe(organizerKey(env('', 'other-home')));
    expect(organizerKey(null)).toBeNull();
    const saved = new Map([[windows, JSON.stringify(['older', 'older'])]]);
    const storage = { getItem: (key: string) => saved.get(key) ?? null };
    expect(readFavorites(storage, wsl)).toEqual([]);
    expect(readFavorites(storage, windows)).toEqual(['older']);
    const added = toggleFavorite(readFavorites(storage, windows), 'new');
    expect(added).toEqual(['older', 'new']);
    expect(toggleFavorite(added, 'new')).toEqual(['older']);
  });

  it('损坏旧值和存储不可用不伪装成空列表', () => {
    expect(() => readFavorites({ getItem: () => '{"old":true}' }, 'x')).toThrow();
    expect(() => readFavorites({ getItem: () => { throw new Error('denied'); } }, 'x')).toThrow('denied');
  });
});
