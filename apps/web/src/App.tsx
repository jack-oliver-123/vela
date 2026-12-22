import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { listen } from '@tauri-apps/api/event';
import { X } from 'lucide-react';
import { api } from './lib/api';
import { launchSession } from './lib/sessionLaunch';
import { configPreviewForRepository, readConfigPreview, trustConfigPreview, type ConfigPreviewState } from './lib/configPreview';
import { refreshUnconfirmedMessage, retryRefreshOnly, runOperationThenRefresh, type RefreshOutcome } from './lib/operationSync';
import { OperationGate } from './lib/operationFlight';
import { RevisionPollWatch } from './lib/connectionWatch';
import { inboxTasks, type InboxDestination } from './lib/taskInbox';
import { missingTaskView, retainedTaskSelection, type SnapshotStatus } from './lib/taskNavigation';
import { canRememberSession, pruneSessions, recentSessionsFor, rememberSession, type SessionVisit } from './lib/recentSessions';
import { isQuickSwitchEditor, isQuickSwitchShortcut, type QuickSwitchChoice } from './lib/quickSwitch';
import { applyEvents, applyMemoryCandidate, emptyTranscript } from './lib/transcript';
import { handoffTargets as sameProjectHandoffTargets, sessionDraftKey, sessionDraftScope, SessionDraftStore, type HandoffPlacement } from './lib/sessionHandoff';
import type {
  Engine,
  EnvironmentInfo,
  McpServer,
  McpTemplate,
  Repository,
  Task,
  TranscriptRow,
  TranscriptState,
} from './lib/types';
import { ChatView } from './components/ChatView';
import { HomeView } from './components/HomeView';
import { ReviewView } from './components/ReviewView';
import { ReviewSplit } from './components/ReviewSplit';
import { SettingsDialog } from './components/SettingsDialog';
import { Sidebar } from './components/Sidebar';
import { TaskInbox } from './components/TaskInbox';
import { QuickSwitch } from './components/QuickSwitch';
import { Button } from './components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from './components/ui/dialog';

const emptyTaskTranscript = emptyTranscript();

