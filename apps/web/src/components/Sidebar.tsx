import { useId, useRef, useState } from 'react';
import {
  Clock3,
  GitBranch,
  Inbox,
  Keyboard,
  Monitor,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  Search,
  Settings,
  Star,
} from 'lucide-react';
import type { EnvironmentInfo, Repository, Task } from '../lib/types';
import { organizedTasks, organizerKey, readFavorites, toggleFavorite } from '../lib/sessionOrganizer';
import { reviewBacklog } from '../lib/taskInbox';
import { taskNavigation } from '../lib/taskNavigation';
import { cn, relativeTime } from '../lib/utils';
import { Badge } from './ui/badge';
import { Button } from './ui/button';
import { Input } from './ui/input';

interface SidebarProps {
  env: EnvironmentInfo | null;
  repos: Repository[];
  tasks: Task[];
  selectedTaskId: string | null;
  collapsed: boolean;
  onToggle: () => void;
  onSelectTask: (id: string | null) => void;
  onOpenSettings: () => void;
  onOpenToday: () => void;
  onOpenInbox?: () => void;
  onOpenQuickSwitch?: () => void;
  inboxCount?: number;
}

const stateMeta: Record<string, { label: string; variant: 'info' | 'warning' | 'secondary' | 'outline' }> = {
  WORKING: { label: '运行中', variant: 'info' },
  NEEDS_YOU: { label: '需要你', variant: 'warning' },
  VERIFYING: { label: '验收中', variant: 'info' },
  READY_FOR_REVIEW: { label: '待审查', variant: 'secondary' },
  SLEEPING_DONE: { label: '已休眠', variant: 'outline' },
};

