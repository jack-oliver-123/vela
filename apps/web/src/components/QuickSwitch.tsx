import { taskStateOptions } from '../lib/taskState';
import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { Inbox, Plus, Search } from 'lucide-react';
import type { Repository, Task } from '../lib/types';
import { nextQuickChoice, quickSwitchChoices, type QuickSwitchChoice } from '../lib/quickSwitch';
import { cn } from '../lib/utils';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from './ui/dialog';

const MAX_RESULTS = 80;

export function QuickSwitch({
  open,
  tasks,
  repos,
  onOpenChange,
  onChoose,
  returnFocus,
  recentIds,
}: {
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
      {/* instant: keyboard-initiated palette opens/closes with 0ms animation */}
      <DialogContent
        instant
        className="w-[min(92vw,540px)] gap-0 p-0"
        onEscapeKeyDown={(event) => {
          if (event.isComposing || event.keyCode === 229) event.preventDefault();
        }}
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          if (document.querySelector('[role="dialog"][data-state="open"]')) return;
          if (returnFocus?.isConnected) returnFocus.focus();
        }}
      >
        <QuickSwitchContent tasks={tasks} repos={repos} onChoose={onChoose} recentIds={recentIds} />
      </DialogContent>
    </Dialog>
  );
}

function QuickSwitchContent({
  tasks,
  repos,
  onChoose,
  recentIds,
}: {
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
      <DialogHeader className="sr-only">
        <DialogTitle>快速切换</DialogTitle>
        <DialogDescription>打开会话、新建会话或前往待办收件箱。</DialogDescription>
      </DialogHeader>

      <div className="flex items-center gap-2.5 border-b border-border px-4 py-3.5 pr-12">
        <Search size={15} aria-hidden="true" className="shrink-0 text-faint" />
        <input
          className="min-w-0 flex-1 border-0 bg-transparent text-[14px] text-foreground outline-none"
          type="text"
          role="combobox"
          autoFocus
          aria-label="查找会话或操作"
          aria-autocomplete="list"
          aria-expanded="true"
          aria-controls={listId}
          aria-activedescendant={current ? `${listId}-${index}` : undefined}
          placeholder="切换会话、仓库或分支…"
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

      <div className="flex items-center gap-1 overflow-x-auto border-b border-border/70 px-3 py-1.5">
        <button
          type="button"
          onClick={() => {
            setState('');
            setActiveId('');
          }}
          className={cn(
            'h-6 shrink-0 rounded-full px-2.5 text-[11px] font-medium transition-colors duration-100',
            state === '' ? 'bg-active text-foreground' : 'text-faint hover:text-foreground',
          )}
        >
          全部
        </button>
        {Array.from(states).map(([value, label]) => (
          <button
            key={value}
            type="button"
            onClick={() => {
              setState(value);
              setActiveId('');
            }}
            className={cn(
              'h-6 shrink-0 rounded-full px-2.5 text-[11px] font-medium transition-colors duration-100',
              state === value ? 'bg-active text-foreground' : 'text-faint hover:text-foreground',
            )}
          >
            {label}
          </button>
        ))}
      </div>

      <div
        id={listId}
        role="listbox"
        aria-label="快速切换结果"
        className="scrollbar-thin max-h-[min(46vh,360px)] overflow-y-auto p-1.5"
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
              'flex cursor-pointer items-center gap-2.5 rounded-[var(--radius-sm)] px-2.5 py-2 text-[13px] transition-colors duration-100',
              rank === index ? 'bg-active text-foreground' : 'hover-surface text-foreground',
            )}
          >
            {item.kind === 'new' && <Plus size={14} className="text-muted-foreground" aria-hidden="true" />}
            {item.kind === 'inbox' && <Inbox size={14} className="text-muted-foreground" aria-hidden="true" />}
            <div className="min-w-0 flex-1">
              <div className="flex min-w-0 items-center gap-2">
                <span className="truncate font-medium">{item.title}</span>
                {item.kind === 'task' && item.recentlyOpened && (
                  <span className="shrink-0 text-[11px] text-faint">最近打开</span>
                )}
              </div>
              {item.kind === 'task' && (
                <div className="truncate text-[11px] text-faint">
                  {item.project}
                  {item.task.branch && ` · ${item.task.branch}`}
                </div>
              )}
            </div>
            {item.kind === 'task' && (
              <span className="shrink-0 text-[11px] text-faint">{item.state}</span>
            )}
          </div>
        ))}
        {choices.length === 0 && (
          <div role="status" className="py-8 text-center text-[13px] text-faint">
            无匹配结果
          </div>
        )}
        {all.length > MAX_RESULTS && (
          <div role="status" className="py-2 text-center text-[11px] text-faint">
            仅显示前 {MAX_RESULTS} 项
          </div>
        )}
      </div>
    </>
  );
}
