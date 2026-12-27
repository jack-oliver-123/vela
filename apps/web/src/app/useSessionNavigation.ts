import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api } from '../lib/api';
import { launchSession, NEED_REPO_TO_START } from '../lib/sessionLaunch';
import { configPreviewForRepository, readConfigPreview, trustConfigPreview, type ConfigPreviewState } from '../lib/configPreview';
import { inboxTasks, type InboxDestination } from '../lib/taskInbox';
import { canRememberSession, pruneSessions, recentSessionsFor, rememberSession, type SessionVisit } from '../lib/recentSessions';
import { isQuickSwitchEditor, isQuickSwitchShortcut, type QuickSwitchChoice } from '../lib/quickSwitch';
import type { Workspace } from './useSnapshot';
import type { OperationChannel } from './useOperationChannel';

export function useSessionNavigation(
  workspace: Workspace,
  { busy, run }: Pick<OperationChannel, 'busy' | 'run'>,
  loadedKey: string | null,
) {
  const {
    env, tasks, selectedTaskId, selectedTask, setSelectedTaskId, selectedRepoId, setSelectedRepoId,
    selectedEngineId, draftScope, inboxStatus, reloadInbox, setError,
  } = workspace;
  const [preview, setPreview] = useState<ConfigPreviewState | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewReload, setPreviewReload] = useState(0);
  const [initialPromptFailures, setInitialPromptFailures] = useState<Record<string, { text: string; error: string }>>({});
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [todayOpen, setTodayOpen] = useState(false);
  const [quickSwitchOpen, setQuickSwitchOpen] = useState(false);
  const [recentTrail, setRecentTrail] = useState<readonly SessionVisit[]>([]);
  const [recentIntent, setRecentIntent] = useState<SessionVisit | null>(null);
  const quickSwitchReturnFocus = useRef<HTMLElement | null>(null);
  const [todayText, setTodayText] = useState('');
  const [inboxOpen, setInboxOpen] = useState(false);
  const [reviewNavigation, setReviewNavigation] = useState<{ taskId: string; tab: 'review' | 'verify'; nonce: number } | null>(null);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [reviewOpen, setReviewOpen] = useState(false);
  const [homeEpoch, setHomeEpoch] = useState(0);
  const previewRepoId = selectedTaskId ? null : selectedRepoId;
  useEffect(() => {
    const repoId = previewRepoId;
    if (!repoId) {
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
  }, [previewRepoId, previewReload, env?.home, env?.environment]);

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
    if (!selectedRepoId) {
      setError(NEED_REPO_TO_START);
      return false;
    }
    let created = false;
    await run(async () => {
      const outcome = await launchSession(
        () => api.createTask(selectedRepoId, text.slice(0, 36), managed, selectedEngineId, baseRef),
        (id) => api.prompt(id, text),
      );
      created = true;
      const failure = outcome.failure;
      if (failure) {
        setInitialPromptFailures((previous) => ({
          ...previous,
          [outcome.id]: { text, error: String(failure.cause) },
        }));
      }
      navigateSession(outcome.id, selectedRepoId);
      setReviewOpen(false);
    });
    return created;
  };

  const initialPromptFailure = selectedTaskId ? initialPromptFailures[selectedTaskId] : undefined;
  const retryInitialPrompt = (id: string, text: string) =>
    run(async () => {
      try {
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
      onToggle: () => setSidebarCollapsed((value) => !value),
      onSelectTask: (id: string | null) => navigateSession(id),
      onOpenQuickSwitch: openQuickSwitch,
      onOpenSettings: () => setSettingsOpen(true),
      onOpenToday: openToday,
    }), [inboxStatus, tasks, reloadInbox, sidebarCollapsed, navigateSession, openQuickSwitch, openToday]),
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
