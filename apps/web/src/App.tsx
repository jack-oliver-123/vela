import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { listen } from '@tauri-apps/api/event';
import { X } from 'lucide-react';
import { api } from './lib/api';
import { launchSession, previewForRepository } from './lib/sessionLaunch';
import { inboxTasks, type InboxDestination } from './lib/taskInbox';
import { retainedTaskSelection } from './lib/taskNavigation';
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
  const [preview, setPreview] = useState<{ repoId: string; hash: string; config: string } | null>(null);
  const [initialPromptFailures, setInitialPromptFailures] = useState<Record<string, { text: string; error: string }>>({});
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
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

  const transcriptRef = useRef(transcriptSnapshot);
  const transcriptTaskKeyRef = useRef<string | null>(null);
  const revisionRef = useRef<number | null>(null);
  const snapshotRequest = useRef(0);
  const selectedRepoRef = useRef<string | null>(null);

  const draftScope = sessionDraftScope(env);
  const transcriptTaskKey = draftScope && selectedTaskId ? JSON.stringify([draftScope, selectedTaskId]) : null;

  transcriptRef.current = transcriptSnapshot;
  transcriptTaskKeyRef.current = transcriptTaskKey;
  selectedRepoRef.current = selectedRepoId;

  const refreshAll = useCallback(async (reportError = true) => {
    const request = ++snapshotRequest.current;
    try {
      const [environment, repositories, taskList, engineList, mcpList, templateList] =
        await Promise.all([
          api.environment(),
          api.repositories(),
          api.tasks(),
          api.engines(),
          api.mcpServers(),
          api.mcpTemplates(),
        ]);
      if (snapshotRequest.current !== request) return;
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
      return !environment.disconnected;
    } catch (cause) {
      if (snapshotRequest.current !== request) return;
      setInboxStatus('unavailable');
      if (reportError) setError(String(cause));
      return false;
    }
  }, []);

  useEffect(() => {
    refreshAll();
    let dispose: (() => void) | null = null;
    listen<number>('vela://changed', () => {
      refreshAll();
    }).then((unlisten) => {
      dispose = unlisten;
    });
    const timer = window.setInterval(async () => {
      try {
        const revision = await api.revision();
        if (revisionRef.current !== revision) {
          revisionRef.current = revision;
          refreshAll();
        }
      } catch {
        /* 连接切换期间由错误提示与下一次刷新兜底 */
      }
    }, 1200);
    return () => {
      dispose?.();
      window.clearInterval(timer);
    };
  }, [refreshAll]);

  const previewRepoId = selectedTaskId ? null : selectedRepoId;
  useEffect(() => {
    const repoId = previewRepoId;
    if (!repoId) {
      setPreview(null);
      return;
    }
    let cancelled = false;
    api
      .preview(repoId)
      .then(([hash, config]) => {
        if (!cancelled) setPreview({ repoId, hash, config });
      })
      .catch((cause) => {
        if (!cancelled) {
          setPreview(null);
          setError(String(cause));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [previewRepoId, env?.home, env?.environment]);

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
    if (!key || !selectedTask || busy || lifecycleFlight.current) return;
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
      if (await refreshAll(false) === false) {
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

  const run = useCallback(
    async (action: () => Promise<void>, after?: () => void) => {
      setBusy(true);
      try {
        await action();
        after?.();
        await refreshAll();
        setError('');
        return true;
      } catch (cause) {
        setError(String(cause));
        return false;
      } finally {
        setBusy(false);
      }
    },
    [refreshAll],
  );

  const register = (path: string) =>
    run(async () => {
      const id = await api.register(path);
      setSelectedRepoId(id);
    });

  const selectedPreview = previewForRepository(preview, selectedRepoId);
  const trust = () => {
    if (!selectedRepoId || !selectedPreview) return;
    run(() => api.trust(selectedRepoId, selectedPreview.hash));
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
              busy={busy}
              reviewOpen={reviewOpen}
              text={composer.text}
              draftAvailable={draftAvailable}
              undoHandoffAvailable={composer.beforeHandoff !== undefined}
              undoReviewAvailable={composer.beforeReview !== undefined}
              draftRevision={composer.revision}
              approvalReply={!!composer.approvalReply}
              onChangeText={(text, reply) => composeKey ? sessionDrafts.set(composeKey, text, reply) : 0}
              onApprovalText={(turn, request, text) => {
                if (!composeKey || busy) return;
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
                void run(
                  () => api.decideBuiltinChat(selectedTask.id, turn, request, text),
                  () => sessionDrafts.clearIfUnchanged(composeKey, current.revision),
                );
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
              onDecide={(request, choice) =>
                run(() => api.decide(request, choice))
              }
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
        <div className="flex flex-1 items-center justify-center text-sm text-muted-foreground">
          正在载入会话…
        </div>
      ) : (
        <HomeView
          graphStorageScope={env?.home && !env.disconnected ? JSON.stringify([env.home, env.environment]) : undefined}
          repos={repos}
          engines={engines}
          selectedRepoId={selectedRepoId}
          selectedEngineId={selectedEngineId}
          preview={selectedPreview}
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

      {error && selectedTask && (
        <div className="pointer-events-none fixed bottom-4 right-4 z-40 max-w-[420px]">
          <div className="pointer-events-auto flex items-start gap-2 rounded-[var(--radius-md)] border border-danger-border bg-danger-soft px-3 py-2 text-xs leading-relaxed text-danger shadow-[0_8px_24px_-12px_rgba(120,40,30,0.4)]">
            <span className="break-words">{error}</span>
            <Button
              size="icon"
              variant="ghost"
              className="h-5 w-5 shrink-0 text-danger"
              onClick={() => setError('')}
            >
              <X size={12} />
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}
