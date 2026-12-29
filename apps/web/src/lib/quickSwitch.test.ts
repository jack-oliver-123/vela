import { describe, expect, it } from 'vitest';
import { isQuickSwitchShortcut, nextQuickChoice, quickSwitchChoices } from './quickSwitch';
import type { Repository, Task } from './types';

const repos: Repository[] = [
  { id: 'a', name: 'Alpha', root: '', trusted: null, isGit: true },
  { id: 'b', name: 'Beta', root: '', trusted: null, isGit: true },
];

function task(id: string, repo: string, state: string, branch: string, title = '修复登录'): Task {
  return {id, repo, state, branch, title, path: '', base: '', slot: null, ports: {}, managed: true,
    engine: '', updated: 0, accepting_prompts: true, terminal_open: false};
}

const tasks = [
  task('t1', 'a', 'WORKING', 'auth/main'),
  task('t2', 'b', 'NEEDS_YOU', 'auth/main'),
  task('t3', 'b', 'SLEEPING_DONE', 'tests/main', '跑回归'),
];

describe('quick-switch result choices', () => {
  it('reuses title, project, branch token matching and honors state filters', () => {
    const found = quickSwitchChoices(tasks, repos, 'Ｂｅｔａ ＡＵＴＨ 登录', 'NEEDS_YOU');
    expect(found.map((item) => item.id)).toEqual(['task:t2']);
    expect(found[0]).toMatchObject({ kind: 'task', project: 'Beta', state: '需要你' });
    expect(quickSwitchChoices(tasks, repos, 'Beta auth', 'WORKING')).toEqual([]);
    expect(quickSwitchChoices(tasks, repos, 'missing', '')).toEqual([]);
  });

  it('surfaces primary actions first and keeps matching tasks grouped by urgency', () => {
    expect(quickSwitchChoices(tasks, repos, '', '').map((item) => item.id))
      .toEqual(['new', 'inbox', 'task:t2', 'task:t1', 'task:t3']);
    expect(quickSwitchChoices(tasks, repos, '待办', '').map((item) => item.id)).toEqual(['inbox']);
    expect(quickSwitchChoices(tasks, repos, '', 'SLEEPING_DONE').map((item) => item.id)).toEqual(['task:t3']);
  });
});

it('moves across the list with wraparound but does not select an empty list', () => {
  expect(nextQuickChoice(3, 0, -1)).toBe(2);
  expect(nextQuickChoice(3, 2, 1)).toBe(0);
  expect(nextQuickChoice(3, -1, -1)).toBe(2);
  expect(nextQuickChoice(0, -1, 1)).toBe(-1);
});

it('opens from Ctrl or Command but not IME, editors, combinations, repeats, or handled keys', () => {
  const ctrlK = {key: 'k', ctrlKey: true, metaKey: false, altKey: false, shiftKey: false,
    repeat: false, isComposing: false, keyCode: 75, defaultPrevented: false};
  expect(isQuickSwitchShortcut(ctrlK, false)).toBe(true);
  expect(isQuickSwitchShortcut({...ctrlK, ctrlKey: false, metaKey: true, key: 'K'}, false)).toBe(true);
  expect(isQuickSwitchShortcut(ctrlK, true)).toBe(false);
  for (const patch of [{repeat:true}, {isComposing:true}, {keyCode:229}, {defaultPrevented:true},
    {altKey:true}, {shiftKey:true}, {ctrlKey:false}, {key:'Enter'}]) {
    expect(isQuickSwitchShortcut({...ctrlK, ...patch}, false)).toBe(false);
  }
});

it('reorders only unfiltered ordinary tasks by visit and leaves busy or urgent work ahead', () => {
  const all = [...tasks, task('first','b','READY_FOR_REVIEW','review/one'), task('last','b','READY_FOR_REVIEW','review/two')];
  const initial = quickSwitchChoices(all, repos, '', '', ['last','first','t3','t1']);
  expect(initial.map(({id}) => id)).toEqual(['new','inbox','task:t2','task:t1','task:last','task:first','task:t3']);
  expect(initial.find(({id}) => id === 'task:last')).toMatchObject({recentlyOpened:true});
  const activeFilter = quickSwitchChoices(all, repos, '', 'READY_FOR_REVIEW', ['last','first']);
  expect(activeFilter.map(({id}) => id)).toEqual(['task:first','task:last']);
  expect(activeFilter[1]).toMatchObject({recentlyOpened:false});
});
