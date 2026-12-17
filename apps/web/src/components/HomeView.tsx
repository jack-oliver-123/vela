import { useState } from 'react';
import { ArrowUp, FolderGit2, ShieldCheck } from 'lucide-react';
import type { Engine, Repository } from '../lib/types';
import { Button } from './ui/button';
import { Input, Textarea } from './ui/input';

interface HomeViewProps {
  repos: Repository[];
  engines: Engine[];
  selectedRepoId: string | null;
  selectedEngineId: string;
  preview: { hash: string; config: string } | null;
  busy: boolean;
  error: string;
  onSelectRepo: (id: string) => void;
  onSelectEngine: (id: string) => void;
  onRegister: (path: string) => void;
  onTrust: () => void;
  onCreate: (text: string, managed: boolean) => void;
}

export function HomeView({
  repos,
  engines,
  selectedRepoId,
  selectedEngineId,
  preview,
  busy,
  error,
  onSelectRepo,
  onSelectEngine,
  onRegister,
  onTrust,
  onCreate,
}: HomeViewProps) {
  const [path, setPath] = useState('');
  const [draft, setDraft] = useState('');
  const [managed, setManaged] = useState(true);
  const selectedRepo = repos.find((repo) => repo.id === selectedRepoId) ?? null;
  const trusted =
    !!selectedRepo && !!preview && selectedRepo.trusted === preview.hash;

  const submit = () => {
    const text = draft.trim();
    if (!text || !selectedRepo || !trusted || busy) return;
    setDraft('');
    onCreate(text, managed);
  };

  return (
    <section className="scrollbar-thin min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto flex min-h-full w-full max-w-[760px] flex-col justify-center px-6 py-10">
        <div className="mb-8 text-center">
          <div className="mx-auto mb-4 flex h-12 w-12 items-center justify-center rounded-[14px] bg-primary text-lg font-semibold text-primary-foreground shadow-[0_6px_18px_rgba(30,26,18,0.16)]">
            V
          </div>
          <h1 className="text-[26px] font-semibold tracking-[-0.02em] text-foreground">
            今天推进什么？
          </h1>
          <p className="mt-1.5 text-[13px] text-muted-foreground">
            一个想法、一段报错或一份文档，剩下的交给 Vela。
          </p>
        </div>

        {error && (
          <div className="mb-4 rounded-[var(--radius-md)] border border-danger-border bg-danger-soft px-3 py-2 text-xs leading-relaxed text-danger">
            {error}
          </div>
        )}

        {repos.length === 0 ? (
          <div className="rounded-[var(--radius-lg)] border border-border bg-card p-4 shadow-[0_8px_28px_-16px_rgba(40,35,25,0.25)]">
            <div className="flex items-center gap-2 text-sm font-medium">
              <FolderGit2 size={16} strokeWidth={1.6} />
              接入第一个本地 Git 仓库
            </div>
            <div className="mt-3 flex gap-2">
              <Input
                value={path}
                onChange={(event) => setPath(event.target.value)}
                placeholder="C:\\Code\\project"
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && path.trim()) onRegister(path.trim());
                }}
              />
              <Button
                onClick={() => path.trim() && onRegister(path.trim())}
                disabled={!path.trim() || busy}
              >
                接入
              </Button>
            </div>
          </div>
        ) : (
          <>
            {selectedRepo && preview && !trusted && (
              <div className="mb-4 rounded-[var(--radius-md)] border border-amber-border bg-amber-soft p-3.5">
                <div className="flex items-center gap-2 text-xs font-medium text-accent-foreground">
                  <ShieldCheck size={15} strokeWidth={1.6} />
                  首次接入需要确认信任 {selectedRepo.name}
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

            <div className="rounded-[var(--radius-lg)] border border-border-strong bg-card p-2.5 shadow-[0_10px_34px_-18px_rgba(40,35,25,0.3)]">
              <Textarea
                value={draft}
                onChange={(event) => setDraft(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.shiftKey) {
                    event.preventDefault();
                    submit();
                  }
                }}
                placeholder="随便问 — @ 引用文件，/ 使用命令"
                className="min-h-[112px] border-0 bg-transparent px-2.5 py-2 text-[14px] focus:ring-0"
              />
              <div className="flex flex-wrap items-center gap-2 px-1 pb-1 pt-1">
                <select
                  value={selectedRepoId ?? ''}
                  onChange={(event) => onSelectRepo(event.target.value)}
                  className="h-8 max-w-[180px] rounded-[var(--radius-sm)] border border-border bg-subtle px-2 text-xs text-foreground outline-none focus:border-[#c9a25f]"
                >
                  {repos.map((repo) => (
                    <option key={repo.id} value={repo.id}>
                      {repo.name}
                    </option>
                  ))}
                </select>
                <select
                  value={selectedEngineId}
                  onChange={(event) => onSelectEngine(event.target.value)}
                  className="h-8 max-w-[180px] rounded-[var(--radius-sm)] border border-border bg-subtle px-2 text-xs text-foreground outline-none focus:border-[#c9a25f]"
                >
                  {engines.map((engine) => (
                    <option key={engine.id} value={engine.id}>
                      {engine.name}
                    </option>
                  ))}
                </select>
                <label className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-muted-foreground">
                  <input
                    type="checkbox"
                    checked={managed}
                    onChange={(event) => setManaged(event.target.checked)}
                    className="accent-[#24231f]"
                  />
                  隔离工作树
                </label>
                <Button
                  size="icon"
                  className="ml-auto rounded-full"
                  onClick={submit}
                  disabled={!draft.trim() || !selectedRepo || !trusted || busy}
                  title="开始会话"
                >
                  <ArrowUp size={16} strokeWidth={1.8} />
                </Button>
              </div>
            </div>
            <div className="mt-3 text-center text-[11px] text-muted-foreground/80">
              受管任务使用独立 Git 工作树，所有写入仍需你的批准。
            </div>
          </>
        )}
      </div>
    </section>
  );
}
