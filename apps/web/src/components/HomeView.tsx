import { useEffect, useRef, useState } from 'react';
import { ArrowUp, ChevronDown, ChevronRight, Cpu, FileCode2, FlaskConical, GitBranch, GitPullRequest } from 'lucide-react';
import type { Engine, Repository, Task } from '../lib/types';
import { cn } from '../lib/utils';
import { SidebarToggle } from './Sidebar';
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
  repos: Repository[];
  engines: Engine[];
  selectedRepoId: string | null;
  selectedEngineId: string;
  preview: { hash: string; config: string } | null;
  busy: boolean;
  adding: boolean;
  onCancelAdd: () => void;
  sidebarCollapsed: boolean;
  onToggleSidebar: () => void;
  onSelectEngine: (id: string) => void;
  onRegister: (path: string, onRegistered: () => void) => void;
  onTrust: () => void;
  onCreate: (text: string, managed: boolean) => void;
}

export function SendButton({ disabled, onClick, label, className }: { disabled: boolean; onClick: () => void; label: string; className?: string }) {
  return (
    <Button
      size="icon"
      onClick={onClick}
      disabled={disabled}
      aria-label={label}
      title={label}
      className={cn('ml-auto size-8 rounded-full disabled:bg-muted disabled:text-faint disabled:opacity-100', className)}
    >
      <ArrowUp size={16} strokeWidth={2} />
    </Button>
  );
}

