import { Fragment, useCallback, useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { X } from 'lucide-react';
import { api } from './lib/api';
import { applyEvents, emptyTranscript } from './lib/transcript';
import type {
  Engine,
  EnvironmentInfo,
  McpServer,
  McpTemplate,
  Repository,
  Task,
  TranscriptState,
} from './lib/types';
import { ChatView } from './components/ChatView';
import { HomeView } from './components/HomeView';
import { ReviewView } from './components/ReviewView';
import { SettingsDialog } from './components/SettingsDialog';
import { Sidebar } from './components/Sidebar';
import { Button } from './components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from './components/ui/dialog';

// Keep room for chat when the sidebar and review pane would occupy 712px.
const compactQuery = '(max-width: 1119px)';

export default function App() {
  const [env, setEnv] = useState<EnvironmentInfo | null>(null);
  const [repos, setRepos] = useState<Repository[]>([]);
  const [tasks, setTasks] = useState<Task[]>([]);
  const [engines, setEngines] = useState<Engine[]>([]);
  const [mcps, setMcps] = useState<McpServer[]>([]);
  const [templates, setTemplates] = useState<McpTemplate[]>([]);
  const [selectedRepoId, setSelectedRepoId] = useState<string | null>(null);
  const [selectedEngineId, setSelectedEngineId] = useState('vela-builtin');
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const [loadedTranscript, setTranscript] = useState<TranscriptState>(emptyTranscript());
  const [preview, setPreview] = useState<{ hash: string; config: string } | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [todayOpen, setTodayOpen] = useState(false);
  const [todayText, setTodayText] = useState('');
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [reviewOpen, setReviewOpen] = useState(true);
  const [compact, setCompact] = useState(() => window.matchMedia(compactQuery).matches);
  useEffect(() => {
    const media = window.matchMedia(compactQuery);
    const resize = () => setCompact(media.matches);
    media.addEventListener('change', resize);
    return () => media.removeEventListener('change', resize);
  }, []);
  const [refreshTick, setRefreshTick] = useState(0);

  const transcript = loadedTranscript.task === selectedTaskId ? loadedTranscript : emptyTranscript();
  const cursorRef = useRef(0);
  const refreshId = useRef(0);
  const environmentRef = useRef<string | null>(null);
  const revisionRef = useRef<number | null>(null);

  cursorRef.current = transcript.cursor;

  const refreshAll = useCallback(async () => {
    const id = ++refreshId.current;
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
      if (id !== refreshId.current) return;
      if (environmentRef.current !== environment.environment) {
        environmentRef.current = environment.environment;
        setSelectedTaskId(null);
        setTranscript(emptyTranscript());
        setPreview(null);
        setSelectedRepoId(repositories[0]?.id ?? null);
      }
      setEnv(environment);
      setRepos(repositories);
      setTasks(taskList);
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
    } catch (cause) {
      if (id === refreshId.current) setError(String(cause));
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

  useEffect(() => {
    const repoId = selectedRepoId;
    if (!repoId) {
      setPreview(null);
      return;
    }
    let cancelled = false;
    api
      .preview(repoId)
      .then(([hash, config]) => {
        if (!cancelled) setPreview({ hash, config });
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
  }, [selectedRepoId, env?.environment]);

  useEffect(() => {
    if (!selectedTaskId) {
      setTranscript(emptyTranscript());
      return;
    }
    let cancelled = false;
    api
      .events(selectedTaskId, cursorRef.current)
      .then((events) => {
        if (cancelled) return;
        setTranscript((current) =>
          applyEvents(current, selectedTaskId, events),
        );
      })
      .catch((cause) => {
        if (!cancelled) setError(String(cause));
      });
    return () => {
      cancelled = true;
    };
  }, [selectedTaskId, refreshTick]);

  const selectedTask = tasks.find((task) => task.id === selectedTaskId) ?? null;

  const compactReview = compact && !!selectedTask && reviewOpen;

  const run = useCallback(
    async (action: () => Promise<void>, after?: () => void) => {
      setBusy(true);
      try {
        await action();
        after?.();
        await refreshAll();
        setError('');
      } catch (cause) {
        setError(String(cause));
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

  const trust = () => {
    if (!selectedRepoId || !preview) return;
    run(() => api.trust(selectedRepoId, preview.hash));
  };

  const createTask = (text: string, managed: boolean) => {
    if (!selectedRepoId) return;
    const title = text.slice(0, 36);
    run(
      async () => {
        const id = await api.createTask(
          selectedRepoId,
          title,
          managed,
          selectedEngineId,
        );
        setSelectedTaskId(id);
        await api.prompt(id, text);
      },
      () => setReviewOpen(true),
    );
  };

  const openToday = () =>
    run(async () => {
      setTodayText(await api.today());
      setTodayOpen(true);
    });

  return (
    <div className="flex h-full min-h-0 overflow-hidden bg-background text-foreground">
      <Sidebar
        env={env}
        repos={repos}
        tasks={tasks}
        selectedTaskId={selectedTaskId}
        collapsed={sidebarCollapsed || compactReview}
        onToggle={() => {
          if (compactReview) {
            setReviewOpen(false);
            setSidebarCollapsed(false);
          } else {
            setSidebarCollapsed((value) => !value);
          }
        }}
        onSelectTask={(id) => setSelectedTaskId(id)}
        onOpenSettings={() => setSettingsOpen(true)}
        onOpenToday={openToday}
      />

      {selectedTask ? (
        <Fragment key={selectedTask.id}>
          <ChatView
            task={selectedTask}
            transcript={transcript}
            busy={busy}
            reviewOpen={reviewOpen}
            onSend={(text, mode) =>
              run(() =>
                mode === 'prompt'
                  ? api.prompt(selectedTask.id, text)
                  : mode === 'steer'
                    ? api.steer(selectedTask.id, text)
                    : api.queue(selectedTask.id, text),
              )
            }
            onStop={() => run(() => api.stop(selectedTask.id))}
            onSleep={() => run(() => api.sleep(selectedTask.id))}
            onWake={() => run(() => api.wake(selectedTask.id))}
            onArchive={() =>
              run(
                () => api.archive(selectedTask.id),
                () => setSelectedTaskId(null),
              )
            }
            onDecide={(request, choice) =>
              run(() => api.decide(request, choice))
            }
            onToggleReview={() => setReviewOpen((value) => !value)}
          />
          {reviewOpen && (
            <ReviewView
              task={selectedTask}
              transcript={transcript}
              onChanged={() => {
                refreshAll();
              }}
              onError={setError}
            />
          )}
        </Fragment>
      ) : selectedTaskId ? (
        <div className="flex flex-1 items-center justify-center text-sm text-muted-foreground">
          正在载入会话…
        </div>
      ) : (
        <HomeView
          key={env?.environment}
          repos={repos}
          engines={engines}
          selectedRepoId={selectedRepoId}
          selectedEngineId={selectedEngineId}
          preview={preview}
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
