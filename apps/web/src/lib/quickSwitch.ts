import { taskNavigation } from './taskNavigation';
import type { Repository, Task } from './types';

export const quickTaskStates = {
  WORKING: '运行中',
  NEEDS_YOU: '需要你',
  VERIFYING: '验收中',
  READY_FOR_REVIEW: '待审查',
  SLEEPING_DONE: '已休眠',
} as const;

export type QuickSwitchChoice =
  | { kind: 'new' | 'inbox'; id: string; title: string }
  | { kind: 'task'; id: string; title: string; task: Task; project: string; state: string; recentlyOpened?: boolean };

const actions: QuickSwitchChoice[] = [
  { kind: 'new', id: 'new', title: '新建会话' },
  { kind: 'inbox', id: 'inbox', title: '待办收件箱' },
];

export function quickSwitchChoices(
  tasks: readonly Task[],
  repos: readonly Repository[],
  query: string,
  state: string,
  recentIds: readonly string[] = [],
): QuickSwitchChoice[] {
  const search = query.normalize('NFKC').trim().toLowerCase();
  const scoped = state ? tasks.filter((task) => task.state === state) : tasks;
  const group = taskNavigation(scoped, repos, query, '');
  const names = new Map(repos.map((repo) => [repo.id, repo.name]));
  // Recent navigation only changes unfiltered ordering within non-urgent work.
  const rank = new Map((!state && !search ? recentIds : []).map((id, index) => [id, index]));
  const ordinary = group.recent.sort((a, b) =>
    (rank.get(a.id) ?? Number.MAX_SAFE_INTEGER) - (rank.get(b.id) ?? Number.MAX_SAFE_INTEGER));
  return [
    ...(!state ? actions.filter((item) => !search || item.title.includes(search)) : []),
    ...[...group.needsYou, ...group.running, ...ordinary].map((task): QuickSwitchChoice => ({
      kind: 'task', id: `task:${task.id}`, title: task.title, task,
      project: names.get(task.repo) ?? task.repo,
      recentlyOpened: rank.has(task.id),
      state: quickTaskStates[task.state as keyof typeof quickTaskStates] ?? task.state,
    })),
  ];
}

export function nextQuickChoice(length: number, current: number, delta: 1 | -1): number {
  if (length === 0) return -1;
  if (current < 0) return delta === 1 ? 0 : length - 1;
  return (current + delta + length) % length;
}

type ShortcutEvent = Pick<KeyboardEvent,
  'key' | 'ctrlKey' | 'metaKey' | 'altKey' | 'shiftKey' | 'repeat' |
  'isComposing' | 'keyCode' | 'defaultPrevented'>;

export function isQuickSwitchShortcut(event: ShortcutEvent, inEditor: boolean): boolean {
  return !inEditor && !event.defaultPrevented && !event.isComposing && event.keyCode !== 229 &&
    !event.repeat && !event.altKey && !event.shiftKey && (event.ctrlKey || event.metaKey) &&
    event.key.toLowerCase() === 'k';
}

export function isQuickSwitchEditor(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  const editable = target.closest('[contenteditable]');
  return Boolean(target.closest('input, textarea, select, [role="textbox"], [role="combobox"]') ||
    (editable && editable.getAttribute('contenteditable') !== 'false'));
}