export function HomeView({
  tasks,
  onOpen,
  repos,
  engines,
  selectedRepoId,
  selectedEngineId,
  preview,
  busy,
  adding,
  onCancelAdd,
  sidebarCollapsed,
  onToggleSidebar,
  onSelectEngine,
  onRegister,
  onTrust,
  onCreate,
}: HomeViewProps) {
  const editor = useRef<HTMLTextAreaElement>(null);
  const [path, setPath] = useState('');
  const [draft, setDraft] = useState('');
  const [managed, setManaged] = useState(true);
  const selectedRepo = repos.find((repo) => repo.id === selectedRepoId) ?? null;
  const trusted = !!selectedRepo && !!preview && selectedRepo.trusted === preview.hash;
  const showPath = !repos.length || adding;
  const pending = tasks.filter((task) => task.state === 'NEEDS_YOU');

  useEffect(() => {
    if (!showPath && trusted) editor.current?.focus();
  }, [showPath, trusted, selectedRepoId]);

  const submit = () => {
    const text = draft.trim();
    if (!text || !selectedRepo || !trusted || busy) return;
    onCreate(text, managed);
  };

  const register = () => {
    if (!busy && path.trim()) onRegister(path.trim(), () => setPath(''));
  };

  return (
    <section className="flex min-w-0 flex-1 flex-col">
      <header className="drag-region flex h-11 shrink-0 items-center px-3">
        <SidebarToggle collapsed={sidebarCollapsed} onToggle={onToggleSidebar} />
      </header>

      <div className="scrollbar-thin min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto flex w-full max-w-[680px] flex-col px-6 pb-16 pt-[clamp(32px,20vh,200px)]">
          {showPath ? (
            <>
              <h1 className="text-hero">接入本地仓库</h1>
              <div className="composer mt-7 flex items-center gap-2 p-1.5 pl-2">
                <Input
                  autoFocus
                  aria-label="Git 仓库路径"
                  className="h-9 min-w-0 border-0 bg-transparent px-2 shadow-none focus:ring-0"
                  value={path}
                  onChange={(event) => setPath(event.target.value)}
                  placeholder="D:\Code\my-project"
                  onKeyDown={(event) => {
                    if (event.key === 'Enter' && !event.nativeEvent.isComposing) register();
                    if (event.key === 'Escape' && repos.length) onCancelAdd();
                  }}
                />
                {repos.length > 0 && (
                  <Button variant="ghost" size="sm" onClick={onCancelAdd}>取消</Button>
                )}
                <Button size="sm" onClick={register} disabled={!path.trim() || busy}>
                  接入
                </Button>
              </div>
            </>
          ) : (
            <>
              <h1 className="text-hero truncate">{selectedRepo?.name}</h1>
              <p className="mt-1.5 truncate text-[13px] text-faint" title={selectedRepo?.root}>
                {selectedRepo?.root}
              </p>

              {selectedRepo && preview && !trusted && (
                <div className="mt-7 rounded-[var(--radius-md)] border border-amber-border bg-amber-soft px-4 py-3">
                  <div className="flex items-center gap-3">
                    <p className="flex-1 text-[13px] text-accent-foreground">
                      信任这个仓库后才能开始会话
                    </p>
                    <Button size="sm" onClick={onTrust} disabled={busy}>信任</Button>
                  </div>
                  {preview.config.trim() && (
                    <details className="group mt-1.5 text-xs text-muted-foreground">
                      <summary className="inline-flex cursor-pointer list-none items-center gap-1 select-none hover:text-foreground">
                        <ChevronRight size={12} className="transition-transform group-open:rotate-90" />
                        查看仓库配置
                      </summary>
                      <pre className="scrollbar-thin mt-2 max-h-40 overflow-auto rounded-[var(--radius-sm)] bg-card/70 p-2.5 font-mono text-[11px] leading-relaxed text-foreground">
                        {preview.config}
                      </pre>
                    </details>
                  )}
                </div>
              )}

              <div className="composer mt-7 p-2">
                <Textarea
                  ref={editor}
                  aria-label="新会话内容"
                  value={draft}
                  disabled={!trusted}
                  onChange={(event) => setDraft(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                      event.preventDefault();
                      submit();
                    }
                  }}
                  placeholder="描述你想完成的任务"
                  className="min-h-[72px] border-0 bg-transparent px-2.5 pt-2 text-[15px] leading-[1.6] shadow-none focus:ring-0 disabled:opacity-100"
                />
                <div className="flex items-center gap-0.5">
                  <label className="picker">
                    <Cpu />
                    <select
                      aria-label="引擎"
                      value={selectedEngineId}
                      onChange={(event) => onSelectEngine(event.target.value)}
                    >
                      {engines.map((engine) => (
                        <option key={engine.id} value={engine.id}>{engine.name}</option>
                      ))}
                    </select>
                    <ChevronDown />
                  </label>
                  <Button
                    variant="ghost"
                    size="sm"
                    className="h-8 text-xs"
                    aria-pressed={managed}
                    onClick={() => setManaged(!managed)}
                    title={managed ? '在独立工作树中运行，不影响当前分支' : '直接在当前工作区修改'}
                  >
                    <GitBranch size={14} />
                    {managed ? '隔离工作树' : '当前工作区'}
                  </Button>
                  <SendButton
                    label="开始会话"
                    onClick={submit}
                    disabled={!draft.trim() || !selectedRepo || !trusted || busy}
                  />
                </div>
              </div>

              {pending.length > 0 && (
                <ul className="mt-5 flex flex-col">
                  {pending.slice(0, 3).map((task) => (
                    <li key={task.id}>
                      <button
                        onClick={() => onOpen(task.id)}
                        className="row-press group flex h-9 w-full items-center gap-2.5 rounded-[var(--radius-sm)] px-3 text-left text-[13px] hover:bg-muted"
                      >
                        <span className="status-dot bg-amber" aria-hidden />
                        <span className="shrink-0 font-medium text-accent-foreground">需要你</span>
                        <span className="min-w-0 flex-1 truncate">{task.title}</span>
                        <ChevronRight size={14} className="text-faint group-hover:text-foreground" />
                      </button>
                    </li>
                  ))}
                </ul>
              )}

              {!tasks.length && trusted && (
                <div className="mt-4 flex flex-wrap gap-1.5">
                  {suggestions.map(({ icon: Icon, prompt }) => (
                    <Button
                      key={prompt}
                      variant="ghost"
                      size="sm"
                      className="h-8 rounded-full border border-border px-3 text-xs"
                      onClick={() => {
                        setDraft((value) => (value ? value + '\n' + prompt : prompt));
                        editor.current?.focus();
                      }}
                    >
                      <Icon size={13} />
                      {prompt}
                    </Button>
                  ))}
                </div>
              )}
            </>
          )}
        </div>
      </div>
    </section>
  );
}
