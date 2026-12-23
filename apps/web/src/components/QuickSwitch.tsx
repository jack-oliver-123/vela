import { taskStateOptions } from '../lib/taskState';
import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { Inbox, Plus, Search } from 'lucide-react';
import type { Repository, Task } from '../lib/types';
import { nextQuickChoice, quickSwitchChoices, type QuickSwitchChoice } from '../lib/quickSwitch';
import { cn } from '../lib/utils';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from './ui/dialog';
import { Input } from './ui/input';

const MAX_RESULTS = 80;

export function QuickSwitch({ open, tasks, repos, onOpenChange, onChoose, returnFocus, recentIds }: {
  open: boolean;
  tasks: Task[];
  repos: Repository[];
  onOpenChange: (open: boolean) => void;
  onChoose: (choice: QuickSwitchChoice) => void;
  returnFocus: HTMLElement | null;
  recentIds: readonly string[];
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        className="w-[min(92vw,560px)] gap-3"
        onEscapeKeyDown={(event) => {
          if (event.isComposing || event.keyCode === 229) event.preventDefault();
        }}
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          // If another dialog opened as the chosen action, leave its own autofocus alone.
          if (document.querySelector('[role="dialog"][data-state="open"]')) return;
          if (returnFocus?.isConnected) returnFocus.focus();
        }}
      >
        <QuickSwitchContent tasks={tasks} repos={repos} onChoose={onChoose} recentIds={recentIds} />
      </DialogContent>
    </Dialog>
  );
}

function QuickSwitchContent({ tasks, repos, onChoose, recentIds }: {
  tasks: Task[];
  repos: Repository[];
  onChoose: (choice: QuickSwitchChoice) => void;
  recentIds: readonly string[];
}) {
  const [query, setQuery] = useState('');
  const [state, setState] = useState('');
  const [activeId, setActiveId] = useState('');
  const states = new Map<string, string>(taskStateOptions);
  for (const task of tasks) if (task.state && !states.has(task.state)) states.set(task.state, task.state);
  if (state && !states.has(state)) states.set(state, state);
  const listId = useId();
  const resultNodes = useRef(new Map<string, HTMLElement>());
  const all = useMemo(() => quickSwitchChoices(tasks, repos, query, state, recentIds), [tasks, repos, query, state, recentIds]);
  const choices = all.slice(0, MAX_RESULTS);
  const foundIndex = choices.findIndex((item) => item.id === activeId);
  const index = foundIndex >= 0 ? foundIndex : choices.length > 0 ? 0 : -1;
  const current = choices[index];
  const focusedId = current?.id;

  useEffect(() => {
    if (focusedId) resultNodes.current.get(focusedId)?.scrollIntoView({ block: 'nearest' });
  }, [focusedId]);

  return (
    <>
      <DialogHeader>
        <DialogTitle>快速切换</DialogTitle>
        <DialogDescription className="sr-only">打开会话、新建会话或前往待办收件箱。</DialogDescription>
      </DialogHeader>
      <div className="flex flex-wrap items-center gap-2">
        <div className="relative min-w-0 flex-1">
          <Search size={14} aria-hidden="true" className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-muted-foreground" />
          <Input
            className="pl-8"
            type="text"
            role="combobox"
            aria-label="查找会话或操作"
            aria-autocomplete="list"
            aria-expanded="true"
            aria-controls={listId}
            aria-activedescendant={current ? `${listId}-${index}` : undefined}
            placeholder="输入会话、项目或分支"
            value={query}
            onChange={(event) => {
              setQuery(event.currentTarget.value);
              setActiveId('');
            }}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing || event.keyCode === 229 || event.altKey ||
                  event.ctrlKey || event.metaKey || event.shiftKey) return;
              if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
                event.preventDefault();
                event.stopPropagation();
                const next = nextQuickChoice(choices.length, index, event.key === 'ArrowDown' ? 1 : -1);
                if (next >= 0) setActiveId(choices[next].id);
              } else if (event.key === 'Enter') {
                event.preventDefault();
                event.stopPropagation();
                if (!event.repeat && current) onChoose(current);
              }
            }}
          />
        </div>
        <select
          aria-label="筛选会话状态"
          className="h-9 rounded-[var(--radius-sm)] border border-border bg-card px-2 text-xs text-foreground focus-visible:outline-2 focus-visible:outline-primary"
          value={state}
          onChange={(event) => {
            setState(event.currentTarget.value);
            setActiveId('');
          }}
        >
          <option value="">全部状态</option>
          {Array.from(states).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
        </select>
      </div>
      <div
        id={listId}
        role="listbox"
        aria-label="快速切换结果"
        className="max-h-[min(48vh,390px)] overflow-y-auto"
      >
        {choices.map((item, rank) => (
          <div
            key={item.id}
            id={`${listId}-${rank}`}
            ref={(node) => {
              if (node) resultNodes.current.set(item.id, node);
              else resultNodes.current.delete(item.id);
            }}
            role="option"
            aria-selected={rank === index}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => onChoose(item)}
            className={cn(
              'flex cursor-pointer items-center gap-2 rounded-[var(--radius-sm)] px-2.5 py-2 text-sm hover:bg-subtle',
              rank === index && 'bg-muted',
            )}
          >
            {item.kind === 'new' && <Plus size={15} aria-hidden="true" />}
            {item.kind === 'inbox' && <Inbox size={15} aria-hidden="true" />}
            <div className="min-w-0 flex-1">
              <div className="flex min-w-0 items-center gap-2">
                <span className="truncate font-medium">{item.title}</span>
                {item.kind === 'task' && item.recentlyOpened && <span className="shrink-0 text-xs text-muted-foreground">最近打开</span>}
              </div>
              {item.kind === 'task' && (
                <div className="truncate text-xs text-muted-foreground">
                  {item.project}{item.task.branch && ` · ${item.task.branch}`}
                </div>
              )}
            </div>
            {item.kind === 'task' && <span className="shrink-0 text-xs text-muted-foreground">{item.state}</span>}
          </div>
        ))}
      </div>
      {choices.length === 0 && <div role="status" className="text-sm text-muted-foreground">没有匹配的会话或操作。</div>}
      {all.length > MAX_RESULTS && <div role="status" className="text-xs text-muted-foreground">仅显示前 {MAX_RESULTS} 项，请缩小搜索范围。</div>}
    </>
  );
}
