import { useCallback, useEffect, useRef, useState } from 'react';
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
  const [transcript, setTranscript] = useState<TranscriptState>(emptyTranscript());
  const [preview, setPreview] = useState<{ hash: string; config: string } | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [todayOpen, setTodayOpen] = useState(false);
  const [todayText, setTodayText] = useState('');
  const [dark, setDark] = useState(() => localStorage.getItem('vela.theme') === 'dark');
  const [sidebarCollapsed, setSidebarCollapsed] = useState(
    () => window.matchMedia('(max-width: 1099px)').matches,
  );
  const [adding, setAdding] = useState(false);
  useEffect(() => {
    document.documentElement.classList.toggle('dark', dark);
    localStorage.setItem('vela.theme', dark ? 'dark' : 'light');
  }, [dark]);

  useEffect(() => {
    const narrow = window.matchMedia('(max-width: 1099px)');
    const collapse = () => {
      if (narrow.matches) setSidebarCollapsed(true);
    };
    narrow.addEventListener('change', collapse);
    return () => narrow.removeEventListener('change', collapse);
  }, []);

  const [reviewOpen, setReviewOpen] = useState(false);
  const [refreshTick, setRefreshTick] = useState(0);

  const transcriptRef = useRef(transcript);
  const lastTaskRef = useRef<string | null>(null);
  const revisionRef = useRef<number | null>(null);
  const selectedRepoRef = useRef<string | null>(null);

  transcriptRef.current = transcript;
  selectedRepoRef.current = selectedRepoId;

  const refreshAll = useCallback(async () => {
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
      setError(String(cause));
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
  }, [selectedRepoId]);

  useEffect(() => {
    if (!selectedTaskId) {
      lastTaskRef.current = null;
      setTranscript(emptyTranscript());
      return;
    }
    const reset = lastTaskRef.current !== selectedTaskId;
    lastTaskRef.current = selectedTaskId;
    const base = reset ? emptyTranscript() : transcriptRef.current;
    let cancelled = false;
    api
      .events(selectedTaskId, base.cursor)
      .then((events) => {
        if (cancelled) return;
        setTranscript((current) =>
          applyEvents(reset ? emptyTranscript() : current, selectedTaskId, events),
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

  const register = (path: string, onRegistered: () => void) =>
    run(async () => {
      const id = await api.register(path);
      if (id !== selectedRepoRef.current) setPreview(null);
      setSelectedRepoId(id);
      setAdding(false);
      onRegistered();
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
      () => setReviewOpen(false),
    );
  };

  const openToday = () =>
    run(async () => {
      setTodayText(await api.today());
      setTodayOpen(true);
    });

  const openProject = (id: string | null) => {
    if (id !== selectedRepoId) {
      setPreview(null);
      setSelectedRepoId(id);
    }
    setAdding(false);
    setSelectedTaskId(null);
  };

  const openTask = (id: string) => {
    const owner = tasks.find((task) => task.id === id)?.repo;
    if (owner && owner !== selectedRepoId) {
      setPreview(null);
      setSelectedRepoId(owner);
    }
    setAdding(false);
    setSelectedTaskId(id);
  };

  const toggleSidebar = useCallback(() => {
    if (sidebarCollapsed && window.innerWidth < 1100) setReviewOpen(false);
    setSidebarCollapsed(!sidebarCollapsed);
  }, [sidebarCollapsed]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.ctrlKey && !event.shiftKey && !event.altKey && event.key.toLowerCase() === 'b') {
        event.preventDefault();
        toggleSidebar();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [toggleSidebar]);

  return (
    <div className="flex h-full min-h-0 overflow-hidden bg-background text-foreground">
      <Sidebar
        env={env}
        repos={repos}
        tasks={tasks}
        selectedRepoId={selectedRepoId}
        selectedTaskId={selectedTaskId}
        dark={dark}
        onTheme={() => setDark((value) => !value)}
        collapsed={sidebarCollapsed}
        onToggle={toggleSidebar}
        onOpenProject={openProject}
        onOpenTask={openTask}
        onAddRepo={() => {
          setSelectedTaskId(null);
          setAdding(true);
        }}
        onNewSession={() => openProject(selectedRepoId)}
        onOpenSettings={() => setSettingsOpen(true)}
        onOpenToday={openToday}
      />

      <main className="workspace">
        {selectedTask ? (
          <>
            <ChatView
              onBack={() => openProject(selectedTask.repo)}
              task={selectedTask}
              repoName={repos.find((repo) => repo.id === selectedTask.repo)?.name ?? ''}
              sidebarCollapsed={sidebarCollapsed}
              onToggleSidebar={toggleSidebar}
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
              onToggleReview={() => {
                if (!reviewOpen && window.innerWidth < 1100) setSidebarCollapsed(true);
                setReviewOpen((value) => !value);
              }}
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
          </>
        ) : selectedTaskId ? (
          <div className="flex flex-1 items-center justify-center text-sm text-muted-foreground">
            正在载入会话…
          </div>
        ) : (
          <HomeView
            key={selectedRepoId}
            repos={repos}
            engines={engines}
            selectedRepoId={selectedRepoId}
            selectedEngineId={selectedEngineId}
            preview={preview}
            busy={busy}
            tasks={tasks.filter((task) => task.repo === selectedRepoId)}
            onOpen={openTask}
            adding={adding}
            onCancelAdd={() => setAdding(false)}
            sidebarCollapsed={sidebarCollapsed}
            onToggleSidebar={toggleSidebar}
            onSelectEngine={setSelectedEngineId}
            onRegister={register}
            onTrust={trust}
            onCreate={createTask}
          />
        )}
      </main>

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
        onError={setError}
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

      {error && (
        <div className="pointer-events-none fixed bottom-4 right-4 z-40 max-w-[420px]">
          <div className="pointer-events-auto flex items-start gap-2 rounded-[var(--radius-md)] border border-danger-border bg-danger-soft px-3 py-2 text-xs leading-relaxed text-danger shadow-[0_8px_24px_-12px_rgba(120,40,30,0.4)]">
            <span role="alert" className="break-words">{error}</span>
            <Button
              size="icon"
              variant="ghost"
              aria-label="关闭错误提示"
              className="size-6 shrink-0 text-danger"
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