export default function App() {
  const [env, setEnv] = useState<EnvironmentInfo | null>(null);
  const [repos, setRepos] = useState<Repository[]>([]);
  const [tasks, setTasks] = useState<Task[]>([]);
  const [sessionDrafts] = useState(() => new SessionDraftStore());
  useSyncExternalStore(sessionDrafts.subscribe, sessionDrafts.snapshot);
  const [engines, setEngines] = useState<Engine[]>([]);
  const [mcps, setMcps] = useState<McpServer[]>([]);
  const [templates, setTemplates] = useState<McpTemplate[]>([]);
  const [selectedRepoId, setSelectedRepoId] = useState<string | null>(null);
  const [selectedEngineId, setSelectedEngineId] = useState('vela-builtin');
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const [transcriptSnapshot, setTranscriptSnapshot] = useState<{
    taskKey: string;
    state: TranscriptState;
  } | null>(null);
  const [preview, setPreview] = useState<ConfigPreviewState | null>(null);
  const [previewLoading, setPreviewLoading] = useState(false);
  const [previewReload, setPreviewReload] = useState(0);
  const [initialPromptFailures, setInitialPromptFailures] = useState<Record<string, { text: string; error: string }>>({});
  const [error, setError] = useState('');
  const [syncError, setSyncError] = useState('');
  const [busy, setBusy] = useState(false);
  // 同步防重入门：busy state 的禁用要等重渲染，连点时以此为准（issue #90）。
  const [operationGate] = useState(() => new OperationGate());
  const [lockedApprovals, setLockedApprovals] = useState<ReadonlySet<string>>(new Set());
  const [lifecycleBusy, setLifecycleBusy] = useState(false);
  const lifecycleFlight = useRef(false);
  const [lifecycleError, setLifecycleError] = useState<{key: string; text: string; refresh: boolean} | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [todayOpen, setTodayOpen] = useState(false);
  const [quickSwitchOpen, setQuickSwitchOpen] = useState(false);
  const [recentTrail, setRecentTrail] = useState<readonly SessionVisit[]>([]);
  const [recentIntent, setRecentIntent] = useState<SessionVisit | null>(null);
  const quickSwitchReturnFocus = useRef<HTMLElement | null>(null);
  const [todayText, setTodayText] = useState('');
  const [inboxOpen, setInboxOpen] = useState(false);
  const [inboxStatus, setInboxStatus] = useState<'loading' | 'ready' | 'unavailable'>('loading');
  const [reviewNavigation, setReviewNavigation] = useState<{ taskId: string; tab: 'review' | 'verify'; nonce: number } | null>(null);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [reviewOpen, setReviewOpen] = useState(true);
  const [refreshTick, setRefreshTick] = useState(0);
  // 最近一次快照刷新结果：选中任务不在列表时区分载入中与载入失败（issue #102）。
  const [snapshotStatus, setSnapshotStatus] = useState<SnapshotStatus>('loading');

  const transcriptRef = useRef(transcriptSnapshot);
  const transcriptTaskKeyRef = useRef<string | null>(null);
  const revisionRef = useRef<number | null>(null);
  // refreshAll 自己产生的错误文案：后续刷新成功时只清掉这一条，
  // 不误清操作等其他来源刚产生的错误（issue #94）。
  const refreshErrorRef = useRef('');
  const snapshotRequest = useRef(0);
  const refreshedRequest = useRef(0);
  const selectedRepoRef = useRef<string | null>(null);

  const draftScope = sessionDraftScope(env);
  const transcriptTaskKey = draftScope && selectedTaskId ? JSON.stringify([draftScope, selectedTaskId]) : null;

  transcriptRef.current = transcriptSnapshot;
  transcriptTaskKeyRef.current = transcriptTaskKey;
  selectedRepoRef.current = selectedRepoId;

  const refreshAll = useCallback(async (reportError = true): Promise<RefreshOutcome> => {
    const request = ++snapshotRequest.current;
    setSnapshotStatus('loading');
    // 被更新请求取代时，若更新请求已成功刷新，旧请求同样视为已确认。
    const supersededOutcome = (): RefreshOutcome =>
      refreshedRequest.current > request ? { status: 'refreshed' } : { status: 'superseded' };
    try {
      const {
        environment,
        repositories,
        tasks: taskList,
        engines: engineList,
        mcpServers: mcpList,
        mcpTemplates: templateList,
      } = await api.snapshot();
      if (snapshotRequest.current !== request) return supersededOutcome();
      setSnapshotStatus(environment.disconnected ? 'failed' : 'ready');
      setEnv(environment);
      setInboxStatus(environment.disconnected ? 'unavailable' : 'ready');
      setRepos(repositories);
      setTasks(taskList);
      setSelectedTaskId((current) =>
        retainedTaskSelection(current, taskList, environment.disconnected));
      setEngines(engineList);
      setMcps(mcpList);
      setTemplates(templateList);
      setSelectedRepoId((current) =>
        current && repositories.some((repo) => repo.id === current)
          ? current
          : (repositories[0]?.id ?? null),
      );
      setSelectedEngineId((current) =>
        engineList.some((engine) => engine.id === current)
          ? current
          : (engineList.find((engine) => engine.id === 'vela-builtin')?.id ??
            engineList[0]?.id ??
            'vela-builtin'),
      );
      setRefreshTick((value) => value + 1);
      if (environment.disconnected) return { status: 'failed' };
      refreshedRequest.current = request;
      setSyncError('');
      const staleRefreshError = refreshErrorRef.current;
      if (staleRefreshError) {
        refreshErrorRef.current = '';
        setError((current) => (current === staleRefreshError ? '' : current));
      }
      return { status: 'refreshed' };
    } catch (cause) {
      if (snapshotRequest.current !== request) return supersededOutcome();
      setSnapshotStatus('failed');
      setInboxStatus('unavailable');
      if (reportError) {
        const message = String(cause);
        refreshErrorRef.current = message;
        setError(message);
      }
      return { status: 'failed', cause };
    }
  }, []);

  useEffect(() => {
    refreshAll();
    let dispose: (() => void) | null = null;
    let cancelled = false;
    listen<number>('vela://changed', () => {
      refreshAll();
    })
      .then((unlisten) => {
        // cleanup 先于 Promise resolve 时立即退订，不泄漏监听。
        if (cancelled) unlisten();
        else dispose = unlisten;
      })
      .catch((cause) => {
        if (!cancelled) {
          setSyncError(`实时更新监听失败，界面将靠轮询更新：${String(cause)}`);
        }
      });
    const watch = new RevisionPollWatch();
    const timer = window.setInterval(async () => {
      try {
        const revision = await api.revision();
        const recovering = watch.recordSuccess();
        if (recovering || revisionRef.current !== revision) {
          revisionRef.current = revision;
          refreshAll();
        }
      } catch (cause) {
        // 连续失败判定断连后置 unavailable 并提示，不再静默吞掉；
        // 单次抖动不打扰，恢复时由 recordSuccess 触发刷新确认。
        const message = watch.recordFailure(cause);
        if (message) {
          setInboxStatus('unavailable');
          setSyncError(message);
        }
      }
    }, 1200);
    return () => {
      cancelled = true;
      dispose?.();
      window.clearInterval(timer);
    };
  }, [refreshAll]);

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

  useEffect(() => {
    const taskId = selectedTaskId;
    const taskKey = transcriptTaskKey;
    if (!taskId || !taskKey) {
      setTranscriptSnapshot(null);
      return;
    }
    const previous = transcriptRef.current;
    const cursor = previous?.taskKey === taskKey ? previous.state.cursor : 0;
    let cancelled = false;
    api
      .events(taskId, cursor)
      .then((events) => {
        if (cancelled) return;
        setTranscriptSnapshot((current) => ({
          taskKey,
          state: applyEvents(current?.taskKey === taskKey ? current.state : emptyTranscript(), taskId, events),
        }));
      })
      .catch((cause) => {
        if (!cancelled) setError(String(cause));
      });
    return () => {
      cancelled = true;
    };
  }, [selectedTaskId, transcriptTaskKey, refreshTick]);

  const transcript = transcriptSnapshot?.taskKey === transcriptTaskKey
    ? transcriptSnapshot.state
    : emptyTaskTranscript;
  const memoryCandidateKey = transcript.task === selectedTaskId
    ? transcript.rows
        .filter((row): row is Extract<TranscriptRow, { kind: 'memory' }> => row.kind === 'memory')
        .map((row) => row.turnId)
        .join('\n')
    : '';
  const selectedTask = tasks.find((task) => task.id === selectedTaskId) ?? null;
  // Candidate bodies live only in Core; re-read them for the current env and task.
  useEffect(() => {
    const taskId = selectedTaskId;
    const taskKey = transcriptTaskKey;
    if (!taskId || !taskKey || !memoryCandidateKey) return;
    const snapshot = transcriptRef.current;
    if (!snapshot || snapshot.taskKey !== taskKey || snapshot.state.task !== taskId) return;
    const turns = snapshot.state.rows
      .filter((row): row is Extract<TranscriptRow, { kind: 'memory' }> => row.kind === 'memory')
      .map((row) => row.turnId);
    let cancelled = false;
    for (const turnId of turns) {
      api
        .memoryCandidate(taskId, turnId)
        .then((text) => {
          if (cancelled) return;
          setTranscriptSnapshot((current) => {
            if (!current || current.taskKey !== taskKey || current.state.task !== taskId) return current;
            const nextState = applyMemoryCandidate(current.state, taskId, turnId, text);
            return nextState === current.state ? current : { taskKey, state: nextState };
          });
        })
        .catch((cause) => {
          if (!cancelled && transcriptTaskKeyRef.current === taskKey) setError(String(cause));
        });
    }
    return () => {
      cancelled = true;
    };
  }, [selectedTaskId, transcriptTaskKey, refreshTick, memoryCandidateKey]);

  // 审批内容预览只驻内存：卡片出现后单独取，取不到（旧 WSL 核心等）
  // 就只显示事件里的哈希/大小元数据（issue #95）。
  const [approvalPreview, setApprovalPreview] = useState<{ request: string; preview: string } | null>(null);
  const pendingApprovalRequest = transcript.approval?.request;
  useEffect(() => {
    if (!selectedTaskId || !pendingApprovalRequest) {
      setApprovalPreview(null);
      return;
    }
    let cancelled = false;
    api.pendingApproval(selectedTaskId)
      .then((pending) => {
        if (cancelled) return;
        setApprovalPreview(
          pending?.request === pendingApprovalRequest && pending.detail?.preview !== undefined
            ? { request: pending.request, preview: pending.detail.preview }
            : null,
        );
      })
      .catch(() => {
        if (!cancelled) setApprovalPreview(null);
      });
    return () => {
      cancelled = true;
    };
  }, [selectedTaskId, pendingApprovalRequest, refreshTick]);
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
    if (canRememberSession(recentIntent, rememberScope, selectedTask, transcriptSnapshot?.taskKey ?? null, true)) {
      setRecentTrail((trail) => rememberSession(trail, recentIntent));
      setRecentIntent(null);
    }
  }, [recentIntent, rememberScope, selectedTaskId, selectedTask, transcriptSnapshot]);

  function navigateSession(id: string | null, knownRepo?: string) {
    const repo = knownRepo ?? tasks.find((task) => task.id === id)?.repo;
    setRecentIntent(rememberScope && id && repo ? {scope: rememberScope, repo, id} : null);
    setSelectedTaskId(id);
  }

  const composeKey = draftScope && selectedTask ? sessionDraftKey(draftScope, selectedTask) : null;
  const composer = sessionDrafts.read(composeKey);
  const draftAvailable = composeKey !== null;
  const handoffAvailable = draftAvailable && inboxStatus === 'ready';
  const inlineReviewScope = composeKey && selectedTask ? JSON.stringify([composeKey, selectedTask.path]) : null;
  const reviewPlacement = composeKey && handoffAvailable && !busy
    ? {
      revision: composer.revision,
      hasText: composer.text !== '',
      apply: (revision: number, text: string, append: boolean) => sessionDrafts.placeReview(composeKey, revision, text, append),
    }
    : undefined;
  const targets = handoffAvailable && selectedTask ? sameProjectHandoffTargets(selectedTask, tasks) : [];

  const lifecycleAvailable = !!inlineReviewScope && inboxStatus === 'ready' && !busy && !lifecycleBusy;
  const currentLifecycleError = lifecycleError?.key === inlineReviewScope ? lifecycleError : null;

  async function changeLifecycle(action: 'sleep' | 'wake' | 'refresh') {
    const key = inlineReviewScope;
    if (!key || !selectedTask || operationGate.busy || lifecycleFlight.current) return;
    if (action === 'refresh') {
      if (!currentLifecycleError?.refresh) return;
    } else if (!lifecycleAvailable) {
      return;
    }
    lifecycleFlight.current = true;
    setLifecycleBusy(true);
    setLifecycleError(null);
    try {
      if (action === 'sleep') await api.sleep(selectedTask.id);
      if (action === 'wake') await api.wake(selectedTask.id);
      if ((await refreshAll(false)).status === 'failed') {
        setLifecycleError({key, text:'暂时无法确认任务状态。请重新读取任务。', refresh:true});
      }
    } catch (cause) {
      setLifecycleError({key, text: String(cause), refresh:false});
    } finally {
      lifecycleFlight.current = false;
      setLifecycleBusy(false);
    }
  }


  const readHandoffTarget = (id: string) => {
    const task = targets.find((candidate) => candidate.id === id);
    if (!draftScope || !task) return null;
    const draft = sessionDrafts.read(sessionDraftKey(draftScope, task));
    return { revision: draft.revision, hasText: draft.text !== '' };
  };

  const applyHandoff = ({targetId, text, revision, append}: HandoffPlacement) => {
    const target = targets.find((candidate) => candidate.id === targetId);
    if (!draftScope || !target || busy) return false;
    if (!sessionDrafts.placeHandoff(sessionDraftKey(draftScope, target), revision, text, append)) return false;
    setReviewNavigation(null);
    navigateSession(targetId, target.repo);
    return true;
  };

  // 单飞：已有操作（或休眠/唤醒）在飞时并发调用直接被拒绝并返回 false，
  // 不排队、不重发；只有占用通道的操作才能在 finally 清掉 busy，
  // 不会出现先结束者提前解锁、另一操作仍在飞的情况（issue #90）。
  const run = useCallback(
    async (action: () => Promise<void>, after?: () => void) => {
      if (lifecycleFlight.current || !operationGate.tryBegin()) return false;
      setBusy(true);
      try {
        const outcome = await runOperationThenRefresh(action, after, () => refreshAll(false));
        if (outcome.status === 'action-failed') {
          setError(String(outcome.cause));
          return false;
        }
        setError('');
        if (outcome.status === 'refresh-unconfirmed') {
          setSyncError(refreshUnconfirmedMessage(outcome.cause));
        }
        // refreshed 时不在此清除 syncError：成功刷新已在 refreshAll 内清除，
        // 此后再出现的提示属于更新的操作，旧请求的完成事件不得清掉它。
        return true;
      } finally {
        operationGate.end();
        setBusy(false);
      }
    },
    [operationGate, refreshAll],
  );

  const retrySyncRefresh = useCallback(async () => {
    if (lifecycleFlight.current || !operationGate.tryBegin()) return;
    setBusy(true);
    try {
      const outcome = await retryRefreshOnly(() => refreshAll(false));
      // refreshed 时提示已由 refreshAll 在成功当刻清除，不在此重复清除，
      // 以免清掉更新操作刚产生的提示。
      if (outcome.status === 'failed') {
        setSyncError(refreshUnconfirmedMessage(outcome.cause));
      }
      // superseded：保留提示，更新请求的成功刷新会清除它。
    } finally {
      operationGate.end();
      setBusy(false);
    }
  }, [operationGate, refreshAll]);

  // 审批决定发出即锁定该 request：成功后即使刷新未确认、旧卡仍在，
  // 也不得再发第二次决定；失败或调用被拒（返回 false）时解锁允许重试。
  const lockApproval = useCallback((request: string) => {
    if (!operationGate.tryLockApproval(request)) return false;
    setLockedApprovals(operationGate.lockedApprovalRequests());
    return true;
  }, [operationGate]);
  const unlockApproval = useCallback((request: string) => {
    operationGate.unlockApproval(request);
    setLockedApprovals(operationGate.lockedApprovalRequests());
  }, [operationGate]);
  const decideApproval = useCallback((request: string, choice: string) => {
    if (!lockApproval(request)) return;
    void run(() => api.decide(request, choice)).then((sent) => {
      if (!sent) unlockApproval(request);
    });
  }, [lockApproval, run, unlockApproval]);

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
    if (!selectedRepoId) return false;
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
      setReviewOpen(true);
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

  const openToday = () =>
    run(async () => {
      setTodayText(await api.today());
      setTodayOpen(true);
    });

  const reloadInbox = () => {
    setInboxStatus('loading');
    void refreshAll();
  };

  const openFromInbox = (taskId: string, destination: InboxDestination) => {
    setInboxOpen(false);
    navigateSession(taskId);
    if (destination !== 'conversation') {
      setReviewOpen(true);
      setReviewNavigation((previous) => ({
        taskId, tab: destination, nonce: (previous?.nonce ?? 0) + 1,
      }));
    } else {
      setReviewNavigation(null);
    }
  };

  // These optional interfaces are provided by the independent organizer and delivery branches.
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
    setReviewNavigation(null);
    navigateSession(choice.kind === 'task' ? choice.task.id : null);
  };

  const sidebarInboxProps = {
    inboxCount: inboxStatus === 'ready' ? inboxTasks(tasks).length : undefined,
    onOpenInbox: () => { setInboxOpen(true); reloadInbox(); },
  };
  const reviewInboxProps = {
    navigation: reviewNavigation?.taskId === selectedTaskId ? reviewNavigation ?? undefined : undefined,
  };

  return (
    <div className="flex h-full min-h-0 overflow-hidden bg-background text-foreground">
      <Sidebar
        {...sidebarInboxProps}
        env={env}
        repos={repos}
        tasks={tasks}
        selectedTaskId={selectedTaskId}
        collapsed={sidebarCollapsed}
        onToggle={() => setSidebarCollapsed((value) => !value)}
        onSelectTask={(id) => { setReviewNavigation(null); navigateSession(id); }}
        onOpenQuickSwitch={openQuickSwitch}
        onOpenSettings={() => setSettingsOpen(true)}
        onOpenToday={openToday}
      />

      {selectedTask ? (
        <ReviewSplit
          conversation={<div className="flex min-h-0 min-w-0 flex-1 flex-col" data-quick-switch-approval={transcript.approval ? true : undefined}>
            {initialPromptFailure && (
              <div role="alert" className="flex shrink-0 items-center gap-3 border-b border-danger-border bg-danger-soft px-4 py-2 text-xs text-danger">
                <span className="min-w-0 flex-1 break-words">会话已创建，首轮未启动：{initialPromptFailure.error}</span>
                <Button size="sm" disabled={busy} onClick={() => retryInitialPrompt(selectedTask.id, initialPromptFailure.text)}>重试发送</Button>
              </div>
            )}
            <ChatView
              key={composeKey ?? selectedTask.id}
              task={selectedTask}
              transcript={transcript}
              busy={busy || lifecycleBusy}
              approvalLocked={!!transcript.approval && lockedApprovals.has(transcript.approval.request)}
              approvalPreview={approvalPreview}
              reviewOpen={reviewOpen}
              text={composer.text}
              draftAvailable={draftAvailable}
              undoHandoffAvailable={composer.beforeHandoff !== undefined}
              undoReviewAvailable={composer.beforeReview !== undefined}
              draftRevision={composer.revision}
              approvalReply={!!composer.approvalReply}
              onChangeText={(text, reply) => composeKey ? sessionDrafts.set(composeKey, text, reply) : 0}
              onApprovalText={(turn, request, text) => {
                if (!composeKey || busy || lifecycleBusy) return;
                if (lockedApprovals.has(request)) {
                  setError('审批已失效');
                  return;
                }
                const current = sessionDrafts.read(composeKey);
                const snapshot = transcriptRef.current;
                const card = snapshot?.state.approval;
                if (selectedTask.engine !== 'vela-builtin' || snapshot?.taskKey !== transcriptTaskKey ||
                    snapshot?.state.task !== selectedTask.id || card?.task !== selectedTask.id ||
                    card.turnId !== turn || card.request !== request || !card.callId ||
                    !current.approvalReply || current.text !== text || current.revision !== composer.revision) {
                  setError('审批已失效');
                  return;
                }
                if (!lockApproval(request)) {
                  setError('审批已失效');
                  return;
                }
                void run(
                  () => api.decideBuiltinChat(selectedTask.id, turn, request, text),
                  () => sessionDrafts.clearIfUnchanged(composeKey, current.revision),
                ).then((sent) => {
                  if (!sent) unlockApproval(request);
                });
              }}
              onUndoHandoff={() => { if (composeKey && draftAvailable) sessionDrafts.undoHandoff(composeKey); }}
              onUndoReview={() => { if (composeKey && draftAvailable) sessionDrafts.undoReview(composeKey); }}
              handoffAvailable={handoffAvailable}
              handoffTargets={targets}
              readHandoffTarget={readHandoffTarget}
              onApplyHandoff={applyHandoff}
              onSend={(text, mode) => {
                if (!composeKey || !draftAvailable || busy) return;
                const current = sessionDrafts.read(composeKey);
                if (current.text.trim() !== text) return;
                void run(
                  () => mode === 'prompt'
                    ? api.prompt(selectedTask.id, text)
                    : mode === 'steer'
                      ? api.steer(selectedTask.id, text)
                      : api.queue(selectedTask.id, text),
                  () => sessionDrafts.clearIfUnchanged(composeKey, current.revision),
                );
              }}
              onStop={() => run(() => api.stop(selectedTask.id))}
              lifecycleAvailable={lifecycleAvailable}
              lifecycleError={currentLifecycleError?.text}
              onRefreshLifecycle={currentLifecycleError?.refresh && !lifecycleBusy ? () => void changeLifecycle('refresh') : undefined}
              onSleep={() => void changeLifecycle('sleep')}
              onWake={() => void changeLifecycle('wake')}
              onArchive={() =>
                run(
                  () => api.archive(selectedTask.id),
                  () => navigateSession(null),
                )
              }
              onDecide={decideApproval}
              onToggleReview={() => setReviewOpen((value) => !value)}
              onSkillFeedback={async (activation, useful) => {
                if (!selectedTask || !transcriptTaskKey) return false;
                const snapshot = transcriptRef.current;
                if (
                  !snapshot || snapshot.taskKey !== transcriptTaskKey ||
                  snapshot.state.task !== selectedTask.id ||
                  !snapshot.state.rows.some(
                    (row) => row.kind === 'skill' && row.activation === activation,
                  )
                ) {
                  return false;
                }
                await api.skillFeedback(selectedTask.id, activation, useful);
                if (transcriptTaskKeyRef.current === transcriptTaskKey) await refreshAll(false);
                return true;
              }}
              onReadMemory={async (turnId, project) => {
                if (!selectedTask || !transcriptTaskKey) throw '任务已切换';
                const snapshot = transcriptRef.current;
                if (
                  !snapshot || snapshot.taskKey !== transcriptTaskKey ||
                  snapshot.state.task !== selectedTask.id ||
                  !snapshot.state.rows.some(
                    (row) => row.kind === 'memory' && row.turnId === turnId,
                  )
                ) {
                  throw '记忆建议已失效';
                }
                return api.memory(selectedTask.id, project);
              }}
              onResolveMemory={async (turnId, save) => {
                if (!selectedTask || !transcriptTaskKey) throw '任务已切换';
                const snapshot = transcriptRef.current;
                if (
                  !snapshot || snapshot.taskKey !== transcriptTaskKey ||
                  snapshot.state.task !== selectedTask.id ||
                  !snapshot.state.rows.some(
                    (row) => row.kind === 'memory' && row.turnId === turnId,
                  )
                ) {
                  throw '记忆建议已失效';
                }
                await api.resolveMemoryCandidate(selectedTask.id, turnId, save);
                if (transcriptTaskKeyRef.current === transcriptTaskKey) await refreshAll(false);
              }}
            />
          </div>}
          review={reviewOpen && (
            <ReviewView
              {...reviewInboxProps}
              key={inlineReviewScope ?? composeKey ?? selectedTask.id}
              task={selectedTask}
              transcript={transcript}
              inlineScope={inlineReviewScope}
              reviewPlacement={reviewPlacement}
              portSource={inboxStatus === 'ready' && env ? (env.environment ? 'remote' : 'local') : 'unavailable'}
              onChanged={() => {
                refreshAll();
              }}
              onError={setError}
            />
          )}
        />
      ) : selectedTaskId ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-3 px-6 text-center text-sm text-muted-foreground">
          {missingTaskView(selectedTaskId, false, snapshotStatus, busy) === 'unavailable' ? (
            <>
              <p role="alert">无法载入这个会话。它可能已被归档，或当前连接不可用。</p>
              <div className="flex gap-2">
                <Button size="sm" disabled={busy} onClick={() => void refreshAll()}>重新载入</Button>
                <Button size="sm" variant="ghost" onClick={() => { setReviewNavigation(null); navigateSession(null); }}>返回首页</Button>
              </div>
            </>
          ) : (
            <>
              <p>正在载入会话…</p>
              <Button size="sm" variant="ghost" onClick={() => { setReviewNavigation(null); navigateSession(null); }}>返回首页</Button>
            </>
          )}
        </div>
      ) : (
        <HomeView
          graphStorageScope={env?.home && !env.disconnected ? JSON.stringify([env.home, env.environment]) : undefined}
          repos={repos}
          engines={engines}
          selectedRepoId={selectedRepoId}
          selectedEngineId={selectedEngineId}
          preview={selectedPreview}
          previewError={selectedPreviewState?.status === 'failed' ? selectedPreviewState.error : null}
          previewLoading={previewLoading}
          onReloadPreview={reloadPreview}
          busy={busy}
          error={error}
          onSelectRepo={setSelectedRepoId}
          onSelectEngine={setSelectedEngineId}
          onRegister={register}
          onTrust={trust}
          onCreate={createTask}
        />
      )}

      <SettingsDialog
        open={settingsOpen}
        onOpenChange={setSettingsOpen}
        env={env}
        engines={engines}
        mcps={mcps}
        templates={templates}
        selectedTask={selectedTask}
        onChanged={() => {
          refreshAll();
        }}
      />

      <QuickSwitch
        open={quickSwitchOpen}
        onOpenChange={setQuickSwitchOpen}
        onChoose={handleQuickChoice}
        tasks={tasks}
        repos={repos}
        returnFocus={quickSwitchReturnFocus.current}
        recentIds={recentIds}
      />

      <TaskInbox
        open={inboxOpen}
        local={!!env && !env.environment && !env.disconnected}
        onOpenChange={setInboxOpen}
        tasks={tasks}
        repos={repos}
        status={inboxStatus}
        scope={JSON.stringify([env?.home, env?.environment])}
        revision={refreshTick}
        onNavigate={openFromInbox}
        onRetry={reloadInbox}
      />

      <Dialog open={todayOpen} onOpenChange={setTodayOpen}>
        <DialogContent className="w-[min(92vw,640px)]">
          <DialogHeader>
            <DialogTitle>今天</DialogTitle>
            <DialogDescription>最近的活动与用量摘要。</DialogDescription>
          </DialogHeader>
          <pre className="scrollbar-thin max-h-[60vh] overflow-auto whitespace-pre-wrap rounded-[var(--radius-md)] bg-subtle p-3 font-mono text-xs leading-relaxed">
            {todayText || '暂无记录'}
          </pre>
        </DialogContent>
      </Dialog>

      {(syncError || (error && selectedTaskId)) && (
        <div className="pointer-events-none fixed bottom-4 right-4 z-40 flex max-w-[420px] flex-col gap-2">
          {syncError && (
            <div role="alert" className="pointer-events-auto flex items-start gap-2 rounded-[var(--radius-md)] border border-danger-border bg-danger-soft px-3 py-2 text-xs leading-relaxed text-danger shadow-[0_8px_24px_-12px_rgba(120,40,30,0.4)]">
              <span className="min-w-0 flex-1 break-words">{syncError}</span>
              <Button size="sm" disabled={busy} onClick={() => void retrySyncRefresh()}>仅重新刷新</Button>
              <Button
                size="icon"
                variant="ghost"
                className="h-5 w-5 shrink-0 text-danger"
                onClick={() => setSyncError('')}
              >
                <X size={12} />
              </Button>
            </div>
          )}
          {error && selectedTaskId && (
            <div className="pointer-events-auto flex items-start gap-2 rounded-[var(--radius-md)] border border-danger-border bg-danger-soft px-3 py-2 text-xs leading-relaxed text-danger shadow-[0_8px_24px_-12px_rgba(120,40,30,0.4)]">
              <span className="min-w-0 flex-1 break-words">{error}</span>
              <Button
                size="icon"
                variant="ghost"
                className="h-5 w-5 shrink-0 text-danger"
                onClick={() => setError('')}
              >
                <X size={12} />
              </Button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
