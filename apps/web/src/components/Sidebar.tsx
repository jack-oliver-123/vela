import { motion } from 'motion/react';
import {
  CalendarDays, FolderGit2, LayoutGrid, Menu, Moon, PanelLeftClose, Settings, Sun,
} from 'lucide-react';
import logo from '../../../../docs/assets/vela-logo-512.png';
import type { EnvironmentInfo, Repository, Task } from '../lib/types';
import { cn } from '../lib/utils';
import { Button } from './ui/button';

interface SidebarProps {
  env: EnvironmentInfo | null;
  repos: Repository[];
  tasks: Task[];
  selectedRepoId: string | null;
  collapsed: boolean;
  dark: boolean;
  onTheme: () => void;
  onToggle: () => void;
  onHome: (repo: string | null) => void;
  onOpenSettings: () => void;
  onOpenToday: () => void;
}

export function Sidebar({
  env, repos, tasks, selectedRepoId, collapsed, dark, onTheme, onToggle,
  onHome, onOpenSettings, onOpenToday,
}: SidebarProps) {
  const Toggle = collapsed ? Menu : PanelLeftClose;
  const Theme = dark ? Sun : Moon;
  const nav = cn('h-10 gap-3', collapsed ? 'px-0' : 'justify-start px-3');
  return (
    <aside className={cn('flex shrink-0 flex-col gap-1 px-3 py-4', collapsed ? 'w-16' : 'w-56')}>
      <div className={cn('mb-6 flex items-center gap-2', collapsed && 'flex-col')}>
        <img src={logo} alt="Vela" className="size-10" />
        {!collapsed && <span className="flex-1 text-lg font-semibold tracking-tight">Vela</span>}
        <Button variant="ghost" size="icon" onClick={onToggle} title={collapsed ? '展开侧栏' : '收起侧栏'}>
          <Toggle size={18} />
        </Button>
      </div>
      <Button variant="ghost" className={nav} title="工作台" onClick={() => onHome(selectedRepoId)}>
        <LayoutGrid data-icon="inline-start" size={18} />
        {!collapsed && '工作台'}
      </Button>
      <Button variant="ghost" className={nav} title="今天" onClick={onOpenToday}>
        <CalendarDays data-icon="inline-start" size={18} />
        {!collapsed && '今天'}
      </Button>
      <nav aria-label="仓库" className="scrollbar-thin mt-4 flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto border-t border-border pt-4">
        {repos.map((repo) => {
          const active = selectedRepoId === repo.id;
          const pending = tasks.filter((task) => task.repo === repo.id && task.state === 'NEEDS_YOU').length;
          return (
            <Button key={repo.id} variant="ghost" title={repo.root || repo.name}
              aria-label={repo.name + (pending ? '，待处理 ' + pending : '')}
              aria-current={active || undefined}
              className={cn(nav, 'relative isolate shrink-0')}
              onClick={() => onHome(repo.id)}
            >
              {active && <motion.span layoutId="project" className="absolute inset-0 -z-10 rounded-md bg-active" />}
              {collapsed ? (
                <span className="font-mono text-sm font-semibold uppercase">{Array.from(repo.name).slice(0, 2).join('')}</span>
              ) : (
                <>
                  <FolderGit2 data-icon="inline-start" size={16} />
                  <span className="truncate">{repo.name}</span>
                </>
              )}
              {pending > 0 && <span className={cn('size-1.5 rounded-full bg-amber', collapsed ? 'absolute right-1 top-1' : 'ml-auto')} />}
            </Button>
          );
        })}
      </nav>
      {env?.disconnected && <span className="text-center text-xs text-danger">断开</span>}
      <Button variant="ghost" className={nav} title={dark ? '切换浅色' : '切换深色'} onClick={onTheme}>
        <Theme data-icon="inline-start" size={18} />
        {!collapsed && (dark ? '浅色模式' : '深色模式')}
      </Button>
      <Button variant="ghost" className={nav} onClick={onOpenSettings} title="设置">
        <Settings data-icon="inline-start" size={18} />
        {!collapsed && '设置'}
      </Button>
    </aside>
  );
}
