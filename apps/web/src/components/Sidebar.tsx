import { memo, useId, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent } from 'react';
import { Archive, ChevronDown, Inbox, Settings, Star } from 'lucide-react';
import type { EnvironmentInfo, Repository, Task } from '../lib/types';
import { organizedTasks, organizerKey, readFavorites, toggleFavorite } from '../lib/sessionOrganizer';
import {
  clampSidebarWidth,
  DEFAULT_SIDEBAR_WIDTH,
  MAX_SIDEBAR_WIDTH,
  MIN_SIDEBAR_WIDTH,
  readSidebarLayout,
  sidebarLayoutKey,
  toggleSidebarSection,
  writeSidebarLayout,
  type SidebarLayout,
} from '../lib/sidebarLayout';
import { reviewBacklog } from '../lib/taskInbox';
import { taskNavigation } from '../lib/taskNavigation';
import { StatusDot, taskState } from '../lib/taskState';
import { cn, shortTime } from '../lib/utils';
import { ModeSegmented, type SidebarMode } from './sidebar/ModeSegmented';
import { IconTooltip } from './ui/tooltip';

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

function SessionRow({
  task,
  active,
  starred,
  onSelect,
  onFavorite,
}: {
  task: Task;
  active: boolean;
  starred: boolean;
  onSelect: () => void;
  onFavorite?: () => void;
}) {
  const showDot = ['WORKING', 'NEEDS_YOU', 'VERIFYING', 'READY_FOR_REVIEW'].includes(task.state);
  return (
    <div
      className={cn(
        'group row-press relative mx-2 flex w-[calc(100%-16px)] items-center gap-2 rounded-[var(--radius-sm)] px-2.5 py-[7px] text-[13px] leading-[1.35] transition-colors duration-150 ease-[var(--ease-out)]',
        active
          ? 'bg-active font-medium text-foreground'
          : 'hover-surface text-foreground',
      )}
    >
      <button
        type="button"
        onClick={onSelect}
        aria-current={active ? true : undefined}
        className="flex min-w-0 flex-1 items-center gap-2 text-left outline-none"
      >
        <span className="min-w-0 flex-1 truncate">{task.title}</span>
        <span className="flex shrink-0 items-center gap-1.5">
          {showDot && <StatusDot state={task.state} />}
          <span
            className={cn(
              'text-[11px] leading-none text-faint tabular-nums',
              onFavorite && 'group-hover:hidden',
              starred && onFavorite && 'hidden',
            )}
          >
            {shortTime(task.updated)}
          </span>
        </span>
      </button>
      {onFavorite && (
        <button
          type="button"
          onClick={onFavorite}
          aria-label={`${starred ? '取消收藏' : '收藏'}：${task.title}`}
          aria-pressed={starred}
          className={cn(
            'inline-flex size-[18px] shrink-0 items-center justify-center rounded-[5px] text-faint transition-opacity duration-140 hover:bg-[rgb(128_124_116/12%)] hover:text-amber focus-visible:opacity-100',
            starred ? 'text-amber opacity-100' : 'opacity-0 group-hover:opacity-100',
          )}
        >
          <Star size={12} fill={starred ? 'currentColor' : 'none'} />
        </button>
      )}
    </div>
  );
}

function RepoSection({
  id,
  title,
  tasks,
  selectedTaskId,
  favorites,
  closed,
  onToggle,
  onSelectTask,
  onFavorite,
}: {
  id: string;
  title: string;
  tasks: Task[];
  selectedTaskId: string | null;
  favorites: readonly string[];
  closed: boolean;
  onToggle: () => void;
  onSelectTask: (id: string) => void;
  onFavorite?: (id: string) => void;
}) {
  if (tasks.length === 0) return null;
  return (
    <div className="mb-2.5" data-repo-group={id}>
      <button
        type="button"
        onClick={onToggle}
        aria-expanded={!closed}
        className="flex w-full items-center gap-1.5 px-3.5 py-1.5 text-left text-[12px] font-medium text-muted-foreground transition-colors duration-150 ease-[var(--ease-out)] hover:text-foreground"
      >
        <ChevronDown
          size={12}
          className={cn(
            'text-faint transition-transform duration-150 ease-[var(--ease-out)]',
            closed && '-rotate-90',
          )}
        />
        <span className="truncate">{title}</span>
      </button>
      {!closed && (
        <div className="space-y-px">
          {tasks.map((task) => (
            <SessionRow
              key={task.id}
              task={task}
              active={selectedTaskId === task.id}
              starred={favorites.includes(task.id)}
              onSelect={() => onSelectTask(task.id)}
              onFavorite={onFavorite ? () => onFavorite(task.id) : undefined}
            />
          ))}
        </div>
      )}
    </div>
  );
}

