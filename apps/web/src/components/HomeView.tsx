import { useEffect, useRef, useState } from 'react';
import {
  ArrowUp,
  Check,
  Folder,
  FolderGit2,
  GitBranch,
  ListTodo,
  Network,
  Plus,
  ShieldCheck,
} from 'lucide-react';
import { api } from '../lib/api';
import {
  branchListStatus,
  canOfferSessionLaunch,
  composerBlockReason,
  effectiveManagedMode,
  homepageShowsAddRepoCard,
  isolationAvailable,
} from '../lib/sessionLaunch';
import { buildTaskPlanPrompt, type TaskPlan } from '../lib/taskPlan';
import type { Engine, Repository } from '../lib/types';
import { ModelPicker } from './ModelPicker';
import { WorktreePopover } from './home/WorktreePopover';
import { TaskPlanDialog } from './TaskPlanDialog';
import { TeamTaskGraphDialog } from './TeamTaskGraphDialog';
import { Button } from './ui/button';
import { Input } from './ui/input';
import { PopoverPanel } from './ui/popover';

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
  onError: (message: string) => void;
  onSelectRepo: (id: string) => void;
  onSelectEngine: (id: string) => void;
  onRegister: (path: string) => Promise<boolean>;
  onTrust: () => void;
  onCreate: (text: string, managed: boolean, baseRef?: string) => Promise<boolean>;
  homeEpoch?: number;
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
  onError,
  onSelectRepo,
  onSelectEngine,
  onRegister,
  onTrust,
  onCreate,
  homeEpoch = 0,
}: HomeViewProps) {
  const [path, setPath] = useState('');
  const [draft, setDraft] = useState('');
  const [appliedPlan, setAppliedPlan] = useState<TaskPlan | null>(null);
  const [managed, setManaged] = useState(true);
  const [branchList, setBranchList] = useState<{ repo: string; refs: string[]; error: boolean } | null>(null);
  const [branch, setBranch] = useState('');
  const [addingRepo, setAddingRepo] = useState(false);

  const [plusOpen, setPlusOpen] = useState(false);
  const [wtOpen, setWtOpen] = useState(false);
  const [engineOpen, setEngineOpen] = useState(false);
  const [planOpen, setPlanOpen] = useState(false);
  const [graphOpen, setGraphOpen] = useState(false);

  const plusBtnRef = useRef<HTMLButtonElement>(null);
  const wtBtnRef = useRef<HTMLButtonElement>(null);
  const engineBtnRef = useRef<HTMLButtonElement>(null);
  const draftRef = useRef<HTMLTextAreaElement>(null);
  const submitting = useRef(false);
  const registering = useRef(false);

  const selectedRepo = repos.find((repo) => repo.id === selectedRepoId) ?? null;
  // 普通文件夹没有仓库配置与钩子，不需要信任预览；Git 仓库沿用原信任门禁。
  const trusted = !!selectedRepo && (selectedRepo.isGit === false || (!!preview && selectedRepo.trusted === preview.hash));
  // 未绑定仓库或普通文件夹时隔离不可用，UI 一律按生效模式显示（#462）。
  const effectiveManaged = effectiveManagedMode(managed, selectedRepo);

  useEffect(() => {
    if (!effectiveManaged || !trusted || !selectedRepoId || selectedRepo?.isGit === false) return;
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
    return () => {
      active = false;
    };
  }, [effectiveManaged, trusted, selectedRepoId, selectedRepo?.isGit]);

  const localBranches = branchList?.repo === selectedRepoId ? branchList : null;
  const baseRef = effectiveManaged && localBranches?.refs.includes(branch) ? branch : undefined;
  const branchShort = baseRef
    ? baseRef.startsWith('refs/heads/')
      ? baseRef.slice('refs/heads/'.length)
      : baseRef
    : 'HEAD';
  const branchStatus = branchListStatus({
    effectiveManaged,
    trusted,
    loaded: localBranches,
  });
  const branchLabel =
    branchStatus === 'ready'
      ? branchShort
      : branchStatus === 'loading'
        ? '…'
        : branchStatus === 'error'
          ? '分支不可用'
          : null;

  const selectedEngine = engines.find((engine) => engine.id === selectedEngineId);
  const plannedPrompt = appliedPlan ? buildTaskPlanPrompt(appliedPlan) : null;
  const outgoing = plannedPrompt ?? draft;
  const canSubmit = canOfferSessionLaunch(
    outgoing,
    selectedRepoId,
    trusted,
    selectedEngine?.status,
    busy,
  );
  const showAddRepoCard = homepageShowsAddRepoCard(addingRepo);
  const blockReason = composerBlockReason(
    !!selectedRepo,
    trusted,
    preview ? 'ready' : previewError ? 'failed' : previewLoading ? 'loading' : 'missing',
  );

  // 信任完成前 composer 禁用并明示原因；信任后把主焦点交回任务框（草稿保留）。
  const wasTrusted = useRef(trusted);
  useEffect(() => {
    if (trusted && !wasTrusted.current) draftRef.current?.focus();
    wasTrusted.current = trusted;
  }, [trusted]);

  useEffect(() => {
    setAddingRepo(false);
  }, [homeEpoch]);

  const submit = async () => {
    if (!canSubmit || submitting.current) return;
    submitting.current = true;
    try {
      if (await onCreate(outgoing.trim(), effectiveManaged, baseRef)) {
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
    <section className="scrollbar-thin flex min-h-0 flex-1 flex-col items-center justify-center overflow-y-auto px-6 pb-16 pt-8">
      <div className="flex w-full max-w-[680px] flex-col items-center">
        {error && (
          <div
            role="alert"
            className="mb-4 w-full rounded-[var(--radius-md)] border border-danger-border bg-danger-soft px-3.5 py-2.5 text-xs leading-relaxed text-danger"
          >
            {error}
          </div>
        )}

        {showAddRepoCard && (
          <div className="glass-composer w-full p-5">
            <div className="flex items-center gap-2 text-sm font-medium text-foreground">
              <FolderGit2 size={16} />
              <span>打开本地文件夹</span>
            </div>
            <div className="mt-3.5 flex gap-2">
              <Input
                aria-label="文件夹路径"
                value={path}
                readOnly={busy}
                onChange={(event) => setPath(event.target.value)}
                placeholder="D:\Code\project"
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.nativeEvent.isComposing) void register();
                }}
              />
              <Button onClick={register} disabled={!path.trim() || busy}>
                接入
              </Button>
              <Button variant="ghost" onClick={() => setAddingRepo(false)}>
                取消
              </Button>
            </div>
            <p className="mt-2.5 text-[12px] leading-relaxed text-muted-foreground">
              普通文件夹也能直接开始；Git 仓库会额外启用隔离工作树与提交记录。
            </p>
          </div>
        )}

        {!showAddRepoCard && (
          <div className="w-full">
            {selectedRepo && selectedRepo.isGit !== false && !preview && previewError && (
              <div className="glass-approval mb-4 p-4">
                <div className="flex items-center gap-2 text-[13px] font-medium text-accent-foreground">
                  <ShieldCheck size={15} />
                  <span>无法读取 {selectedRepo.name} 的配置</span>
                </div>
                <div className="mt-1 break-words text-xs leading-relaxed text-muted-foreground">
                  {previewError}
                </div>
                <Button
                  size="sm"
                  className="mt-3"
                  onClick={onReloadPreview}
                  disabled={busy || previewLoading}
                >
                  {previewLoading ? '正在读取…' : '重新读取'}
                </Button>
              </div>
            )}

            {selectedRepo && selectedRepo.isGit !== false && preview && !trusted && (
              <div className="glass-approval mb-4 p-4">
                <div className="flex items-center gap-2 text-[13px] font-medium text-accent-foreground">
                  <ShieldCheck size={15} />
                  <span>确认信任 {selectedRepo.name}</span>
                </div>
                <div className="mt-1 text-xs leading-relaxed text-muted-foreground">
                  信任后才允许运行仓库内的 Vela 配置与钩子。
                </div>
                {preview.config.trim() && (
                  <details className="mt-2 text-xs text-muted-foreground">
                    <summary className="cursor-pointer select-none">配置预览</summary>
                    <pre className="scrollbar-thin mt-2 max-h-36 overflow-auto rounded-[var(--radius-sm)] bg-card/75 p-2.5 font-mono text-[11px]">
                      {preview.config}
                    </pre>
                  </details>
                )}
                <div className="mt-3 flex gap-2">
                  <Button size="sm" onClick={onTrust} disabled={busy || previewLoading}>
                    信任并继续
                  </Button>
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={onReloadPreview}
                    disabled={busy || previewLoading}
                  >
                    {previewLoading ? '正在读取…' : '重新读取'}
                  </Button>
                </div>
              </div>
            )}

            {/* Unified 25px Liquid Glass Composer — NO internal divider, NO native <select> */}
            <div className="relative w-full">
              <div className="glass-composer px-[18px] pt-4 pb-3 pr-3.5">
                {plannedPrompt ? (
                  <div className="pb-2.5">
                    <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
                      <span>已应用任务计划</span>
                      <div className="flex items-center gap-1">
                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          disabled={busy || !!blockReason}
                          onClick={() => setPlanOpen(true)}
                        >
                          编辑
                        </Button>
                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          disabled={busy}
                          onClick={() => setAppliedPlan(null)}
                        >
                          移除
                        </Button>
                      </div>
                    </div>
                    <pre
                      aria-label="待发送的任务计划"
                      className="scrollbar-thin mt-1.5 max-h-48 overflow-auto whitespace-pre-wrap break-words font-mono text-xs text-foreground"
                    >
                      {plannedPrompt}
                    </pre>
                  </div>
                ) : (
                  <textarea
                    ref={draftRef}
                    value={draft}
                    disabled={!!blockReason}
                    aria-describedby={blockReason ? 'home-composer-block-reason' : undefined}
                    readOnly={busy}
                    rows={2}
                    onChange={(event) => setDraft(event.target.value)}
                    onKeyDown={(event) => {
                      if (
                        event.key === 'Enter' &&
                        !event.shiftKey &&
                        !event.nativeEvent.isComposing
                      ) {
                        event.preventDefault();
                        void submit();
                      }
                    }}
                    aria-label="任务描述"
                    placeholder={blockReason ?? '输入任务…'}
                    className="block min-h-[52px] w-full resize-none border-0 bg-transparent pr-1 pb-2.5 text-[14px] leading-[1.65] text-foreground outline-none disabled:cursor-not-allowed disabled:opacity-50"
                  />
                )}

                <div className="flex items-center justify-between gap-2.5">
                  <div className="flex min-w-0 items-center gap-1.5">
                    <div className="relative">
                      <button
                        ref={plusBtnRef}
                        type="button"
                        disabled={busy}
                        aria-label="更多操作"
                        aria-expanded={plusOpen}
                        onClick={() => {
                          setWtOpen(false);
                          setEngineOpen(false);
                          setPlusOpen((value) => !value);
                        }}
                        className="hover-surface-strong inline-flex size-[30px] items-center justify-center rounded-full text-muted-foreground hover:text-foreground disabled:opacity-40"
                      >
                        <Plus size={15} />
                      </button>

                      <PopoverPanel
                        open={plusOpen}
                        onOpenChange={setPlusOpen}
                        origin="bottom-left"
                        triggerRef={plusBtnRef}
                        label="更多操作"
                      >
                        <button
                          type="button"
                          disabled={!!blockReason}
                          onClick={() => {
                            setPlusOpen(false);
                            setPlanOpen(true);
                          }}
                          className="hover-surface-strong flex w-full items-center gap-2 rounded-[var(--radius-sm)] px-2.5 py-2 text-left text-[13px] text-foreground disabled:opacity-40"
                        >
                          <ListTodo size={14} className="text-muted-foreground" />
                          <span>{appliedPlan ? '编辑任务计划' : '任务计划'}</span>
                        </button>
                        {selectedRepoId && (
                          <button
                            type="button"
                            disabled={!!blockReason}
                            onClick={() => {
                              setPlusOpen(false);
                              setGraphOpen(true);
                            }}
                            className="hover-surface-strong flex w-full items-center gap-2 rounded-[var(--radius-sm)] px-2.5 py-2 text-left text-[13px] text-foreground disabled:opacity-40"
                          >
                            <Network size={14} className="text-muted-foreground" />
                            <span>多 Agent 任务图</span>
                          </button>
                        )}
                        <div className="my-1 h-px bg-border" />
                        <button
                          type="button"
                          onClick={() => {
                            setPlusOpen(false);
                            setAddingRepo(true);
                          }}
                          className="hover-surface-strong flex w-full items-center gap-2 rounded-[var(--radius-sm)] px-2.5 py-2 text-left text-[13px] text-foreground"
                        >
                          <Folder size={14} className="text-muted-foreground" />
                          <span>打开文件夹 / Git 仓库</span>
                        </button>
                      </PopoverPanel>
                    </div>

                    <div className="relative">
                      <button
                        ref={wtBtnRef}
                        type="button"
                        disabled={busy}
                        aria-label="仓库与分支"
                        aria-expanded={wtOpen}
                        onClick={() => {
                          setPlusOpen(false);
                          setEngineOpen(false);
                          setWtOpen((value) => !value);
                        }}
                        className="inline-flex h-7 max-w-[230px] items-center gap-1.5 rounded-full bg-muted px-2.5 text-[12px] font-medium text-muted-foreground transition-colors duration-150 ease-[var(--ease-out)] hover:bg-active hover:text-foreground disabled:opacity-40"
                      >
                        {effectiveManaged ? <GitBranch size={13} /> : <Folder size={13} />}
                        <span className="truncate">
                          {selectedRepo?.name ?? '选择仓库'}
                          {effectiveManaged && branchLabel && (
                            <>
                              <span className="mx-1 text-faint">·</span>
                              <span>{branchLabel}</span>
                            </>
                          )}
                        </span>
                      </button>

                      <WorktreePopover
                        open={wtOpen}
                        onOpenChange={setWtOpen}
                        triggerRef={wtBtnRef}
                        managed={effectiveManaged}
                        onChangeManaged={(next) => {
                          if (next === effectiveManaged) return;
                          setManaged(next);
                          setBranch('');
                          setBranchList(null);
                        }}
                        repos={repos}
                        selectedRepoId={selectedRepoId}
                        selectedIsGit={isolationAvailable(selectedRepo)}
                        onSelectRepo={(id) => {
                          if (id === selectedRepoId) return;
                          setBranch('');
                          setBranchList(null);
                          onSelectRepo(id);
                        }}
                        branches={localBranches?.refs ?? []}
                        selectedBranch={baseRef}
                        onSelectBranch={setBranch}
                        branchStatus={branchStatus}
                      />
                    </div>
                  </div>

                  <div className="flex shrink-0 items-center gap-1.5">
                    <div className="relative">
                      <button
                        ref={engineBtnRef}
                        type="button"
                        disabled={busy}
                        aria-label="选择引擎"
                        aria-expanded={engineOpen}
                        onClick={() => {
                          setPlusOpen(false);
                          setWtOpen(false);
                          setEngineOpen((value) => !value);
                        }}
                        className="hover-surface-strong inline-flex h-7 items-center gap-1.5 rounded-full px-2 text-[12px] whitespace-nowrap disabled:opacity-40"
                      >
                        <span className="font-medium text-foreground">
                          {selectedEngine?.name ?? selectedEngineId}
                        </span>
                        <span className="text-faint">
                          {selectedEngine?.status === 'verified' ? 'Auto' : '待验证'}
                        </span>
                      </button>

                      <PopoverPanel
                        open={engineOpen}
                        onOpenChange={setEngineOpen}
                        origin="bottom-right"
                        triggerRef={engineBtnRef}
                        label="选择引擎"
                        className="min-w-[210px]"
                      >
                        {engines.filter((engine) => engine.id !== 'mock-acp').map((engine) => {
                          const active = engine.id === selectedEngineId;
                          return (
                            <button
                              key={engine.id}
                              type="button"
                              onClick={() => {
                                onSelectEngine(engine.id);
                                setEngineOpen(false);
                              }}
                              className="hover-surface-strong flex w-full items-center justify-between gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[13px] text-foreground"
                            >
                              <span className="flex min-w-0 items-center gap-2">
                                <span className="truncate">{engine.name}</span>
                                {engine.status !== 'verified' && (
                                  <span className="status-dot bg-amber" />
                                )}
                              </span>
                              {active && <Check size={13} className="shrink-0 text-foreground" />}
                            </button>
                          );
                        })}
                      </PopoverPanel>
                    </div>

                    {!busy && (
                      <ModelPicker
                        disabled={busy}
                        onChanged={() => undefined}
                        onError={onError}
                      />
                    )}

                    <button
                      type="button"
                      onClick={submit}
                      disabled={!canSubmit}
                      aria-describedby={blockReason ? 'home-composer-block-reason' : undefined}
                      title={blockReason ?? undefined}
                      aria-label="开始会话"
                      className="focus-fade inline-flex size-8 shrink-0 items-center justify-center rounded-full bg-primary text-primary-foreground shadow-[0_2px_6px_rgb(31_30_28/18%),inset_0_1px_0_rgb(255_255_255/18%)] hover:opacity-90 disabled:opacity-35"
                    >
                      <ArrowUp size={15} strokeWidth={1.8} />
                    </button>
                  </div>
                </div>
              </div>
            </div>

            {blockReason ? (
              <p
                id="home-composer-block-reason"
                role="status"
                className="mt-3 text-center text-[11px] text-amber"
              >
                {blockReason}
              </p>
            ) : selectedEngine && selectedEngine.status !== 'verified' ? (
              <p className="mt-3 text-center text-[11px] text-amber">
                {selectedEngine.reason || '请在设置中验证当前 Agent。'}
              </p>
            ) : selectedRepoId ? (
              <p className="mt-3 text-center text-[11px] text-muted-foreground">
                {effectiveManaged
                  ? branchStatus === 'error'
                    ? '无法读取本地分支；仍可从当前检出开始。'
                    : '基准分支只决定隔离工作树从哪里开始，不改变交付目标。'
                  : '使用项目现有目录；修改会出现在当前检出中。'}
              </p>
            ) : null}

            <TaskPlanDialog
              draft={draft}
              applied={appliedPlan}
              disabled={busy || !!blockReason}
              onApply={setAppliedPlan}
              open={planOpen}
              onOpenChange={setPlanOpen}
            />
            {selectedRepoId && (
              <TeamTaskGraphDialog
                key={JSON.stringify([graphStorageScope, selectedRepoId])}
                storageScope={graphStorageScope}
                repoId={selectedRepoId}
                disabled={busy || !!blockReason}
                open={graphOpen}
                onOpenChange={setGraphOpen}
              />
            )}
          </div>
        )}
      </div>
    </section>
  );
}
