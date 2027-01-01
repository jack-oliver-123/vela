import { useEffect, useState } from 'react';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { Activity, GitMerge, ListTodo, Moon, PanelLeftClose, PanelLeftOpen, PanelRight, Plus, Search, Sun } from 'lucide-react';
import type { EnvironmentInfo, Repository, Task } from '../../lib/types';
import { cn } from '../../lib/utils';
import { IconTooltip } from '../ui/tooltip';

interface WindowTitlebarProps {
  env: EnvironmentInfo | null;
  repos: Repository[];
  selectedTask: Task | null;
  sidebarCollapsed: boolean;
  reviewOpen: boolean;
  mergeQueueOpen: boolean;
  observabilityOpen: boolean;
  isDark: boolean;
  onToggleSidebar: () => void;
  onOpenQuickSwitch: () => void;
  onNewSession: () => void;
  onToggleReview: () => void;
  onToggleMergeQueue: () => void;
  onToggleObservability: () => void;
  onToggleTheme: () => void;
  taskLogOpen: boolean;
  runningCount: number;
  onToggleTaskLog: () => void;
}

function getSafeTauriWindow() {
  try {
    if (
      typeof window !== 'undefined' &&
      '__TAURI_INTERNALS__' in window &&
      Boolean(
        (
          window as unknown as {
            __TAURI_INTERNALS__?: { metadata?: { currentWindow?: unknown } };
          }
        ).__TAURI_INTERNALS__?.metadata?.currentWindow,
      )
    ) {
      return getCurrentWindow();
    }
  } catch {
    // Non-Tauri browser preview or minimal IPC test harness.
  }
  return null;
}