export const Sidebar = memo(function Sidebar(props: SidebarProps) {
  const storageKey = organizerKey(props.env);
  return <ScopedSidebar key={storageKey} storageKey={storageKey} {...props} />;
});

function ScopedSidebar({
  env,
  repos,
  tasks,
  selectedTaskId,
  collapsed,
  onSelectTask,
  onOpenSettings,
  onOpenToday,
  onOpenInbox,
  inboxCount,
  storageKey,
}: SidebarProps & { storageKey: string | null }) {
  const [mode, setMode] = useState<SidebarMode>('vela');
  const layoutKey = sidebarLayoutKey(storageKey);
  const [layoutState, setLayoutState] = useState<{ layout: SidebarLayout; notice: string; blocked: boolean }>(() => {
    try {
      return { layout: readSidebarLayout(window.localStorage, layoutKey), notice: '', blocked: false };
    } catch {
      return {
        layout: { width: DEFAULT_SIDEBAR_WIDTH, sections: [] },
        notice: '侧边栏布局读取失败，本次修改不保存。',
        blocked: true,
      };
    }
  });
  const layoutRef = useRef(layoutState.layout);
  layoutRef.current = layoutState.layout;
  const [resizing, setResizing] = useState(false);
  const saveLayout = (next: SidebarLayout) => {
    if (!layoutKey || layoutState.blocked) return;
    try {
      writeSidebarLayout(window.localStorage, layoutKey, next);
    } catch {
      setLayoutState((current) => ({ ...current, notice: '侧边栏布局暂未保存。' }));
    }
  };
  const applyLayout = (next: SidebarLayout) => {
    layoutRef.current = next;
    setLayoutState((current) => ({ ...current, layout: next }));
    saveLayout(next);
  };
  const sectionKey = (sectionId: string) => `${mode}:${sectionId}`;
  const sectionClosed = (sectionId: string) => layoutRef.current.sections.includes(sectionKey(sectionId));
  const toggleSection = (sectionId: string) => {
    applyLayout({
      ...layoutRef.current,
      sections: toggleSidebarSection(layoutRef.current.sections, sectionKey(sectionId)),
    });
  };
  const startResize = (event: PointerEvent<HTMLDivElement>) => {
    event.preventDefault();
    const startX = event.clientX;
    const startWidth = layoutRef.current.width;
    setResizing(true);
    const onMove = (move: globalThis.PointerEvent) => {
      const next = clampSidebarWidth(startWidth + move.clientX - startX);
      layoutRef.current = { ...layoutRef.current, width: next };
      setLayoutState((current) => ({ ...current, layout: layoutRef.current }));
    };
    const onUp = () => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onUp);
      setResizing(false);
      saveLayout(layoutRef.current);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onUp);
  };
  const resizeKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = event.key === 'ArrowLeft' ? -16 : event.key === 'ArrowRight' ? 16 : 0;
    if (step === 0) return;
    event.preventDefault();
    applyLayout({ ...layoutRef.current, width: clampSidebarWidth(layoutRef.current.width + step) });
  };
  const [favoriteState, setFavoriteState] = useState<{ ids: string[]; notice: string; blocked: boolean }>(() => {
    try {
      return { ids: storageKey ? readFavorites(window.localStorage, storageKey) : [], notice: '', blocked: false };
    } catch {
      return { ids: [], notice: '收藏读取失败，暂未保存新收藏。', blocked: true };
    }
  });

  const updateFavorite =
    storageKey && !env?.disconnected && !favoriteState.blocked
      ? (taskId: string) => {
          const ids = toggleFavorite(favoriteState.ids, taskId);
          try {
            window.localStorage.setItem(storageKey, JSON.stringify(ids));
            setFavoriteState({ ids, notice: '', blocked: false });
          } catch {
            setFavoriteState({ ids: favoriteState.ids, notice: '收藏暂未保存。', blocked: false });
          }
        }
      : undefined;

  const navigation = useMemo(() => taskNavigation(tasks, repos, '', ''), [tasks, repos]);
  const byRepo = useMemo(() => organizedTasks(navigation, repos, favoriteState.ids, true),
    [navigation, repos, favoriteState.ids]);
  const byStatus = useMemo(() => organizedTasks(navigation, repos, favoriteState.ids, false),
    [navigation, repos, favoriteState.ids]);
  const sleepingCount = useMemo(() => tasks.filter((task) => taskState(task.state).sleeping).length, [tasks]);
  const reviewHintId = useId();
  const waiting = reviewBacklog(tasks, !!env && !env.disconnected && inboxCount !== undefined);
  const reviewHint = waiting === null ? null : `有 ${waiting} 个会话待审查，可以先处理已有改动。`;

  return (
    <aside
      data-collapsed={collapsed ? 'true' : 'false'}
      data-resizing={resizing ? 'true' : undefined}
      aria-label="会话列表"
      aria-hidden={collapsed || undefined}
      inert={collapsed || undefined}
      className="vela-sidebar relative"
      style={{ '--sidebar-width': `${layoutState.layout.width}px` } as CSSProperties}
    >
      <div className="flex h-full w-full flex-col pt-0.5 pb-2">
        <div className="px-3 pb-3">
          <ModeSegmented
            mode={mode}
            onChange={setMode}
            pendingCount={inboxCount ?? 0}
          />
        </div>

        <div className="scrollbar-thin min-h-0 flex-1 overflow-y-auto pb-2">
          {mode === 'vela' ? (
            <>
              {byRepo.urgent.length > 0 && (
                <RepoSection
                  key={`${mode}-urgent`}
                  id="urgent"
                  title="需要你"
                  tasks={byRepo.urgent}
                  selectedTaskId={selectedTaskId}
                  favorites={favoriteState.ids}
                  closed={sectionClosed('urgent')}
                  onToggle={() => toggleSection('urgent')}
                  onSelectTask={onSelectTask}
                  onFavorite={updateFavorite}
                />
              )}
              {byRepo.favorite.length > 0 && (
                <RepoSection
                  key={`${mode}-favorites`}
                  id="favorites"
                  title="收藏"
                  tasks={byRepo.favorite}
                  selectedTaskId={selectedTaskId}
                  favorites={favoriteState.ids}
                  closed={sectionClosed('favorites')}
                  onToggle={() => toggleSection('favorites')}
                  onSelectTask={onSelectTask}
                  onFavorite={updateFavorite}
                />
              )}
              {byRepo.projects.map((project) => (
                <RepoSection
                  key={`${mode}-${project.id}`}
                  id={project.id}
                  title={project.title}
                  tasks={project.tasks}
                  selectedTaskId={selectedTaskId}
                  favorites={favoriteState.ids}
                  closed={sectionClosed(project.id)}
                  onToggle={() => toggleSection(project.id)}
                  onSelectTask={onSelectTask}
                  onFavorite={updateFavorite}
                />
              ))}
            </>
          ) : (
            <>
              {onOpenInbox && (
                <div className="mx-2 mb-2.5">
                  <button
                    type="button"
                    onClick={onOpenInbox}
                    aria-label="待办收件箱"
                    aria-describedby={reviewHint ? reviewHintId : undefined}
                    className="hover-surface flex w-full items-center gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-[12.5px] font-medium text-muted-foreground hover:text-foreground"
                  >
                    <Inbox size={14} />
                    <span className="flex-1 text-left">待办</span>
                    {inboxCount !== undefined && inboxCount > 0 && (
                      <span className="rounded-full bg-amber-soft px-1.5 py-0.5 text-[11px] leading-none font-semibold text-amber tabular-nums">
                        {inboxCount}
                      </span>
                    )}
                  </button>
                  {reviewHint && <span id={reviewHintId} className="sr-only">{reviewHint}</span>}
                </div>
              )}
              <RepoSection
                key={`${mode}-urgent`}
                id="agent-urgent"
                title="需要你"
                tasks={byStatus.urgent}
                selectedTaskId={selectedTaskId}
                favorites={favoriteState.ids}
                closed={sectionClosed('agent-urgent')}
                onToggle={() => toggleSection('agent-urgent')}
                onSelectTask={onSelectTask}
                onFavorite={updateFavorite}
              />
              <RepoSection
                key={`${mode}-favorites`}
                id="agent-favorites"
                title="收藏"
                tasks={byStatus.favorite}
                selectedTaskId={selectedTaskId}
                favorites={favoriteState.ids}
                closed={sectionClosed('agent-favorites')}
                onToggle={() => toggleSection('agent-favorites')}
                onSelectTask={onSelectTask}
                onFavorite={updateFavorite}
              />
              <RepoSection
                key={`${mode}-running`}
                id="agent-running"
                title="运行中"
                tasks={byStatus.running}
                selectedTaskId={selectedTaskId}
                favorites={favoriteState.ids}
                closed={sectionClosed('agent-running')}
                onToggle={() => toggleSection('agent-running')}
                onSelectTask={onSelectTask}
                onFavorite={updateFavorite}
              />
              <RepoSection
                key={`${mode}-review`}
                id="agent-review"
                title="最近"
                tasks={byStatus.remaining}
                selectedTaskId={selectedTaskId}
                favorites={favoriteState.ids}
                closed={sectionClosed('agent-review')}
                onToggle={() => toggleSection('agent-review')}
                onSelectTask={onSelectTask}
                onFavorite={updateFavorite}
              />
            </>
          )}

          {tasks.length === 0 && (
            <div className="px-4 py-10 text-center text-[12px] text-faint">
              暂无会话
            </div>
          )}
          {favoriteState.notice && (
            <p role="status" className="px-4 pt-2 text-[11px] text-faint">
              {favoriteState.notice}
            </p>
          )}
          {layoutState.notice && (
            <p role="status" className="px-4 pt-2 text-[11px] text-faint">
              {layoutState.notice}
            </p>
          )}
        </div>

        {/* Icon-only minimal footer */}
        <div className="flex shrink-0 items-center justify-between px-3 pt-1">
          <div className="flex items-center gap-0.5">
            <IconTooltip label="今天" side="top">
              <button
                type="button"
                onClick={onOpenToday}
                aria-label="今天"
                className="hover-surface-strong inline-flex h-7 items-center gap-1.5 rounded-[var(--radius-sm)] px-2 text-[11px] font-medium text-muted-foreground hover:text-foreground"
              >
                <Archive size={14} />
                {sleepingCount > 0 && (
                  <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-[rgb(128_124_116/13%)] px-1 text-[11px] leading-none tabular-nums">
                    {sleepingCount}
                  </span>
                )}
              </button>
            </IconTooltip>
            {onOpenInbox && mode === 'vela' && (
              <IconTooltip label="待办收件箱" side="top">
                <button
                  type="button"
                  onClick={onOpenInbox}
                  aria-label="待办收件箱"
                  aria-describedby={reviewHint ? reviewHintId : undefined}
                  className="hover-surface-strong inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground"
                >
                  <Inbox size={14} />
                </button>
                {reviewHint && <span id={reviewHintId} className="sr-only">{reviewHint}</span>}
              </IconTooltip>
            )}
          </div>

          <IconTooltip label="设置" side="top">
            <button
              type="button"
              onClick={onOpenSettings}
              aria-label="设置"
              className="hover-surface-strong inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground"
            >
              <Settings size={15} />
            </button>
          </IconTooltip>
        </div>
      </div>
      {!collapsed && (
        <div
          role="separator"
          aria-orientation="vertical"
          aria-label="调整侧边栏宽度"
          aria-valuenow={layoutState.layout.width}
          aria-valuemin={MIN_SIDEBAR_WIDTH}
          aria-valuemax={MAX_SIDEBAR_WIDTH}
          tabIndex={0}
          onPointerDown={startResize}
          onDoubleClick={() => applyLayout({ ...layoutRef.current, width: DEFAULT_SIDEBAR_WIDTH })}
          onKeyDown={resizeKeyDown}
          className="vela-sidebar-resize absolute top-0 right-0 bottom-0 w-[3px] cursor-col-resize outline-none"
        />
      )}
    </aside>
  );
}
