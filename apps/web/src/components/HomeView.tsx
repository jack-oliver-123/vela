import { useEffect, useId, useRef, useState } from 'react';
import { ArrowUp, FolderGit2, Plus, ShieldCheck } from 'lucide-react';
import { api } from '../lib/api';
import { canLaunchSession } from '../lib/sessionLaunch';
import { buildTaskPlanPrompt, type TaskPlan } from '../lib/taskPlan';
import type { Engine, Repository } from '../lib/types';
import { TaskPlanDialog } from './TaskPlanDialog';
import { TeamTaskGraphDialog } from './TeamTaskGraphDialog';
import { Button } from './ui/button';
import { Input, Textarea } from './ui/input';

interface HomeViewProps {
  graphStorageScope?: string;
  repos: Repository[];
  engines: Engine[];
  selectedRepoId: string | null;
  selectedEngineId: string;
  preview: { hash: string; config: string } | null;
  previewError: string | null;
  previewLoading: boolean;
  onReloadPreview: () => void;
  busy: boolean;
  error: string;
  onSelectRepo: (id: string) => void;
  onSelectEngine: (id: string) => void;
  onRegister: (path: string) => Promise<boolean>;
  onTrust: () => void;
  onCreate: (text: string, managed: boolean, baseRef?: string) => Promise<boolean>;
}

