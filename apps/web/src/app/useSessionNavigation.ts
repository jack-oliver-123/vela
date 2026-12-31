import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api } from '../lib/api';
import {
  launchSession,
  reusablePendingSessionWorkspace,
  rollbackSessionWorkspace,
  type PendingSessionWorkspace,
} from '../lib/sessionLaunch';
import { configPreviewForRepository, readConfigPreview, trustConfigPreview, type ConfigPreviewState } from '../lib/configPreview';
import { inboxTasks, type InboxDestination } from '../lib/taskInbox';
import { canRememberSession, pruneSessions, recentSessionsFor, rememberSession, type SessionVisit } from '../lib/recentSessions';
import { isQuickSwitchEditor, isQuickSwitchShortcut, type QuickSwitchChoice } from '../lib/quickSwitch';
import { syncProvidersForWsl } from '../lib/providerSync';
import { DEFAULT_SIDEBAR_WIDTH, nextNarrowCollapse } from '../lib/sidebarLayout';
import type { Bot } from '../lib/types';
import type { Workspace } from './useSnapshot';
import type { OperationChannel } from './useOperationChannel';

export function useSessionNavigation(
  workspace: Workspace,
  { busy, run }: Pick<OperationChannel, 'busy' | 'run'>,
  loadedKey: string | null,
) {
  const {
    env, tasks, repos, engines, selectedTaskId, selectedTask, setSelectedTaskId, selectedRepoId, setSelectedRepoId,
    selectedEngineId, draftScope, inboxStatus, reloadInbox, refreshAll, setError,
  } = workspace;
  const [preview, setPreview] = useState<ConfigPreviewState | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewReload, setPreviewReload] = useState(0);
  const [initialPromptFailures, setInitialPromptFailures] = useState<Record<string, { text: string; error: string }>>({});
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [botDialog, setBotDialog] = useState<{ open: boolean; bot: Bot | null }>({ open: false, bot: null });
  const [todayOpen, setTodayOpen] = useState(false);
  const [quickSwitchOpen, setQuickSwitchOpen] = useState(false);
  const [recentTrail, setRecentTrail] = useState<readonly SessionVisit[]>([]);
  const [recentIntent, setRecentIntent] = useState<SessionVisit | null>(null);
  const quickSwitchReturnFocus = useRef<HTMLElement | null>(null);
  const [todayText, setTodayText] = useState('');
  const [inboxOpen, setInboxOpen] = useState(false);
  const [reviewNavigation, setReviewNavigation] = useState<{ taskId: string; tab: 'review' | 'verify'; nonce: number } | null>(null);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const sidebarCollapsedRef = useRef(sidebarCollapsed);
  sidebarCollapsedRef.current = sidebarCollapsed;
  const sidebarNarrow = useRef({ autoHidden: false, wasCramped: false });
  const [reviewOpen, setReviewOpen] = useState(false);
  const [homeEpoch, setHomeEpoch] = useState(0);
  // 建任务失败且回滚也失败时留下的会话工作区，下次重试复用（issue #461）。
  const pendingSessionRef = useRef<PendingSessionWorkspace | null>(null);
  const previewRepoId = selectedTaskId ? null : selectedRepoId;
  useEffect(() => {
    const apply = () => {
      const current = sidebarCollapsedRef.current;
      const next = nextNarrowCollapse({
        windowWidth: window.innerWidth,
        sidebarWidth: DEFAULT_SIDEBAR_WIDTH,
        collapsed: current,
        autoHidden: sidebarNarrow.current.autoHidden,
        wasCramped: sidebarNarrow.current.wasCramped,
      });
      sidebarNarrow.current.autoHidden = next.autoHidden;
      sidebarNarrow.current.wasCramped = next.cramped;
      if (next.collapsed !== current) setSidebarCollapsed(next.collapsed);
    };
    apply();
    window.addEventListener('resize', apply);
    return () => window.removeEventListener('resize', apply);
  }, []);
  useEffect(() => {
    const repoId = previewRepoId;
    const repo = repos.find((entry) => entry.id === repoId) ?? null;
    if (!repoId || repo?.isGit === false) {
      setPreview(null);
      setPreviewLoading(false);
      return;
    }
    let cancelled = false;
    setPreviewLoading(true);
    readConfigPreview(repoId, (id) => api.preview(id)).then((state) => {
      if (!cancelled) {
        setPreview(state);
        setPreviewLoading(false);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [previewRepoId, previewReload, env?.home, env?.environment, repos]);

  const rememberScope = inboxStatus === 'ready' ? draftScope : null;
  const recentProject = selectedTask?.repo ?? selectedRepoId;
  const recentIds = useMemo(() => recentSessionsFor(recentTrail, rememberScope, recentProject, tasks),
    [recentTrail, rememberScope, recentProject, tasks]);

  // Only successful loading of an explicitly opened session counts. Polls,
  // WSL/window switches, and cached tasks cannot invent a visit.
  useEffect(() => {
    if (rememberScope) setRecentTrail((trail) => pruneSessions(trail, rememberScope, tasks));
  }, [rememberScope, tasks]);
  useEffect(() => {
    if (!recentIntent) return;
    if (!rememberScope || recentIntent.scope !== rememberScope || recentIntent.id !== selectedTaskId) {
      setRecentIntent(null);
      return;
    }
    if (canRememberSession(recentIntent, rememberScope, selectedTask, loadedKey, true)) {
      setRecentTrail((trail) => rememberSession(trail, recentIntent));
      setRecentIntent(null);
    }
  }, [recentIntent, rememberScope, selectedTaskId, selectedTask, loadedKey]);

  const navigateSession = useCallback((id: string | null, knownRepo?: string, destination: InboxDestination = 'conversation') => {
    if (id && destination !== 'conversation') {
      setReviewOpen(true);
      setSidebarCollapsed(true);
      setReviewNavigation((previous) => ({
        taskId: id, tab: destination, nonce: (previous?.nonce ?? 0) + 1,
      }));
    } else {
      setReviewNavigation(null);
    }
    const repo = knownRepo ?? tasks.find((task) => task.id === id)?.repo;
    setRecentIntent(rememberScope && id && repo ? {scope: rememberScope, repo, id} : null);
    setSelectedTaskId(id);
  }, [tasks, rememberScope, setSelectedTaskId]);

  const newSession = () => {
    setReviewOpen(false);
    setSidebarCollapsed(false);
    setHomeEpoch((value) => value + 1);
    navigateSession(null);
  };

  const toggleReview = () => {
    setReviewOpen((value) => {
      const next = !value;
      if (next) setSidebarCollapsed(true);
      return next;
    });
  };

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.shiftKey || event.altKey) return;
      if (event.key.toLowerCase() !== 'b') return;
      if (event.repeat || event.isComposing || event.keyCode === 229 || event.defaultPrevented) return;
      const focused = document.activeElement;
      if (isQuickSwitchEditor(event.target) || isQuickSwitchEditor(focused)) return;
      if ((focused instanceof Element && focused.closest('[data-quick-switch-approval]')) ||
          document.querySelector('[role="dialog"][data-state="open"]')) return;
      event.preventDefault();
      setSidebarCollapsed((value) => !value);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const register = (path: string) =>
    run(async () => {
      const id = await api.register(path);
      setSelectedRepoId(id);
    });

  const selectedPreviewState = configPreviewForRepository(preview, selectedRepoId);
  const selectedPreview = selectedPreviewState?.status === 'ready' ? selectedPreviewState : null;
  const reloadPreview = () => setPreviewReload((value) => value + 1);
  const trust = () => {
    if (!selectedPreview) return;
    // 摘要已变化被后端拒绝时自动重读预览供用户查看新配置，但不自动信任。
    run(() => trustConfigPreview(selectedPreviewState, (repoId, hash) => api.trust(repoId, hash), reloadPreview));
  };

  const createTask = async (text: string, managed: boolean, baseRef?: string) => {
    const currentEngine = engines.find((entry) => entry.id === selectedEngineId);
    if (!selectedRepoId && currentEngine?.status !== 'verified') {
      setError('引擎未通过准入探针，无法开始任务');
      return false;
    }
    let created = false;
    const sessionScope = env ? `${env.environment}\0${env.home}` : null;
    await run(async () => {
      await syncProvidersForWsl();
      // 对话优先：没有绑定目录时懒建会话工作区，不拿「先加 Git 仓库」挡住第一步。
      let repoId = selectedRepoId;
      const isSessionWorkspace = !repoId;
      if (!repoId) {
        repoId =
          reusablePendingSessionWorkspace(pendingSessionRef.current, sessionScope) ??
          (await api.sessionWorkspace(text.trim().slice(0, 36)));
      }
      const selectedRepo = repos.find((repo) => repo.id === repoId) ?? null;
      // 隔离是安全边界：只有明确为普通文件夹（isGit === false）或新建会话工作区才关闭，
      // 仓库查不到或字段缺失一律按 Git 处理，不静默降级为本地执行。
      const effectiveManaged =
        isSessionWorkspace || selectedRepo?.isGit === false ? false : managed;
      let outcome: Awaited<ReturnType<typeof launchSession>>;
      try {
        outcome = await launchSession(
          () => api.createTask(repoId!, text.slice(0, 36), effectiveManaged, selectedEngineId, effectiveManaged ? baseRef : undefined),
          (id) => api.prompt(id, text),
        );
      } catch (cause) {
        // launchSession 只在建任务失败时抛错：回滚本次会话工作区，
        // 回滚也失败则留待重试复用，不堆孤儿目录与登记行（issue #461）。
        if (isSessionWorkspace) {
          pendingSessionRef.current = await rollbackSessionWorkspace(
            repoId!,
            sessionScope,
            (id) => api.discardSessionWorkspace(id),
          );
        }
        throw cause;
      }
      if (isSessionWorkspace) pendingSessionRef.current = null;
      created = true;
      const failure = outcome.failure;
      if (failure) {
        setInitialPromptFailures((previous) => ({
          ...previous,
          [outcome.id]: { text, error: String(failure.cause) },
        }));
      }
      navigateSession(outcome.id, repoId);
      setReviewOpen(false);
      refreshAll();
    });
    return created;
  };

  const initialPromptFailure = selectedTaskId ? initialPromptFailures[selectedTaskId] : undefined;
  const retryInitialPrompt = (id: string, text: string) =>
    run(async () => {
      try {
        await syncProvidersForWsl();
        await api.prompt(id, text);
        setInitialPromptFailures(({ [id]: _removed, ...rest }) => rest);
      } catch (cause) {
        setInitialPromptFailures((previous) => ({
          ...previous,
          [id]: { text, error: String(cause) },
        }));
      }
    });

  const openToday = useCallback(() =>
    run(async () => {
      setTodayText(await api.today());
      setTodayOpen(true);
    }), [run]);

  const openFromInbox = (taskId: string, destination: InboxDestination) => {
    setInboxOpen(false);
    navigateSession(taskId, undefined, destination);
  };

  const openQuickSwitch = useCallback(() => {
    quickSwitchReturnFocus.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setQuickSwitchOpen(true);
  }, []);

  useEffect(() => {
    if (quickSwitchOpen || settingsOpen || todayOpen || inboxOpen || busy) return;
    const openByShortcut = (event: KeyboardEvent) => {
      const focused = document.activeElement;
      if ((focused instanceof Element && focused.closest('[data-quick-switch-approval]')) ||
          document.querySelector('[role="dialog"][data-state="open"]') ||
          !isQuickSwitchShortcut(event, isQuickSwitchEditor(event.target) || isQuickSwitchEditor(focused))) return;
      event.preventDefault();
      openQuickSwitch();
    };
    window.addEventListener('keydown', openByShortcut);
    return () => window.removeEventListener('keydown', openByShortcut);
  }, [busy, inboxOpen, openQuickSwitch, quickSwitchOpen, settingsOpen, todayOpen]);

  const handleQuickChoice = (choice: QuickSwitchChoice) => {
    setQuickSwitchOpen(false);
    if (choice.kind === 'inbox') {
      setInboxOpen(true);
      reloadInbox();
      return;
    }
    if (choice.kind === 'task') navigateSession(choice.task.id);
    else newSession();
  };

  return {
    navigateSession, newSession, reviewOpen, toggleReview,
    reviewNavigation: reviewNavigation?.taskId === selectedTaskId ? reviewNavigation : undefined,
    initialPromptFailure, retryInitialPrompt,
    sidebar: useMemo(() => ({
      inboxCount: inboxStatus === 'ready' ? inboxTasks(tasks).length : undefined,
      onOpenInbox: () => { setInboxOpen(true); reloadInbox(); },
      collapsed: sidebarCollapsed,
      onToggle: () => {
        sidebarNarrow.current.autoHidden = false;
        setSidebarCollapsed((value) => !value);
      },
      onSelectTask: (id: string | null) => navigateSession(id),
      onOpenQuickSwitch: openQuickSwitch,
      onOpenSettings: () => setSettingsOpen(true),
      onOpenToday: openToday,
    }), [inboxStatus, tasks, reloadInbox, sidebarCollapsed, navigateSession, openQuickSwitch, openToday]),
    bots: {
      openBotChat: (botId: string) => {
        const repo = selectedTask?.repo ?? selectedRepoId;
        if (!repo) {
          setError('请先选择工作目录，再打开 Bot 私聊。');
          return;
        }
        if (busy) return;
        void run(async () => {
          const taskId = await api.botChat(botId, repo);
          navigateSession(taskId, repo);
          setReviewOpen(false);
        });
      },
      delegate: async (botId: string, text: string): Promise<string | null> => {
        const repo = selectedTask?.repo ?? selectedRepoId;
        if (!repo) return '请先选择工作目录，再委派给 Bot。';
        try {
          const taskId = await api.botChat(botId, repo);
          await api.prompt(taskId, text);
          void refreshAll();
          return null;
        } catch (cause) {
          return String(cause);
        }
      },
      openCreate: () => setBotDialog({ open: true, bot: null }),
      openEdit: (bot: Bot) => setBotDialog({ open: true, bot }),
    },
    botDialog: { ...botDialog, onOpenChange: (open: boolean) => setBotDialog((current) => ({ ...current, open })) },
    settings: { open: settingsOpen, onOpenChange: setSettingsOpen },
    today: { open: todayOpen, onOpenChange: setTodayOpen, text: todayText },
    quickSwitch: {
      open: quickSwitchOpen, onOpenChange: setQuickSwitchOpen, onChoose: handleQuickChoice,
      returnFocus: quickSwitchReturnFocus.current, recentIds,
    },
    inbox: { open: inboxOpen, onOpenChange: setInboxOpen, onNavigate: openFromInbox, onRetry: reloadInbox },
    home: {
      preview: selectedPreview, previewLoading,
      previewError: selectedPreviewState?.status === 'failed' ? selectedPreviewState.error : null,
      onReloadPreview: reloadPreview, onRegister: register, onTrust: trust, onCreate: createTask,
      homeEpoch,
    },
  };
}
