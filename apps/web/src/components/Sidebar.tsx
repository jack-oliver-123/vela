import { motion } from 'motion/react';
import { useState } from 'react';
import {
  CalendarDays, ChevronDown, ChevronRight, Monitor, Moon, PanelLeft, PanelLeftClose, Plus, Settings, SquarePen, Sun,
} from 'lucide-react';
import logo from '../../../../docs/assets/vela-logo-512.png';
import { StatusDot } from '../lib/status';
import type { EnvironmentInfo, Repository, Task } from '../lib/types';
import { cn, shortTime } from '../lib/utils';
import { Button } from './ui/button';

interface SidebarProps {
  env: EnvironmentInfo | null;
  repos: Repository[];
  tasks: Task[];
  selectedRepoId: string | null;
  selectedTaskId: string | null;
  collapsed: boolean;
  dark: boolean;
  onTheme: () => void;
  onToggle: () => void;
  onOpenProject: (repo: string) => void;
  onOpenTask: (task: string) => void;
  onAddRepo: () => void;
  onNewSession: () => void;
  onOpenSettings: () => void;
  onOpenToday: () => void;
}

const WIDTH = 232;

/** Shown in view headers while the sidebar is collapsed. */
export function SidebarToggle({ collapsed, onToggle }: { collapsed: boolean; onToggle: () => void }) {
  if (!collapsed) return null;
  return (
    <Button variant="ghost" size="icon" className="size-7" onClick={onToggle} title="展开侧栏 (Ctrl+B)" aria-label="展开侧栏">
      <PanelLeft size={15} />
    </Button>
  );
}

function Selection() {
  return (
    <motion.span
      layoutId="sidebar-selection"
      transition={{ type: 'spring', duration: 0.28, bounce: 0.12 }}
      className="absolute inset-0 -z-10 rounded-[var(--radius-sm)] bg-active"
    />
  );
}

export function Sidebar({
  env, repos, tasks, selectedRepoId, selectedTaskId, collapsed, dark, onTheme, onToggle,
  onOpenProject, onOpenTask, onAddRepo, onNewSession, onOpenSettings, onOpenToday,
}: SidebarProps) {
  const [folded, setFolded] = useState<Set<string>>(() => new Set());
  const Theme = dark ? Sun : Moon;
  const environment = env?.environment ? `WSL · ${env.environment}` : 'Windows 本地';

  const toggleFold = (id: string) =>
    setFolded((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  return (
    <motion.aside
      aria-label="侧栏"
      initial={false}
      animate={{ width: collapsed ? 0 : WIDTH }}
      className="shrink-0 overflow-hidden"
      inert={collapsed || undefined}
    >
      <div className="flex h-full flex-col" style={{ width: WIDTH }}>
        <div className="flex h-11 shrink-0 items-center gap-2 pl-4 pr-2">
          <img src={logo} alt="" className="size-[18px] rounded-[5px]" />
          <span className="flex-1 text-[13px] font-semibold tracking-[-0.01em]">Vela</span>
          <Button variant="ghost" size="icon" className="size-7" onClick={onNewSession} title="新会话" aria-label="新会话">
            <SquarePen size={15} />
          </Button>
          <Button variant="ghost" size="icon" className="size-7" onClick={onToggle} title="收起侧栏 (Ctrl+B)" aria-label="收起侧栏">
            <PanelLeftClose size={15} />
          </Button>
        </div>

        <button
          onClick={onOpenSettings}
          className="mx-2 mb-3 flex h-7 items-center gap-1.5 rounded-[var(--radius-sm)] px-2 text-xs text-muted-foreground hover:bg-muted hover:text-foreground"
          title="切换运行环境"
        >
          <Monitor size={13} />
          <span className="truncate">{environment}</span>
          {env?.disconnected ? (
            <span className="ml-auto text-danger">已断开</span>
          ) : (
            <ChevronDown size={12} className="ml-auto text-faint" />
          )}
        </button>

        <nav aria-label="项目" className="scrollbar-thin flex min-h-0 flex-1 flex-col overflow-y-auto px-2 pb-2">
          {repos.map((repo) => {
            const rows = tasks
              .filter((task) => task.repo === repo.id)
              .sort((a, b) => b.updated - a.updated);
            const pending = rows.some((task) => task.state === 'NEEDS_YOU');
            const open = !folded.has(repo.id);
            const projectActive = selectedRepoId === repo.id && !selectedTaskId;
            const Fold = open ? ChevronDown : ChevronRight;
            return (
              <section key={repo.id} className="mb-2">
                <div className="group relative isolate flex h-8 items-center">
                  {projectActive && <Selection />}
                  <button
                    onClick={() => toggleFold(repo.id)}
                    aria-label={open ? `折叠 ${repo.name}` : `展开 ${repo.name}`}
                    aria-expanded={open}
                    className="grid size-6 shrink-0 place-items-center rounded-[var(--radius-xs)] text-faint hover:text-foreground"
                  >
                    <Fold size={13} />
                  </button>
                  <button
                    onClick={() => onOpenProject(repo.id)}
                    aria-current={projectActive || undefined}
                    title={repo.root}
                    className="flex h-full min-w-0 flex-1 items-center gap-2 pr-2 text-left text-[13px] font-semibold"
                  >
                    <span className="truncate">{repo.name}</span>
                    {pending && !open && <span className="status-dot ml-auto bg-amber" aria-label="有待处理" />}
                  </button>
                </div>
                {open && (
                  <ul className="mt-0.5 flex flex-col">
                    {rows.map((task) => {
                      const active = selectedTaskId === task.id;
                      return (
                        <li key={task.id}>
                          <button
                            onClick={() => onOpenTask(task.id)}
                            aria-current={active || undefined}
                            title={task.title}
                            className={cn(
                              'row-press relative isolate flex h-8 w-full items-center gap-2 rounded-[var(--radius-sm)] pl-6 pr-2 text-left text-[13px] hover:bg-muted',
                              active ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
                              task.state === 'SLEEPING_DONE' && !active && 'text-faint',
                            )}
                          >
                            {active && <Selection />}
                            <span className="grid w-1.5 shrink-0 place-items-center">
                              <StatusDot state={task.state} />
                            </span>
                            <span className="min-w-0 flex-1 truncate">{task.title}</span>
                            <span className="text-micro shrink-0 tabular-nums text-faint">{shortTime(task.updated)}</span>
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </section>
            );
          })}
          <button
            onClick={onAddRepo}
            className="flex h-8 shrink-0 items-center gap-2 rounded-[var(--radius-sm)] px-1.5 text-[13px] text-faint hover:bg-muted hover:text-foreground"
          >
            <Plus size={14} />
            添加项目
          </button>
        </nav>

        <div className="flex h-12 shrink-0 items-center gap-0.5 border-t border-border px-2">
          <Button variant="ghost" size="sm" className="gap-1.5 px-2 text-xs" onClick={onOpenToday}>
            <CalendarDays size={14} />
            今天
          </Button>
          <Button variant="ghost" size="icon" className="ml-auto size-7" title={dark ? '浅色外观' : '深色外观'} aria-label={dark ? '浅色外观' : '深色外观'} onClick={onTheme}>
            <Theme size={15} />
          </Button>
          <Button variant="ghost" size="icon" className="size-7" onClick={onOpenSettings} title="设置" aria-label="设置">
            <Settings size={15} />
          </Button>
        </div>
      </div>
    </motion.aside>
  );
}