export function HomeView({
  graphStorageScope,
  repos,
  engines,
  selectedRepoId,
  selectedEngineId,
  preview,
  previewError,
  previewLoading,
  onReloadPreview,
  busy,
  error,
  onSelectRepo,
  onSelectEngine,
  onRegister,
  onTrust,
  onCreate,
}: HomeViewProps) {
  const worktreeScopeId = useId();
  const [path, setPath] = useState('');
  const [draft, setDraft] = useState('');
  const [appliedPlan, setAppliedPlan] = useState<TaskPlan | null>(null);
  const [managed, setManaged] = useState(true);
  const [branchList, setBranchList] = useState<{ repo: string; refs: string[]; error: boolean } | null>(null);
  const [branch, setBranch] = useState('');
  const submitting = useRef(false);
  const registering = useRef(false);
  const [addingRepo, setAddingRepo] = useState(false);
  const selectedRepo = repos.find((repo) => repo.id === selectedRepoId) ?? null;
  const trusted =
    !!selectedRepo && !!preview && selectedRepo.trusted === preview.hash;

  useEffect(() => {
    if (!managed || !trusted || !selectedRepoId) return;
    const repo = selectedRepoId;
    let active = true;
    api.localBranchRefs(repo).then(
      (refs) => {
        if (active) setBranchList({ repo, refs, error: false });
      },
      () => {
        if (active) setBranchList({ repo, refs: [], error: true });
      },
    );
    return () => { active = false; };
  }, [managed, trusted, selectedRepoId]);

  const localBranches = branchList?.repo === selectedRepoId ? branchList : null;
  const baseRef = managed && localBranches?.refs.includes(branch) ? branch : undefined;

  const selectedEngine = engines.find((engine) => engine.id === selectedEngineId);
  const plannedPrompt = appliedPlan ? buildTaskPlanPrompt(appliedPlan) : null;
  const outgoing = plannedPrompt ?? draft;
  const canSubmit = canLaunchSession(outgoing, trusted, selectedEngine?.status, busy);

  const submit = async () => {
    if (!canSubmit || submitting.current) return;
    submitting.current = true;
    try {
      if (await onCreate(outgoing.trim(), managed, baseRef)) {
        setDraft('');
        setAppliedPlan(null);
      }
    } finally {
      submitting.current = false;
    }
  };

  const register = async () => {
    if (busy || registering.current || !path.trim()) return;
    registering.current = true;
    try {
      if (await onRegister(path.trim())) {
        setPath('');
        setAddingRepo(false);
      }
    } finally {
      registering.current = false;
    }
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
        </div>

        {error && (
          <div className="mb-4 rounded-[var(--radius-md)] border border-danger-border bg-danger-soft px-3 py-2 text-xs leading-relaxed text-danger">
            {error}
          </div>
        )}

        {(repos.length === 0 || addingRepo) && (
          <div className="rounded-[var(--radius-lg)] border border-border bg-card p-4 shadow-[0_8px_28px_-16px_rgba(40,35,25,0.25)]">
            <div className="flex items-center gap-2 text-sm font-medium">
              <FolderGit2 size={16} strokeWidth={1.6} />
              添加本地 Git 仓库
            </div>
            <div className="mt-3 flex gap-2">
              <Input
                aria-label="Git 仓库路径"
                value={path}
                readOnly={busy}
                onChange={(event) => setPath(event.target.value)}
                placeholder="C:\\Code\\project"
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.nativeEvent.isComposing) void register();
                }}
              />
              <Button
                onClick={register}
                disabled={!path.trim() || busy}
              >
                接入
              </Button>
              {repos.length > 0 && (
                <Button variant="ghost" onClick={() => setAddingRepo(false)}>取消</Button>
              )}
            </div>
          </div>
        )}
        {repos.length > 0 && !addingRepo && (
          <>
            {selectedRepo && !preview && previewError && (
              <div className="mb-4 rounded-[var(--radius-md)] border border-amber-border bg-amber-soft p-3.5">
                <div className="flex items-center gap-2 text-xs font-medium text-accent-foreground">
                  <ShieldCheck size={15} strokeWidth={1.6} />
                  无法读取 {selectedRepo.name} 的配置
                </div>
                <div className="mt-1 break-words text-xs leading-relaxed text-muted-foreground">
                  {previewError}
                </div>
                <div className="mt-1 text-xs leading-relaxed text-muted-foreground">
                  修正 .vela.yaml 后重新读取，即可查看配置并确认信任。
                </div>
                <Button size="sm" className="mt-3" onClick={onReloadPreview} disabled={busy || previewLoading}>
                  {previewLoading ? '正在重新读取…' : '重新读取配置'}
                </Button>
              </div>
            )}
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
                <div className="mt-3 flex gap-2">
                  <Button size="sm" onClick={onTrust} disabled={busy || previewLoading}>
                    信任并继续
                  </Button>
                  <Button size="sm" variant="secondary" onClick={onReloadPreview} disabled={busy || previewLoading}>
                    {previewLoading ? '正在重新读取…' : '重新读取配置'}
                  </Button>
                </div>
              </div>
            )}

            <div className="rounded-[var(--radius-lg)] border border-border-strong bg-card p-2.5 shadow-[0_10px_34px_-18px_rgba(40,35,25,0.3)]">
              {plannedPrompt ? (
                <div className="px-2.5 py-2">
                  <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
                    <span>已应用计划，尚未开始</span>
                    <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={() => setAppliedPlan(null)}>
                      移除计划
                    </Button>
                  </div>
                  <pre aria-label="待发送的任务计划" className="mt-1 max-h-52 overflow-auto whitespace-pre-wrap break-words font-mono text-xs">
                    {plannedPrompt}
                  </pre>
                </div>
              ) : <Textarea
                value={draft}
                readOnly={busy}
                onChange={(event) => setDraft(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                    event.preventDefault();
                    submit();
                  }
                }}
                aria-label="任务描述"
                placeholder="描述你想完成的任务"
                className="min-h-[112px] border-0 bg-transparent px-2.5 py-2 text-[14px] focus:ring-0"
              />}
              <div className="flex flex-wrap items-center gap-2 px-1 pb-1 pt-1">
                <select
                  aria-label="项目"
                  disabled={busy}
                  value={selectedRepoId ?? ''}
                  onChange={(event) => {
                    setBranch('');
                    setBranchList(null);
                    onSelectRepo(event.target.value);
                  }}
                  className="h-8 max-w-[180px] rounded-[var(--radius-sm)] border border-border bg-subtle px-2 text-xs text-foreground outline-none focus:border-[#c9a25f]"
                >
                  {repos.map((repo) => (
                    <option key={repo.id} value={repo.id}>
                      {repo.name}
                    </option>
                  ))}
                </select>
                <select
                  aria-label="Agent"
                  disabled={busy}
                  value={selectedEngineId}
                  onChange={(event) => onSelectEngine(event.target.value)}
                  className="h-8 max-w-[180px] rounded-[var(--radius-sm)] border border-border bg-subtle px-2 text-xs text-foreground outline-none focus:border-[#c9a25f]"
                >
                  {engines.map((engine) => (
                    <option key={engine.id} value={engine.id}>
                      {engine.name}{engine.status !== 'verified' ? '（待验证）' : ''}
                    </option>
                  ))}
                </select>
                <select
                  aria-label="工作位置"
                  disabled={busy}
                  value={managed ? 'worktree' : 'project'}
                  onChange={(event) => {
                    setManaged(event.target.value === 'worktree');
                    setBranch('');
                    setBranchList(null);
                  }}
                  className="h-8 rounded-[var(--radius-sm)] border border-border bg-subtle px-2 text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <option value="worktree">隔离工作树</option>
                  <option value="project">项目目录</option>
                </select>
                {managed && trusted && (
                  <select
                    aria-label="基准分支"
                    aria-describedby={worktreeScopeId}
                    disabled={busy || !localBranches}
                    value={baseRef ?? ''}
                    onChange={(event) => setBranch(event.target.value)}
                    className="h-8 max-w-[210px] rounded-[var(--radius-sm)] border border-border bg-subtle px-2 text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <option value="">当前检出（默认）</option>
                    {localBranches?.refs.map((reference) => (
                      <option key={reference} value={reference}>
                        {reference.slice('refs/heads/'.length)}
                      </option>
                    ))}
                  </select>
                )}
                <Button variant="ghost" size="sm" onClick={() => setAddingRepo(true)} disabled={busy}>
                  <Plus size={14} /> 添加仓库
                </Button>
                <TaskPlanDialog draft={draft} applied={appliedPlan} disabled={busy} onApply={setAppliedPlan} />
                {selectedRepoId && (
                  <TeamTaskGraphDialog
                    key={JSON.stringify([graphStorageScope, selectedRepoId])}
                    storageScope={graphStorageScope}
                    repoId={selectedRepoId}
                    disabled={busy}
                  />
                )}
                <Button
                  size="icon"
                  className="ml-auto rounded-full"
                  onClick={submit}
                  disabled={!canSubmit}
                  aria-label="开始会话"
                  title="开始会话"
                >
                  <ArrowUp size={16} strokeWidth={1.8} />
                </Button>
              </div>
            </div>
            <div id={worktreeScopeId} className="mt-3 text-center text-[11px] text-muted-foreground/80">
              {selectedEngine && selectedEngine.status !== 'verified'
                ? selectedEngine.reason || '请在设置中验证 Agent。'
                : managed
                  ? (localBranches?.error ? '无法读取本地分支；仍可从当前检出开始。' : '基准分支只决定隔离工作树从哪里开始，不改变交付目标。')
                  : '使用项目现有目录；修改会出现在当前检出中。'}
            </div>
          </>
        )}
      </div>
    </section>
  );
}