function TaskGroup({
  title,
  tasks,
  repos,
  selectedTaskId,
  onSelectTask,
  favorites,
  onFavorite,
}: {
  title: string;
  tasks: Task[];
  repos: Repository[];
  selectedTaskId: string | null;
  onSelectTask: (id: string) => void;
  favorites: readonly string[];
  onFavorite?: (id: string) => void;
}) {
  if (tasks.length === 0) return null;
  return (
    <div className="mb-4">
      <div className="mb-1.5 px-2 text-[11px] font-medium tracking-wide text-muted-foreground">
        {title}
      </div>
      <div className="space-y-0.5">
        {tasks.map((task) => {
          const meta = stateMeta[task.state] ?? { label: task.state, variant: 'outline' as const };
          const repo = repos.find((item) => item.id === task.repo);
          const starred = favorites.includes(task.id);
          return (
            <div key={task.id} className="group flex items-center gap-0.5">
              <button
                type="button"
                onClick={() => onSelectTask(task.id)}
                aria-current={selectedTaskId === task.id ? true : undefined}
                className={cn(
                  'flex min-w-0 flex-1 items-start gap-2 rounded-[var(--radius-sm)] px-2 py-2 text-left transition-colors focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-primary',
                  selectedTaskId === task.id
                    ? 'bg-[#efebe2] text-foreground'
                    : 'text-muted-foreground hover:bg-subtle hover:text-foreground',
                )}
              >
                <span
                  className={cn(
                    'mt-1.5 h-1.5 w-1.5 shrink-0 rounded-full',
                    task.state === 'WORKING'
                      ? 'bg-info'
                      : task.state === 'NEEDS_YOU'
                        ? 'bg-amber'
                        : task.state === 'SLEEPING_DONE'
                          ? 'bg-border-strong'
                          : 'bg-success',
                  )}
                />
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-[13px] font-medium text-foreground">
                    {task.title}
                  </span>
                  <span className="mt-0.5 flex items-center gap-1 truncate text-[11px] text-muted-foreground">
                    <span className="truncate">{repo?.name ?? task.repo}</span>
                    <GitBranch size={10} strokeWidth={1.5} />
                    <span className="truncate">{task.branch || 'local'}</span>
                  </span>
                </span>
                <span className="flex shrink-0 flex-col items-end gap-1">
                  <Badge variant={meta.variant} className="px-1.5 py-0 text-[10px]">
                    {meta.label}
                  </Badge>
                  <span className="text-[10px] text-muted-foreground/80">
                    {relativeTime(task.updated)}
                  </span>
                </span>
              </button>
              {onFavorite && (
                <Button
                  variant="ghost"
                  size="icon"
                  className={cn('h-6 w-6 shrink-0 text-muted-foreground', !starred && 'opacity-0 group-hover:opacity-100 focus-visible:opacity-100')}
                  onClick={() => onFavorite(task.id)}
                  aria-label={`${starred ? '取消收藏' : '收藏'}：${task.title}`}
                  aria-pressed={starred}
                  title={starred ? '取消收藏' : '收藏'}
                >
                  <Star size={13} fill={starred ? 'currentColor' : 'none'} />
                </Button>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function Sidebar(props: SidebarProps) {
  const storageKey = organizerKey(props.env);
  return <ScopedSidebar key={storageKey} storageKey={storageKey} {...props} />;
}

function ScopedSidebar({
  env,
  repos,
  tasks,
  selectedTaskId,
  collapsed,
  onToggle,
  onSelectTask,
  onOpenSettings,
  onOpenToday,
  onOpenInbox,
  onOpenQuickSwitch,
  inboxCount,
  storageKey,
}: SidebarProps & { storageKey: string | null }) {
  const [byProject, setByProject] = useState(false);
  const [favoriteState, setFavoriteState] = useState<{ ids: string[]; notice: string }>(() => {
    try {
      return { ids: storageKey ? readFavorites(window.localStorage, storageKey) : [], notice: '' };
    } catch {
      return { ids: [], notice: '无法读取当前环境的收藏。' };
    }
  });
  const updateFavorite = storageKey && !env?.disconnected ? (taskId: string) => {
    const ids = toggleFavorite(favoriteState.ids, taskId);
    try {
      window.localStorage.setItem(storageKey, JSON.stringify(ids));
      setFavoriteState({ ids, notice: '' });
    } catch {
      setFavoriteState({ ids, notice: '收藏暂未保存，关闭应用后可能丢失。' });
    }
  } : undefined;
  const [query, setQuery] = useState('');
  const [filterRepoId, setFilterRepoId] = useState('');
  const searchRef = useRef<HTMLInputElement>(null);
  const reviewHintId = useId();
  const waiting = reviewBacklog(tasks, !!env && !env.disconnected && inboxCount !== undefined);
  const reviewHint = waiting === null ? null : `有 ${waiting} 个会话待审查，可以先处理已有改动。`;


  if (collapsed) {
    return (
      <aside className="flex w-14 shrink-0 flex-col items-center border-r border-border bg-subtle py-3">
        <div className="mb-3 flex h-8 w-8 items-center justify-center rounded-[9px] bg-primary text-sm font-semibold text-primary-foreground">
          V
        </div>
        <Button variant="ghost" size="icon" onClick={onToggle} title="展开侧栏">
          <PanelLeftOpen size={17} strokeWidth={1.5} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          className="mt-2"
          onClick={() => onSelectTask(null)}
          title="新建会话"
        >
          <Plus size={17} strokeWidth={1.5} />
        </Button>
        {onOpenInbox && (
          <>
            <Button
              variant="ghost" size="icon" onClick={onOpenInbox} aria-label="待办收件箱"
              title={reviewHint ?? '待办收件箱'} aria-describedby={reviewHint ? reviewHintId : undefined}
            >
              <Inbox size={16} strokeWidth={1.5} />
            </Button>
            {reviewHint && <span id={reviewHintId} className="sr-only">{reviewHint}</span>}
          </>
        )}
        {onOpenQuickSwitch && (
          <Button variant="ghost" size="icon" onClick={onOpenQuickSwitch} aria-keyshortcuts="Control+K Meta+K" title="快速切换 (Ctrl/Cmd+K)" aria-label="快速切换">
            <Keyboard size={16} strokeWidth={1.5} />
          </Button>
        )}
        <div className="flex-1" />
        <Button variant="ghost" size="icon" onClick={onOpenToday} title="今天">
          <Clock3 size={16} strokeWidth={1.5} />
        </Button>
        <Button variant="ghost" size="icon" onClick={onOpenSettings} title="设置">
          <Settings size={16} strokeWidth={1.5} />
        </Button>
      </aside>
    );
  }

  const repoId = repos.some((repo) => repo.id === filterRepoId) ? filterRepoId : '';
  const navigation = taskNavigation(tasks, repos, query, repoId);
  const { count } = navigation;
  const organized = organizedTasks(navigation, repos, favoriteState.ids, byProject);
  const first = byProject
    ? organized.urgent[0] ?? organized.favorite[0] ?? organized.projects[0]?.tasks[0]
    : navigation.first;
  const groupProps = { repos, selectedTaskId, onSelectTask, favorites: favoriteState.ids, onFavorite: updateFavorite };
  const filtered = Boolean(query.trim() || repoId);

  return (
    <aside className="flex w-[272px] shrink-0 flex-col border-r border-border bg-subtle">
      <div className="flex items-center gap-2 px-3 pb-2 pt-3">
        <div className="flex h-7 w-7 items-center justify-center rounded-[8px] bg-primary text-[13px] font-semibold text-primary-foreground">
          V
        </div>
        <div className="min-w-0 flex-1">
          <div className="text-[13px] font-semibold tracking-tight">Vela</div>
          <div className="flex items-center gap-1 text-[10px] text-muted-foreground">
            <Monitor size={10} strokeWidth={1.5} />
            <span className="truncate">
              {env?.environment ? `WSL · ${env.environment}` : 'Windows 本地'}
            </span>
            <span
              className={cn(
                'ml-0.5 h-1.5 w-1.5 rounded-full',
                env?.disconnected ? 'bg-danger' : 'bg-success',
              )}
            />
          </div>
        </div>
        <Button variant="ghost" size="icon" onClick={onToggle} title="收起侧栏">
          <PanelLeftClose size={16} strokeWidth={1.5} />
        </Button>
      </div>

      <div className="px-3 pb-2">
        <Button
          variant="secondary"
          className="h-8 w-full justify-start gap-2 text-[13px]"
          onClick={() => onSelectTask(null)}
        >
          <Plus size={15} strokeWidth={1.5} />
          新建会话
        </Button>
        {onOpenInbox && (
          <>
            <Button
              variant="ghost" size="sm" className="mt-1 w-full justify-start gap-2"
              onClick={onOpenInbox} aria-label="待办收件箱" aria-describedby={reviewHint ? reviewHintId : undefined}
            >
              <Inbox size={15} strokeWidth={1.5} />
              待办收件箱
              {inboxCount !== undefined && inboxCount > 0 && <Badge variant="secondary" className="ml-auto">{inboxCount}</Badge>}
            </Button>
            {reviewHint && <p id={reviewHintId} className="px-2 pb-1 text-xs text-muted-foreground">{reviewHint}</p>}
          </>
        )}
        {onOpenQuickSwitch && (
          <Button variant="ghost" size="sm" className="mt-1 w-full justify-start gap-2" onClick={onOpenQuickSwitch} aria-keyshortcuts="Control+K Meta+K" title="快速切换 (Ctrl/Cmd+K)">
            <Keyboard size={15} strokeWidth={1.5} />
            快速切换
          </Button>
        )}
      </div>

      {tasks.length > 0 && (
        <div className="space-y-1.5 px-3 pb-3">
          <div className="relative">
            <Search
              size={14}
              aria-hidden="true"
              className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-muted-foreground"
            />
            <Input
              ref={searchRef}
              type="search"
              aria-label="搜索会话"
              className="h-8 pl-8 text-[13px]"
              placeholder="搜索会话、仓库或分支"
              value={query}
              onChange={(event) => setQuery(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.nativeEvent.isComposing || event.keyCode === 229) return;
                if (event.key === 'Enter' && query.trim() && first) {
                  event.preventDefault();
                  onSelectTask(first.id);
                } else if (event.key === 'Escape' && query) {
                  event.preventDefault();
                  setQuery('');
                }
              }}
            />
          </div>
          <select
            aria-label="会话分组"
            className="h-8 w-full rounded-[var(--radius-sm)] border border-border bg-card px-2.5 text-[13px] text-foreground focus-visible:outline-2 focus-visible:outline-primary"
            value={byProject ? 'project' : 'status'}
            onChange={(event) => setByProject(event.currentTarget.value === 'project')}
          >
            <option value="status">按状态</option>
            <option value="project">按项目</option>
          </select>
          {favoriteState.notice && <p role="status" className="px-1 text-xs text-muted-foreground">{favoriteState.notice}</p>}
          {repos.length > 1 && (
            <select
              aria-label="按仓库筛选会话"
              className="h-8 w-full rounded-[var(--radius-sm)] border border-border bg-card px-2.5 text-[13px] text-foreground focus-visible:outline-2 focus-visible:outline-primary"
              value={repoId}
              onChange={(event) => setFilterRepoId(event.currentTarget.value)}
            >
              <option value="">全部仓库</option>
              {repos.map((repo) => <option key={repo.id} value={repo.id}>{repo.name}</option>)}
            </select>
          )}
        </div>
      )}

      <div className="scrollbar-thin min-h-0 flex-1 overflow-y-auto px-2 pb-2">
        <TaskGroup title="运行中" tasks={organized.running} {...groupProps} />
        <TaskGroup title="需要你" tasks={organized.urgent} {...groupProps} />
        <TaskGroup title="收藏" tasks={organized.favorite} {...groupProps} />
        <TaskGroup title="最近" tasks={organized.remaining} {...groupProps} />
        {organized.projects.map((project) => (
          <TaskGroup key={project.id} title={project.title} tasks={project.tasks} {...groupProps} />
        ))}
        {filtered && tasks.length > 0 && count === 0 && (
          <div className="px-2 py-6 text-center text-xs text-muted-foreground">
            <p role="status">没有匹配的会话</p>
            <Button
              variant="ghost"
              size="sm"
              className="mt-1"
              onClick={() => {
                setQuery('');
                setFilterRepoId('');
                searchRef.current?.focus();
              }}
            >
              清除筛选
            </Button>
          </div>
        )}
        {tasks.length === 0 && (
          <div className="px-2 py-8 text-center text-xs leading-relaxed text-muted-foreground">
            还没有会话。
            <br />
            在主页接入仓库后开始。
          </div>
        )}
      </div>

      <div className="border-t border-border p-2">
        <div className="flex items-center gap-1">
          <Button variant="ghost" size="sm" className="flex-1 justify-start" onClick={onOpenToday}>
            <Clock3 size={14} strokeWidth={1.5} />
            今天
          </Button>
          <Button
            variant="ghost"
            size="sm"
            className="flex-1 justify-start"
            onClick={onOpenSettings}
          >
            <Settings size={14} strokeWidth={1.5} />
            设置
          </Button>
        </div>
        <div className="mt-1 px-2 text-[10px] text-muted-foreground/75">
          v{env?.version ?? '0.1.1008'}
        </div>
      </div>
    </aside>
  );
}
