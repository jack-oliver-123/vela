import type { RefObject } from 'react';
import { Check, Folder, GitBranch } from 'lucide-react';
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
  onSelectRepo,
  branches,
  selectedBranch,
  onSelectBranch,
  showBranches,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  triggerRef: RefObject<HTMLElement | null>;
  managed: boolean;
  onChangeManaged: (managed: boolean) => void;
  repos: Repository[];
  selectedRepoId: string | null;
  onSelectRepo: (id: string) => void;
  branches: readonly string[];
  selectedBranch: string | undefined;
  onSelectBranch: (ref: string) => void;
  showBranches: boolean;
}) {
  const modeIndex = managed ? 0 : 1;

  return (
    <PopoverPanel
      open={open}
      onOpenChange={onOpenChange}
      origin="bottom-left"
      triggerRef={triggerRef}
      label="仓库与分支"
      className="min-w-[248px] max-w-[300px]"
    >
      {/* Pure-icon segmented switch [GitBranch | Folder] — zero prose */}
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
          aria-selected={managed}
          aria-label="分支"
          onClick={() => onChangeManaged(true)}
          className={cn(
            'relative z-10 inline-flex h-[26px] items-center justify-center rounded-full transition-colors duration-150',
            managed ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
          )}
        >
          <GitBranch size={13} />
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={!managed}
          aria-label="目录"
          onClick={() => onChangeManaged(false)}
          className={cn(
            'relative z-10 inline-flex h-[26px] items-center justify-center rounded-full transition-colors duration-150',
            !managed ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
          )}
        >
          <Folder size={13} />
        </button>
      </div>

      <div className="scrollbar-thin max-h-64 overflow-y-auto">
        {repos.length > 1 && (
          <div className="mb-1">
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
            {showBranches && <div className="my-1 h-px bg-border" />}
          </div>
        )}

        {showBranches && (
          <div>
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
            {branches.map((ref) => {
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

        {repos.length === 1 && !showBranches && (
          <div className="flex items-center justify-between gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-[13px] text-foreground">
            <span className="truncate">{repos[0].name}</span>
            <Check size={13} className="shrink-0 text-foreground" />
          </div>
        )}
      </div>
    </PopoverPanel>
  );
}
