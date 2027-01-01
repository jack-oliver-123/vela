import type { RefObject } from 'react';
import { Check, Folder, FolderPlus, GitBranch } from 'lucide-react';
import type { Repository } from '../../lib/types';
import { cn } from '../../lib/utils';
import { PopoverPanel } from '../ui/popover';

export function WorktreePopover({
  open,
  onOpenChange,
  triggerRef,
  managed,
  onChangeManaged,
  repos,
  selectedRepoId,
  selectedIsGit,
  onSelectRepo,
  branches,
  selectedBranch,
  onSelectBranch,
  branchStatus,
  onOpenAddRepo,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  triggerRef: RefObject<HTMLElement | null>;
  managed: boolean;
  onChangeManaged: (managed: boolean) => void;
  repos: Repository[];
  selectedRepoId: string | null;
  selectedIsGit: boolean;
  onSelectRepo: (id: string) => void;
  branches: readonly string[];
  selectedBranch: string | undefined;
  onSelectBranch: (ref: string) => void;
  branchStatus: 'loading' | 'error' | 'ready' | 'unavailable';
  onOpenAddRepo?: () => void;
}) {
  const modeIndex = managed ? 0 : 1;

  return (
    <PopoverPanel
      open={open}
      onOpenChange={onOpenChange}
      origin="top-left"
      triggerRef={triggerRef}
      label="仓库与分支"
      className="home-worktree-menu scrollbar-thin max-h-[42vh] w-[280px] min-w-0 overflow-y-auto"
    >
      <div className="px-1 pb-1 text-[11px] leading-relaxed text-muted-foreground">工作位置</div>

      {/* Segmented work-location switch with explicit labels */}
      <div
        role="tablist"
        aria-label="工作位置"
        className="glass-track relative mb-1.5 grid grid-cols-2 items-center p-[2px]"
      >
        <span
          aria-hidden="true"
          className="glass-thumb pointer-events-none absolute top-[2px] bottom-[2px] left-[2px] w-[calc(50%-2px)] transition-transform duration-200 ease-[var(--ease-out)]"
          style={{ transform: `translateX(${modeIndex * 100}%)` }}
        />
        <button
          type="button"
          role="tab"
          disabled={!selectedIsGit}
          aria-selected={managed}
          aria-label="隔离工作树"
          onClick={() => onChangeManaged(true)}
          className={cn(
            'relative z-10 inline-flex h-[26px] items-center justify-center gap-1.5 rounded-full px-2 text-[12px] font-medium whitespace-nowrap transition-colors duration-150 disabled:opacity-40',
            managed ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
          )}
        >
          <GitBranch size={13} />
          <span>隔离工作树</span>
        </button>
        <button
          type="button"
          role="tab"
          disabled={!selectedRepoId}
          aria-selected={!managed}
          aria-label="项目目录"
          onClick={() => onChangeManaged(false)}
          className={cn(
            'relative z-10 inline-flex h-[26px] items-center justify-center gap-1.5 rounded-full px-2 text-[12px] font-medium whitespace-nowrap transition-colors duration-150 disabled:opacity-40',
            !managed ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
          )}
        >
          <Folder size={13} />
          <span>项目目录</span>
        </button>
      </div>

      {!selectedIsGit && (
        <p className="mb-1.5 px-1 text-[11px] leading-relaxed text-muted-foreground">
          {selectedRepoId
            ? '普通文件夹不支持隔离工作树与分支。'
            : '先选择或添加仓库，才能使用隔离工作树。'}
        </p>
      )}

      <div className="min-w-0">
        {(repos.length > 1 || (repos.length === 1 && !selectedRepoId)) && (
          <div className="mb-1">
            <div className="px-2.5 py-1 text-[11px] text-muted-foreground">工作目录</div>
            {repos.map((repo) => {
              const active = repo.id === selectedRepoId;
              return (
                <button
                  key={repo.id}
                  type="button"
                  onClick={() => {
                    onSelectRepo(repo.id);
                    if (!managed) onOpenChange(false);
                  }}
                  className="hover-surface-strong flex w-full items-center justify-between gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[13px] text-foreground"
                >
                  <span className="truncate">{repo.name}</span>
                  {active && <Check size={13} className="shrink-0 text-foreground" />}
                </button>
              );
            })}
            {(branchStatus === 'ready' || branchStatus === 'error') && <div className="my-1 h-px bg-border" />}
          </div>
        )}

        {branchStatus === 'loading' && (
          <div className="px-2.5 py-2 text-[12px] text-faint">正在读取本地分支…</div>
        )}
        {branchStatus === 'error' && (
          <div className="px-2.5 py-1.5 text-[11px] leading-relaxed text-amber">
            无法读取本地分支；仍可从当前检出开始。
          </div>
        )}

        {(branchStatus === 'ready' || branchStatus === 'error') && (
          <div>
            <div className="px-2.5 py-1 text-[11px] text-muted-foreground">基准分支</div>
            <button
              type="button"
              onClick={() => {
                onSelectBranch('');
                onOpenChange(false);
              }}
              className="hover-surface-strong flex w-full items-center justify-between gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[13px] text-foreground"
            >
              <span className="truncate">当前检出</span>
              {!selectedBranch && <Check size={13} className="shrink-0 text-foreground" />}
            </button>
            {branchStatus === 'ready' && branches.map((ref) => {
              const name = ref.startsWith('refs/heads/') ? ref.slice('refs/heads/'.length) : ref;
              const active = selectedBranch === ref;
              return (
                <button
                  key={ref}
                  type="button"
                  onClick={() => {
                    onSelectBranch(ref);
                    onOpenChange(false);
                  }}
                  className="hover-surface-strong flex w-full items-center justify-between gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left font-mono text-[12px] text-foreground"
                >
                  <span className="truncate">{name}</span>
                  {active && <Check size={13} className="shrink-0 text-foreground" />}
                </button>
              );
            })}
          </div>
        )}

        {repos.length === 1 && selectedRepoId && branchStatus === 'unavailable' && (
          <div className="flex items-center justify-between gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-[13px] text-foreground">
            <span className="truncate">{repos[0].name}</span>
            <Check size={13} className="shrink-0 text-foreground" />
          </div>
        )}
      </div>

      {onOpenAddRepo && (
        <div className="mt-1.5 border-t border-border pt-1.5">
          <button
            type="button"
            onClick={() => {
              onOpenChange(false);
              onOpenAddRepo();
            }}
            className="hover-surface-strong flex w-full items-center gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[12px] text-foreground"
          >
            <FolderPlus size={14} className="text-muted-foreground" />
            <span>打开文件夹 / Git 仓库</span>
          </button>
        </div>
      )}

      <div className="mt-1 border-t border-border px-2.5 pt-1.5 text-[11px] leading-relaxed text-faint">
        {managed
          ? '隔离工作树：从基准分支新建，不改动当前检出。'
          : selectedRepoId
            ? '项目目录：直接在当前检出修改。'
            : '未绑定仓库时，将新建会话工作区开始。'}
      </div>
    </PopoverPanel>
  );
}
