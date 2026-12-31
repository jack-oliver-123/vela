import { describe, expect, it } from 'vitest';
import { missingTaskView, retainedTaskSelection, taskNavigation } from './taskNavigation';
import type { Repository, Task } from './types';

const repos: Repository[] = [
  { id: 'api', name: '订单 API', root: '/api', trusted: null, isGit: true },
  { id: 'ui', name: 'Dashboard', root: '/ui', trusted: null, isGit: true },
];

function task(id: string, repo: string, title: string, branch: string, state: string): Task {
  return {
    id, repo, title, branch, state, path: '', base: 'main', slot: null, ports: {},
    managed: false, engine: 'vela-builtin', updated: 0, accepting_prompts: true, terminal_open: false,
  };
}

const tasks = [
  task('old', 'api', '删掉旧接口', 'archive', 'SLEEPING_DONE'),
  task('approval', 'ui', '修复登录', 'feat/auth', 'NEEDS_YOU'),
  task('running', 'api', '修复登录', 'fix/auth', 'WORKING'),
  task('verify', 'api', '检查订单', 'fix/checkout', 'VERIFYING'),
  task('removed', 'gone-repo', '历史会话', 'old', 'READY_FOR_REVIEW'),
];

describe('task navigation', () => {
  it('matches across title, displayed repository name and branch', () => {
    const result = taskNavigation(tasks, repos, '  修复  ＡＰＩ  AUTH ', '');
    expect(result.count).toBe(1);
    expect(result.first?.id).toBe('running');
  });

  it('combines an explicit repository with text filtering', () => {
    const result = taskNavigation(tasks, repos, 'auth', 'ui');
    expect(result.first?.id).toBe('approval');
    expect(result.running).toEqual([]);
    expect(result.needsYou.map((item) => item.id)).toEqual(['approval']);
  });

  it('uses group order for quick opening and preserves input order inside groups', () => {
    const result = taskNavigation(tasks, repos, '  ', '');
    expect(result.count).toBe(5);
    expect(result.first?.id).toBe('running');
    expect(result.running.map((item) => item.id)).toEqual(['running', 'verify']);
    expect(result.recent.map((item) => item.id)).toEqual(['old', 'removed']);
  });

  it('keeps history from unavailable repos searchable by its fallback label', () => {
    expect(taskNavigation(tasks, repos, 'gone-repo', '').first?.id).toBe('removed');
  });

  it('does not expose a selection for an empty result', () => {
    const result = taskNavigation(tasks, repos, 'checkout', 'ui');
    expect(result.count).toBe(0);
    expect(result.first).toBeUndefined();
  });
  it('clears a selection left dangling by an environment switch', () => {
    expect(retainedTaskSelection('running', tasks, false)).toBe('running');
    expect(retainedTaskSelection('from-other-env', tasks, false)).toBeNull();
    expect(retainedTaskSelection(null, tasks, false)).toBeNull();
  });

  it('retains the selection while disconnected, when the list may be incomplete', () => {
    expect(retainedTaskSelection('from-other-env', [], true)).toBe('from-other-env');
  });

  it('shows loading only while a snapshot may still deliver the selected task', () => {
    expect(missingTaskView(null, false, 'failed', false)).toBe('none');
    expect(missingTaskView('running', true, 'failed', false)).toBe('none');
    // Just created / first snapshot / refresh in flight: still loading.
    expect(missingTaskView('new', false, 'loading', false)).toBe('loading');
    expect(missingTaskView('new', false, 'ready', true)).toBe('loading');
    expect(missingTaskView('new', false, 'failed', true)).toBe('loading');
  });

  it('reports unavailable once the snapshot settled without the selected task', () => {
    // Refresh failed after creation, or disconnected with an incomplete list.
    expect(missingTaskView('new', false, 'failed', false)).toBe('unavailable');
  });
});
