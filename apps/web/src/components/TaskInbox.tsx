import { VerificationBatch } from './VerificationBatch';
import { ChevronRight } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { stateLabels } from '../lib/taskStateLabels';
import { workspacePortRows } from '../lib/workspacePorts';
import { api } from '../lib/api';
import {
  applyInboxEvents, inboxDestination, inboxKind, inboxTasks,
  type InboxDestination, type InboxEventState, type InboxKind,
} from '../lib/taskInbox';
import type { Repository, Task } from '../lib/types';
import { Badge } from './ui/badge';
import { Button } from './ui/button';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from './ui/dialog';

type LoadStatus = 'loading' | 'ready' | 'unavailable';
type DetailSnapshot = { scope: string; revision: number; details: Map<string, InboxEventState | 'unavailable'> };

const labels: Record<InboxKind, string> = {
  approval: '待审批',
  verifyFailed: '验收失败',
  attention: '需要处理',
  review: '待审查',
};

export function TaskInbox({
  open, onOpenChange, tasks, repos, status, scope, revision, onNavigate, onRetry, local,
}: {
  open: boolean;
  local: boolean;
  onOpenChange: (open: boolean) => void;
  tasks: Task[];
  repos: Repository[];
  status: LoadStatus;
  scope: string;
  revision: number;
  onNavigate: (taskId: string, destination: InboxDestination) => void;
  onRetry: () => void;
}) {
  const [view, setView] = useState<'pending' | 'trees' | 'batch'>('pending');
  const worktrees = view === 'trees';
  const batch = local && view === 'batch';
  const managed = tasks.filter(task => task.managed);
  const [snapshot, setSnapshot] = useState<DetailSnapshot | null>(null);
  const cache = useRef({ scope: '', byId: new Map<string, InboxEventState>() });
  const pending = useMemo(() => inboxTasks(tasks), [tasks]);
  const trigger = useRef<HTMLElement | null>(null);
  const navigated = useRef(false);

  useEffect(() => {
    if (!open || status !== 'ready') return;
    const attention = pending.filter((task) => task.state === 'NEEDS_YOU');
    const prior = cache.current.scope === scope ? cache.current.byId : new Map<string, InboxEventState>();
    let stopped = false;
    const details = new Map<string, InboxEventState | 'unavailable'>();
    const byId = new Map<string, InboxEventState>();
    // At most three event streams read concurrently; subsequent opens only read deltas.
    const load = async () => {
      let next = 0;
      await Promise.all(Array.from({ length: Math.min(3, attention.length) }, async () => {
        while (!stopped && next < attention.length) {
          const task = attention[next++];
          try {
            const previous = prior.get(task.id);
            const response = await api.events(task.id, previous?.cursor ?? 0);
            if (stopped) return;
            const detail = applyInboxEvents(task.id, response, previous);
            details.set(task.id, detail);
            byId.set(task.id, detail);
          } catch {
            if (!stopped) details.set(task.id, 'unavailable');
          }
        }
      }));
      if (stopped) return;
      cache.current = { scope, byId };
      setSnapshot({ scope, revision, details });
    };
    void load();
    return () => { stopped = true; };
  }, [open, status, pending, scope, revision]);

  const details = snapshot?.scope === scope && snapshot.revision === revision ? snapshot.details : null;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        className="w-[min(92vw,520px)]"
        onOpenAutoFocus={() => {
          setView('pending');
          trigger.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
          navigated.current = false;
        }}
        onCloseAutoFocus={(event) => {
          const button = trigger.current;
          if (!navigated.current && button?.isConnected) {
            event.preventDefault();
            button.focus();
          }
        }}
      >
        <DialogHeader>
          <DialogTitle>待办收件箱</DialogTitle>
          <DialogDescription>{batch ? '本地工作树的快速验收。' : worktrees ? '显示已分配的端口，不代表服务正在运行。' : '当前环境中待处理或待审查的会话。'}</DialogDescription>
          <div className="flex gap-1 pt-1">
            <Button size="sm" variant={worktrees || batch ? 'ghost' : 'secondary'} aria-pressed={!worktrees && !batch}
              onClick={() => setView('pending')}>待办</Button>
            <Button size="sm" variant={worktrees ? 'secondary' : 'ghost'} aria-pressed={worktrees}
              onClick={() => setView('trees')}>工作树</Button>
            {local && <Button size="sm" variant={batch ? 'secondary' : 'ghost'} aria-pressed={batch}
              onClick={() => setView('batch')}>批量验收</Button>}
          </div>
        </DialogHeader>
        {status === 'loading' ? (
          <p role="status" className="py-4 text-sm text-muted-foreground">正在读取任务…</p>
        ) : status === 'unavailable' ? (
          <div role="status" className="flex items-center justify-between gap-2 py-3 text-sm text-muted-foreground">
            <span>暂时无法读取待办。</span>
            <Button variant="secondary" size="sm" onClick={onRetry}>重试</Button>
          </div>
        ) : batch ? (
          <VerificationBatch key={scope} tasks={managed} repos={repos} revision={revision}
            navigate={id => { navigated.current = true; onNavigate(id, 'conversation'); }} />
        ) : worktrees ? (
          <ul className="scrollbar-thin max-h-[60vh] min-h-0 overflow-auto">
            {!managed.length && <li className="py-4 text-sm text-muted-foreground">当前没有受管工作树。</li>}
            {managed.map(task => {
              const ports = workspacePortRows(task, false).map(row => row.name + ' ' + row.value).join(' · ');
              const state = stateLabels[task.state]?.label ?? task.state;
              return (
                <li key={task.id} className="border-b border-border last:border-0">
                  <button type="button" className="w-full rounded-md px-2 py-2.5 text-left hover:bg-subtle"
                    onClick={() => {
                      navigated.current = true;
                      onNavigate(task.id, 'conversation');
                    }}>
                    <span className="flex justify-between gap-2 text-sm">
                      <span className="truncate font-medium">{task.title}</span>
                      <span className="shrink-0 text-muted-foreground">{state}</span>
                    </span>
                    <span className="block break-all font-mono text-xs text-muted-foreground">{task.path}</span>
                    <span className="block break-all text-xs">{ports || '未分配端口'}</span>
                  </button>
                </li>
              );
            })}
          </ul>
        ) : pending.length === 0 ? (
          <p role="status" className="py-4 text-sm text-muted-foreground">当前没有待处理的会话。</p>
        ) : (
          <ul className="scrollbar-thin max-h-[60vh] min-h-0 overflow-auto">
            {pending.map((task) => {
              const detail = details?.get(task.id);
              const kind = inboxKind(task, detail === 'unavailable' ? undefined : detail);
              if (!kind) return null;
              const repo = repos.find((entry) => entry.id === task.repo);
              return (
                <li key={task.id} className="border-b border-border last:border-0">
                  <button
                    type="button"
                    className="flex w-full items-center gap-3 rounded-[var(--radius-sm)] px-2 py-2.5 text-left hover:bg-subtle focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-primary"
                    onClick={() => {
                      navigated.current = true;
                      onNavigate(task.id, inboxDestination[kind]);
                    }}
                  >
                    <span className="min-w-0 flex-1">
                      <span className="block truncate text-sm font-medium">{task.title}</span>
                      <span className="block truncate text-xs text-muted-foreground">
                        {repo?.name ?? task.repo}{task.branch && ` · ${task.branch}`}
                      </span>
                      {detail === 'unavailable' && (
                        <span className="block text-xs text-muted-foreground">详情暂不可读</span>
                      )}
                    </span>
                    <Badge variant={kind === 'review' ? 'outline' : 'warning'}>{labels[kind]}</Badge>
                    <ChevronRight size={14} aria-hidden="true" className="shrink-0 text-muted-foreground" />
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </DialogContent>
    </Dialog>
  );
}