export function WindowTitlebar({
  env,
  repos,
  selectedTask,
  sidebarCollapsed,
  reviewOpen,
  mergeQueueOpen,
  observabilityOpen,
  isDark,
  onToggleSidebar,
  onOpenQuickSwitch,
  onNewSession,
  onToggleReview,
  onToggleMergeQueue,
  onToggleObservability,
  onToggleTheme,
  taskLogOpen,
  runningCount,
  onToggleTaskLog,
}: WindowTitlebarProps) {
  const repo = selectedTask ? repos.find((item) => item.id === selectedTask.repo) : null;
  const showEnvBadge = Boolean(env?.environment || env?.disconnected);
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    const win = getSafeTauriWindow();
    if (!win) return;
    let disposed = false;
    let unlisten: (() => void) | null = null;

    const sync = () => {
      void win.isMaximized().then((next) => {
        if (!disposed) setMaximized(next);
      }).catch(() => {});
    };

    sync();
    void win.onResized(sync).then((dispose) => {
      if (disposed) dispose();
      else unlisten = dispose;
    }).catch(() => {});

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const reportWindowError = (action: string) => (error: unknown) => {
    console.warn(`窗口操作失败：${action}`, error);
  };
  const minimizeWindow = () => {
    void getSafeTauriWindow()?.minimize().catch(reportWindowError('最小化'));
  };
  const toggleMaximizeWindow = () => {
    void getSafeTauriWindow()?.toggleMaximize().catch(reportWindowError('最大化'));
  };
  const closeWindow = () => {
    void getSafeTauriWindow()?.close().catch(reportWindowError('关闭'));
  };

  return (
    <header
      data-tauri-drag-region="deep"
      className="drag-region relative z-10 grid h-11 shrink-0 grid-cols-[1fr_auto_1fr] items-center pl-2.5 pr-0 select-none"
    >
      <div className="no-drag flex min-w-0 items-center gap-0.5">
        <IconTooltip label={sidebarCollapsed ? '展开侧栏' : '收起侧栏'} shortcut="Ctrl+B">
          <button
            type="button"
            onClick={onToggleSidebar}
            aria-label={sidebarCollapsed ? '展开侧栏' : '收起侧栏'}
            className="hover-surface-strong inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground"
          >
            {sidebarCollapsed ? <PanelLeftOpen size={15} /> : <PanelLeftClose size={15} />}
          </button>
        </IconTooltip>

        <IconTooltip label="快速切换" shortcut="Ctrl+K">
          <button
            type="button"
            onClick={onOpenQuickSwitch}
            aria-label="快速切换"
            aria-keyshortcuts="Control+K Meta+K"
            className="hover-surface-strong inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground"
          >
            <Search size={15} />
          </button>
        </IconTooltip>

        <IconTooltip label="新建会话">
          <button
            type="button"
            onClick={onNewSession}
            aria-label="新建会话"
            className="hover-surface-strong inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground"
          >
            <Plus size={15} />
          </button>
        </IconTooltip>
      </div>

      <div
        className="flex h-full min-w-0 items-center justify-center truncate px-3 text-[12px] font-medium tracking-[-0.005em] text-muted-foreground"
        title={selectedTask ? `${repo?.name ?? selectedTask.repo} / ${selectedTask.branch || 'local'}` : undefined}
      >
        {selectedTask ? (
          <>
            <span className="pointer-events-none shrink-0">{repo?.name ?? selectedTask.repo}</span>
            <span className="pointer-events-none mx-1.5 text-faint">/</span>
            <span className="pointer-events-none truncate font-mono text-[11px] text-foreground">
              {selectedTask.branch || 'local'}
            </span>
          </>
        ) : (
          <span className="pointer-events-none">Vela</span>
        )}
      </div>

      <div className="no-drag flex h-full min-w-0 items-center justify-end">
        <div className="flex items-center gap-1 pr-1.5">
          {showEnvBadge && (
            <span
              className={cn(
                'mr-0.5 inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 text-[11px] font-medium',
                env?.disconnected
                  ? 'bg-danger-soft text-danger'
                  : 'bg-muted text-muted-foreground',
              )}
            >
              <span
                className={cn(
                  'status-dot',
                  env?.disconnected ? 'bg-danger' : 'bg-success',
                )}
              />
              <span className="max-w-32 truncate">
                {env?.disconnected ? '已断开' : `WSL · ${env?.environment}`}
              </span>
            </span>
          )}

          {selectedTask && (
            <IconTooltip label="分屏 Diff">
              <button
                type="button"
                onClick={onToggleReview}
                aria-label="审查面板"
                aria-expanded={reviewOpen}
                className={cn(
                  'hover-surface-strong inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground',
                  reviewOpen && 'bg-active text-foreground',
                )}
              >
                <PanelRight size={15} />
              </button>
            </IconTooltip>
          )}

          <IconTooltip label="任务日志">
            <button
              type="button"
              onClick={onToggleTaskLog}
              aria-label="任务日志"
              aria-expanded={taskLogOpen}
              aria-controls={taskLogOpen ? 'agent-task-log' : undefined}
              className={cn(
                'hover-surface-strong relative inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground',
                taskLogOpen && 'bg-active text-foreground',
              )}
            >
              <ListTodo size={15} />
              {runningCount > 0 && (
                <span className="absolute -top-0.5 -right-0.5 inline-flex h-3.5 min-w-3.5 items-center justify-center rounded-full bg-info px-0.5 text-[9px] leading-none font-semibold text-white tabular-nums">
                  {runningCount}
                </span>
              )}
            </button>
          </IconTooltip>

          <IconTooltip label="合并队列">
            <button
              type="button"
              onClick={onToggleMergeQueue}
              aria-label="合并队列"
              aria-pressed={mergeQueueOpen}
              className={cn(
                'hover-surface-strong inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground',
                mergeQueueOpen && 'bg-active text-foreground',
              )}
            >
              <GitMerge size={15} />
            </button>
          </IconTooltip>

          <IconTooltip label="运行概览">
            <button
              type="button"
              onClick={onToggleObservability}
              aria-label="运行概览"
              aria-expanded={observabilityOpen}
              className={cn(
                'hover-surface-strong inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground',
                observabilityOpen && 'bg-active text-foreground',
              )}
            >
              <Activity size={15} />
            </button>
          </IconTooltip>

          <IconTooltip label={isDark ? '浅色外观' : '深色外观'}>
            <button
              type="button"
              onClick={onToggleTheme}
              aria-label="切换主题"
              className="hover-surface-strong inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground"
            >
              {isDark ? <Sun size={14} /> : <Moon size={14} />}
            </button>
          </IconTooltip>
        </div>

        {/* Integrated Windows 11 caption controls */}
        <div className="flex h-full items-stretch">
          <button
            type="button"
            tabIndex={-1}
            aria-label="最小化窗口"
            onClick={minimizeWindow}
            className="inline-flex w-11 items-center justify-center rounded-none text-muted-foreground transition-colors duration-120 hover:bg-[rgb(128_124_116/14%)] hover:text-foreground active:scale-100"
          >
            <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1.1">
              <path d="M1 5h8" />
            </svg>
          </button>
          <button
            type="button"
            tabIndex={-1}
            aria-label={maximized ? '还原窗口' : '最大化窗口'}
            onClick={toggleMaximizeWindow}
            className="inline-flex w-11 items-center justify-center rounded-none text-muted-foreground transition-colors duration-120 hover:bg-[rgb(128_124_116/14%)] hover:text-foreground active:scale-100"
          >
            {maximized ? (
              <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1.05">
                <path d="M3 2.5V1.5h5.5V7H7.5" />
                <rect x="1.5" y="3" width="5.5" height="5.5" rx="0.6" />
              </svg>
            ) : (
              <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1.05">
                <rect x="1.5" y="1.5" width="7" height="7" rx="0.6" />
              </svg>
            )}
          </button>
          <button
            type="button"
            tabIndex={-1}
            aria-label="关闭窗口"
            onClick={closeWindow}
            className="inline-flex w-11 items-center justify-center rounded-none text-muted-foreground transition-colors duration-120 hover:bg-[#c42b1c] hover:text-white active:scale-100"
          >
            <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1.15" strokeLinecap="round">
              <path d="m1.8 1.8 6.4 6.4M8.2 1.8l-6.4 6.4" />
            </svg>
          </button>
        </div>
      </div>
    </header>
  );
}
