import { motion } from 'motion/react';
import { useRef, useState } from 'react';
import { ArrowUp, Monitor, Plus, ChevronDown, Cpu, FileCode2, FlaskConical, FolderGit2, GitBranch, GitPullRequest, ShieldCheck } from 'lucide-react';
import { cn } from '../lib/utils';
import { TaskList } from './TaskList';
import type { Engine, Repository, Task } from '../lib/types';
import { Button } from './ui/button';
import { Input, Textarea } from './ui/input';

const suggestions = [
  { icon: FileCode2, prompt: '梳理项目结构' },
  { icon: GitPullRequest, prompt: '审查当前改动' },
  { icon: FlaskConical, prompt: '补充单元测试' },
];

interface HomeViewProps {
  tasks: Task[];
  onOpen: (id: string) => void;
  environment: string;
  repos: Repository[];
  engines: Engine[];
  selectedRepoId: string | null;
  selectedEngineId: string;
  preview: { hash: string; config: string } | null;
  busy: boolean;
  onSelectEngine: (id: string) => void;
  onRegister: (path: string, onRegistered: () => void) => void;
  onTrust: () => void;
  onCreate: (text: string, managed: boolean) => void;
}

export function HomeView({
  tasks,
  onOpen,
  environment,
  repos,
  engines,
  selectedRepoId,
  selectedEngineId,
  preview,
  busy,
  onSelectEngine,
  onRegister,
  onTrust,
  onCreate,
}: HomeViewProps) {
  const editor = useRef<HTMLTextAreaElement>(null);
  const [adding, setAdding] = useState(false);
  const [path, setPath] = useState('');
  const [draft, setDraft] = useState('');
  const [managed, setManaged] = useState(true);
  const selectedRepo = repos.find((repo) => repo.id === selectedRepoId) ?? null;
  const trusted =
    !!selectedRepo && !!preview && selectedRepo.trusted === preview.hash;

  const submit = () => {
    const text = draft.trim();
    if (!text || !selectedRepo || !trusted || busy) return;
    onCreate(text, managed);
  };

  const register = () => {
    if (!busy && path.trim()) onRegister(path.trim(), () => {
      setAdding(false);
      setPath('');
    });
  };
  const showPath = !repos.length || adding;
  return (
    <section className="flex min-w-0 flex-1 flex-col">
      <header className="flex h-11 shrink-0 items-center gap-2 px-5 text-xs text-muted-foreground">
        <Monitor size={14} /> {environment}
        <span className="text-border-strong">/</span>
        工作台
        {repos.length > 0 && (
          <Button variant="ghost" size="sm" className="ml-auto" onClick={() => setAdding(!adding)}>
            <Plus data-icon="inline-start" size={15} />
            {adding ? '取消接入' : '接入仓库'}
          </Button>
        )}
      </header>
      <div className="scrollbar-thin min-h-0 flex-1 overflow-y-auto">
        <motion.div layout="position" className={cn('project-body', showPath && 'project-setup')}>
          <div className={cn('mb-6 flex gap-4', showPath ? 'flex-col items-start' : 'items-center')}>
            <div className="project-icon"><FolderGit2 size={26} /></div>
            <div className="min-w-0">
              <h1 className="truncate text-[28px] font-semibold leading-tight tracking-tight">
                {showPath ? '接入本地仓库' : selectedRepo?.name}
              </h1>
              <p className="mt-1 truncate font-mono text-xs text-muted-foreground" title={showPath ? undefined : selectedRepo?.root}>
                {showPath ? '接入后，你可以先查看配置，再决定是否信任。' : selectedRepo?.root}
              </p>
            </div>
          </div>
          {showPath ? (
            <div className="composer flex w-full items-center gap-2 p-2 pl-4">
              <Input
                aria-label="Git 仓库路径"
                className="min-w-0 border-0 bg-transparent px-1 focus:ring-0"
                value={path}
                onChange={(event) => setPath(event.target.value)}
                placeholder="粘贴本地 Git 仓库的完整路径"
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.nativeEvent.isComposing) register();
                }}
              />
              <Button
                onClick={register}
                disabled={!path.trim() || busy}
              >
                接入仓库
              </Button>
            </div>
          ) : (
            <>
              {selectedRepo && preview && !trusted && (
                <div className="mb-4 rounded-[var(--radius-md)] border border-amber-border bg-amber-soft p-3.5">
                  <div className="flex items-center gap-2 text-xs font-medium text-accent-foreground">
                    <ShieldCheck size={15} strokeWidth={1.6} />
                    信任仓库「{selectedRepo.name}」？
                  </div>
                  <div className="mt-1 text-xs leading-relaxed text-muted-foreground">
                    信任后才允许运行仓库内的 Vela 配置与钩子。
                  </div>
                  {preview.config.trim() && (
                    <details className="mt-2 text-xs text-muted-foreground">
                      <summary className="cursor-pointer select-none">查看配置预览</summary>
                      <pre className="scrollbar-thin mt-2 max-h-36 overflow-auto rounded bg-card/70 p-2 font-mono text-[11px]">
                        {preview.config}
                      </pre>
                    </details>
                  )}
                  <Button size="sm" className="mt-3" onClick={onTrust} disabled={busy}>
                    信任并继续
                  </Button>
                </div>
              )}

              <TaskList tasks={tasks} onOpen={onOpen} />
              {!tasks.length && trusted && (
                <div className="mt-8">
                  <h2 className="mb-3 text-sm font-medium">开始第一个会话</h2>
                  <div className="mb-3 flex flex-wrap gap-1">
                    {suggestions.map(({ icon: Icon, prompt }) => (
                      <Button key={prompt} variant="ghost" size="sm" onClick={() => {
                        setDraft((value) => value ? value + '\n' + prompt : prompt);
                        editor.current?.focus();
                      }}>
                        <Icon data-icon="inline-start" size={14} />
                        {prompt}
                      </Button>
                    ))}
                  </div>
                </div>
              )}
            </>
          )}
        </motion.div>
      </div>
      {!showPath && (
        <motion.div layout="position" className="project-dock">
          <div className="composer p-3">
            <Textarea
              ref={editor}
              aria-label="新会话内容"
              value={draft}
              onChange={(event) => setDraft(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  submit();
                }
              }}
              placeholder="新建会话，描述你想完成的任务…"
              className="min-h-16 border-0 bg-transparent px-2 pt-1.5 text-base focus:ring-0"
            />
            <div className="flex flex-wrap items-center gap-1">
              <label className="picker">
                <Cpu />
                <select aria-label="引擎"
                  value={selectedEngineId}
                  onChange={(event) => onSelectEngine(event.target.value)}
                >
                  {engines.map((engine) => (
                    <option key={engine.id} value={engine.id}>
                      {engine.name}
                    </option>
                  ))}
                </select>
                <ChevronDown />
              </label>
              <Button variant="ghost" size="sm" aria-pressed={managed} onClick={() => setManaged(!managed)}>
                <GitBranch data-icon="inline-start" size={14} />
                {managed ? '隔离工作树' : '当前工作区'}
              </Button>
              <Button
                size="sm"
                className="ml-auto"
                onClick={submit}
                disabled={!draft.trim() || !selectedRepo || !trusted || busy}
                aria-label="开始会话"
                title="开始会话"
              >
                开始 <ArrowUp data-icon="inline-end" size={15} />
              </Button>
            </div>
          </div>
        </motion.div>
      )}
    </section>
  );
}
