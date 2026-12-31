import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import {
  Check,
  ChevronDown,
  GitCommitHorizontal,
  History,
  MessageSquarePlus,
  MoreHorizontal,
  Play,
  RefreshCw,
  X,
} from 'lucide-react';
import { api } from '../lib/api';
import type { CommitPreview, Task } from '../lib/types';
import type { TaskStream } from '../app/taskStream';
import { cn } from '../lib/utils';
import {
  diffDisplayNotices,
  DiffRefreshScheduler,
  filterReviewFiles,
  groupReviewDiff,
  LatestReviewRequest,
  type ReviewDiffFile,
} from '../lib/review-diff';
import { VerifyHistory } from './VerifyHistory';
import { IntegrationPreflight } from './IntegrationPreflight';
import { DeliverySummary } from './DeliverySummary';
import { InlineReviewDrafts, type InlineReviewStart } from './InlineReviewDrafts';
import {
  inlineDraftStore,
  inlineReviewRows,
  reviewAnchorLabel,
  type ReviewDraft,
  type ReviewDraftPlacement,
  type ReviewRow,
} from '../lib/inlineReview';
import { verifyRuns } from '../lib/verify-history';
import { Button } from './ui/button';
import { Input } from './ui/input';
import { PopoverPanel } from './ui/popover';
import { IconTooltip } from './ui/tooltip';
import { TaskTerminal } from './TaskTerminal';
import { WorkspacePorts } from './WorkspacePorts';
import { Tabs, TabsContent, TabsList, TabsTrigger } from './ui/tabs';

interface ReviewViewProps {
  task: Task;
  stream: TaskStream;
  portSource: 'local' | 'remote' | 'unavailable';
  inlineScope: string | null;
  reviewPlacement?: ReviewDraftPlacement;
  navigation?: { tab: 'review' | 'verify'; nonce: number };
  sync: {
    onChanged: () => void;
    onError: (message: string) => void;
  };
}

function baseName(path: string) {
  const parts = path.split('/');
  return parts[parts.length - 1] || path;
}

function DiffView({
  diff,
  files,
  allLines,
  inlineScope,
  ready,
  revision,
  reviewPlacement,
  selectedFile,
  onClearFile,
  draftDialog,
  onDraftDialogChange,
}: {
  diff: string;
  files: ReviewDiffFile[];
  allLines: ReviewDiffFile['lines'];
  inlineScope?: string;
  ready: boolean;
  revision: number;
  reviewPlacement?: ReviewDraftPlacement;
  selectedFile: string | null;
  onClearFile: () => void;
  draftDialog: InlineReviewStart | null;
  onDraftDialogChange: (next: InlineReviewStart | null) => void;
}) {
  const returnFocus = useRef<HTMLElement | null>(null);
  const drafts = useSyncExternalStore(inlineDraftStore.subscribe, () =>
    inlineDraftStore.read(inlineScope ?? ''),
  );
  const rowPositions = useMemo(() => {
    if (!inlineScope) return new Map<number, ReviewRow>();
    return inlineReviewRows(diff);
  }, [diff, inlineScope]);
  const [expanded, setExpanded] = useState(false);

  const positionsByLine = useMemo(
    () => new Map(allLines.map((line, index) => [line, rowPositions.get(index)])),
    [allLines, rowPositions],
  );
  // Truncation / hidden-file disclosures live on the diff's last lines,
  // which the 400-line cap below hides on oversized diffs; surface them
  // in a banner that is always visible (file menu counts only headers
  // that survived truncation, so the banner carries the full list).
  const notices = useMemo(() => diffDisplayNotices(diff), [diff]);
  const active = files.find((file) => file.path === selectedFile);
  const lines = active?.lines ?? allLines;
  const visible = lines.length > 2000 && !expanded ? lines.slice(0, 400) : lines;

  useEffect(() => {
    setExpanded(false);
  }, [selectedFile]);

  const draftsByKey = useMemo(() => {
    const map = new Map<string, ReviewDraft[]>();
    for (const draft of drafts) {
      const key = `${draft.anchor.path}:${draft.anchor.side}:${draft.anchor.line}`;
      const list = map.get(key);
      if (list) list.push(draft);
      else map.set(key, [draft]);
    }
    return map;
  }, [drafts]);

  const clearDrafts = () => {
    if (!inlineScope || drafts.length === 0) return;
    if (!window.confirm(`清空全部 ${drafts.length} 条审查意见？`)) return;
    for (const draft of drafts) {
      inlineDraftStore.remove(inlineScope, draft.id);
    }
  };

  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
      {selectedFile && !active && files.length > 0 && (
        <div className="flex items-center justify-between border-b border-border px-4 py-1.5 text-xs text-muted-foreground">
          <span>文件已不在当前改动中</span>
          <Button size="sm" variant="ghost" onClick={onClearFile}>
            查看全部
          </Button>
        </div>
      )}

      {notices.map((notice) => (
        <div
          key={notice}
          role="note"
          className="shrink-0 border-b border-border bg-[var(--diff-note-bg)] px-4 py-1.5 text-xs break-words whitespace-pre-wrap text-[var(--color-amber-ink)]"
        >
          {notice}
        </div>
      ))}

      <div key={active?.id ?? 'all'} className="scrollbar-thin min-h-0 flex-1 overflow-auto pb-20">
        {diff.trim() === '' ? (
          <div className="py-20 text-center text-[13px] text-faint">
            当前没有未提交改动
          </div>
        ) : (
          <div className="min-w-max py-2 font-mono text-[12.5px] leading-[1.65]">
            {visible.map((line, index) => {
              const position = positionsByLine.get(line);
              const kind = position?.kind ?? line.kind;
              const anchor = position?.anchor;
              const anchorKey = anchor ? `${anchor.path}:${anchor.side}:${anchor.line}` : null;
              const rowDrafts = anchorKey ? (draftsByKey.get(anchorKey) ?? []) : [];
              const hasDraft = rowDrafts.length > 0;

              if (kind === '@') {
                return (
                  <div
                    key={index}
                    className="my-1 border-y border-border bg-[var(--diff-hunk-bg)] px-4 py-1 text-[11.5px] text-[var(--diff-hunk-fg)] first:mt-0 first:border-t-0"
                  >
                    {line.text}
                  </div>
                );
              }

              if (kind === 'file') {
                return (
                  <div
                    key={index}
                    className="mt-2 border-t border-border bg-[var(--diff-hunk-bg)] px-4 py-1.5 text-[11.5px] font-medium text-muted-foreground first:mt-0 first:border-t-0"
                  >
                    {line.text}
                  </div>
                );
              }

              return (
                <div key={index}>
                  <div
                    className={cn(
                      'group flex whitespace-pre pr-4 transition-colors duration-100',
                      kind === '+' && 'bg-[var(--diff-add-bg)] text-[var(--diff-add-fg)]',
                      kind === '-' && 'bg-[var(--diff-del-bg)] text-[var(--diff-del-fg)]',
                      hasDraft && 'bg-[var(--diff-note-bg)]',
                      kind === ' ' && !hasDraft && 'text-foreground hover:bg-muted/45',
                    )}
                  >
                    {inlineScope && (
                      <span className="flex w-7 shrink-0 items-center justify-center">
                        {anchor && ready && (
                          <button
                            type="button"
                            aria-label={`评论 ${reviewAnchorLabel(anchor)}`}
                            title="评论此行"
                            className="rounded p-0.5 text-faint opacity-0 transition-opacity duration-120 group-hover:opacity-100 hover:bg-[rgb(128_124_116/14%)] hover:text-foreground focus-visible:opacity-100"
                            onClick={(event) => {
                              returnFocus.current = event.currentTarget;
                              onDraftDialogChange({ anchor, revision });
                            }}
                          >
                            <MessageSquarePlus size={13} />
                          </button>
                        )}
                      </span>
                    )}
                    <span className="w-10 shrink-0 select-none pr-2 text-right text-[11px] text-faint tabular-nums">
                      {(position ? position.old : line.old) ?? ''}
                    </span>
                    <span className="w-10 shrink-0 select-none pr-2.5 text-right text-[11px] text-faint tabular-nums">
                      {(position ? position.new : line.new) ?? ''}
                    </span>
                    <span>{line.text}</span>
                  </div>

                  {rowDrafts.map((draft) => (
                    <div
                      key={draft.id}
                      className="mx-4 my-1 ml-[108px] flex items-center justify-between gap-3 rounded-[var(--radius-sm)] border border-amber-border bg-[var(--diff-note-bg)] px-2.5 py-1 font-sans text-[12px] text-[var(--color-amber-ink)]"
                    >
                      <button
                        type="button"
                        onClick={(event) => {
                          returnFocus.current = event.currentTarget;
                          onDraftDialogChange(true);
                        }}
                        className="min-w-0 flex-1 truncate text-left"
                      >
                        <span className="font-mono font-semibold">L{draft.anchor.line}</span>
                        <span className="mx-1.5 opacity-60">·</span>
                        <span>{draft.comment}</span>
                        {draft.stale && <span className="ml-2 text-[11px] opacity-75">（已过期）</span>}
                      </button>
                      {inlineScope && (
                        <button
                          type="button"
                          aria-label="删除意见"
                          onClick={() => inlineDraftStore.remove(inlineScope, draft.id)}
                          className="inline-flex shrink-0 opacity-65 hover:opacity-100"
                        >
                          <X size={13} />
                        </button>
                      )}
                    </div>
                  ))}
                </div>
              );
            })}

            {lines.length > 2000 && !expanded && (
              <div className="border-t border-border p-3 text-center">
                <Button size="sm" variant="secondary" onClick={() => setExpanded(true)}>
                  展开全部 {lines.length} 行
                </Button>
              </div>
            )}
          </div>
        )}
      </div>

      {/* Smoked charcoal floating review pill — NO backdrop scrim */}
      {inlineScope && drafts.length > 0 && (
        <div
          role="status"
          className="glass-float-pill absolute bottom-4 left-1/2 z-20 inline-flex h-[38px] items-center gap-2 pr-2 pl-4 text-[13px] font-medium whitespace-nowrap"
        >
          <span className="tabular-nums">{drafts.length} 条意见</span>
          <button
            type="button"
            onClick={(event) => {
              returnFocus.current = event.currentTarget;
              onDraftDialogChange(true);
            }}
            className="inline-flex h-[26px] items-center gap-1.5 rounded-full bg-white/14 px-2.5 text-[12px] font-medium text-inherit transition-colors duration-150 hover:bg-white/22 dark:bg-black/10 dark:hover:bg-black/18"
          >
            <span>发送给 Agent</span>
            <span className="text-[11px] opacity-65">↵</span>
          </button>
          <button
            type="button"
            aria-label="清空审查意见"
            onClick={clearDrafts}
            className="inline-flex size-6 items-center justify-center rounded-full text-inherit opacity-65 hover:bg-white/12 hover:opacity-100 dark:hover:bg-black/10"
          >
            <X size={13} />
          </button>
        </div>
      )}

      {inlineScope && draftDialog && (
        <InlineReviewDrafts
          start={draftDialog}
          scope={inlineScope}
          diff={diff}
          revision={revision}
          ready={ready}
          drafts={drafts}
          reviewPlacement={reviewPlacement}
          returnFocus={returnFocus.current}
          onClose={() => onDraftDialogChange(null)}
        />
      )}
    </div>
  );
}

export function ReviewView({
  task,
  stream,
  portSource,
  inlineScope,
  reviewPlacement,
  navigation,
  sync: { onChanged, onError },
}: ReviewViewProps) {
  const transcript = useSyncExternalStore(stream.subscribe, stream.reviewSnapshot);
  const [tab, setTab] = useState<string>(navigation?.tab ?? 'review');
  const [verifyRunId, setVerifyRunId] = useState('');
  const requestedTab = navigation?.tab;
  const navigationNonce = navigation?.nonce;
  useEffect(() => {
    if (requestedTab) setTab(requestedTab);
  }, [requestedTab, navigationNonce]);

  const [diff, setDiff] = useState('');
  const [diffReady, setDiffReady] = useState(false);
  const [diffRevision, setDiffRevision] = useState(0);
  const [preflightEpoch, invalidatePreflight] = useState(0);
  const acceptedWorkspaceDiff = useRef<string | null>(null);
  const [commitMessage, setCommitMessage] = useState('');
  const [preview, setPreview] = useState<CommitPreview | null>(null);
  const [busy, setBusy] = useState(false);

  const [selectedFile, setSelectedFile] = useState<string | null>(null);
  const [fileQuery, setFileQuery] = useState('');
  const [fileMenuOpen, setFileMenuOpen] = useState(false);
  const [actionsOpen, setActionsOpen] = useState(false);
  const [draftDialog, setDraftDialog] = useState<InlineReviewStart | null>(null);
  const [showExtras, setShowExtras] = useState<'none' | 'summary' | 'preflight'>('none');

  const fileBtnRef = useRef<HTMLButtonElement>(null);
  const actionsBtnRef = useRef<HTMLButtonElement>(null);
  const diffRequest = useRef(new LatestReviewRequest());
  const previewRequest = useRef(new LatestReviewRequest());
  const loadDiffRef = useRef<() => Promise<void>>(async () => {});
  const diffScheduler = useRef(
    new DiffRefreshScheduler(() => void loadDiffRef.current()),
  );

  // Refreshing the working diff must not discard a commit preview the
  // user is reading (issue #146): the preview stays until cancelled,
  // committed, or superseded by a checkpoint action, and the backend
  // revalidates head/tree at commit time if the tree moved meanwhile.
  const loadDiff = useCallback(async () => {
    diffScheduler.current.cancel();
    const isCurrent = diffRequest.current.begin();
    invalidatePreflight((epoch) => epoch + 1);
    try {
      const nextDiff = await api.diff(task.id);
      if (isCurrent()) {
        if (inlineScope) inlineDraftStore.observe(inlineScope, nextDiff);
        if (acceptedWorkspaceDiff.current !== nextDiff) {
          acceptedWorkspaceDiff.current = nextDiff;
          setDiffRevision((revision) => revision + 1);
        }
        setDiff(nextDiff);
        setDiffReady(true);
      }
    } catch (error) {
      if (isCurrent()) onError(String(error));
    }
  }, [task.id, onError, inlineScope]);

  useEffect(() => {
    loadDiffRef.current = loadDiff;
  }, [loadDiff]);

  const handledDiff = useRef<{ task: string; diffSeq: number; urgentSeq: number } | null>(null);
  useEffect(() => {
    const previous = handledDiff.current;
    const urgent =
      !previous || previous.task !== task.id || previous.urgentSeq !== transcript.diffUrgentSeq;
    const changed =
      !previous || previous.task !== task.id || previous.diffSeq !== transcript.diffSeq;
    handledDiff.current = {
      task: task.id,
      diffSeq: transcript.diffSeq,
      urgentSeq: transcript.diffUrgentSeq,
    };
    // Settlement (and first load / task switch) refreshes now; bursts of
    // tool results coalesce into one pull (issue #146).
    if (urgent) void loadDiff();
    else if (changed) diffScheduler.current.request();
  }, [task.id, transcript.diffSeq, transcript.diffUrgentSeq, loadDiff]);

  useEffect(() => {
    const scheduler = diffScheduler.current;
    const pendingDiff = diffRequest.current;
    const pendingPreview = previewRequest.current;
    return () => {
      scheduler.cancel();
      pendingDiff.invalidate();
      pendingPreview.invalidate();
      // The refresh effect records what it handled before the request
      // settles; this cleanup invalidates that request, so forget the
      // record too. Otherwise a StrictMode effect replay (or any
      // remount reusing these refs) sees the preserved record, skips
      // the initial load, and leaves an empty diff until the next event.
      handledDiff.current = null;
    };
  }, []);

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    try {
      await action();
      onChanged();
    } catch (error) {
      onError(String(error));
    } finally {
      setBusy(false);
    }
  };

  const activeDiff = preview?.diff ?? diff;
  const { files, lines: allLines } = useMemo(() => groupReviewDiff(activeDiff), [activeDiff]);
  const filteredFiles = useMemo(() => filterReviewFiles(files, fileQuery), [files, fileQuery]);
  const activeFileObj = files.find((file) => file.path === selectedFile);
  const stats = useMemo(
    () =>
      activeFileObj
        ? { added: activeFileObj.added, removed: activeFileObj.removed }
        : files.reduce(
            (total, file) => ({
              added: total.added + file.added,
              removed: total.removed + file.removed,
            }),
            { added: 0, removed: 0 },
          ),
    [activeFileObj, files],
  );

  const verifyRows = transcript.rows.filter(
    (row): row is Extract<typeof row, { kind: 'verify' }> => row.kind === 'verify',
  );
  const runs = useMemo(() => verifyRuns(verifyRows), [verifyRows]);
  const latestRun = runs[0];
  const verifyAllPassed =
    Boolean(latestRun) &&
    latestRun.steps.length > 0 &&
    latestRun.steps.every((step) => step.status === 'passed');

  const openCommitPreview = () => {
    setActionsOpen(false);
    void run(async () => {
      const isCurrent = previewRequest.current.begin();
      try {
        const nextPreview = await api.previewCommit(task.id);
        if (isCurrent() && nextPreview.task === task.id) setPreview(nextPreview);
      } catch (error) {
        if (isCurrent()) throw error;
      }
    });
  };

  return (
    <aside className="flex min-w-0 flex-1 flex-col bg-transparent">
      <Tabs
        value={tab}
        onValueChange={(next) => {
          setTab(next);
          if (next === 'review') void loadDiff();
        }}
        className="flex min-h-0 flex-1 flex-col"
      >
        {/* 44px ReviewHeader */}
        <div className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-border px-3.5">
          <TabsList>
            <TabsTrigger value="review">Diff</TabsTrigger>
            <TabsTrigger value="verify">
              <span>Verify</span>
              {verifyAllPassed && <span className="status-dot bg-success" aria-label="已通过" />}
            </TabsTrigger>
            <TabsTrigger value="terminal">Shell</TabsTrigger>
          </TabsList>

          {tab === 'review' && (
            <div className="flex min-w-0 items-center gap-2">
              {files.length > 0 && (
                <div className="relative flex min-w-0 items-center gap-2">
                  <button
                    ref={fileBtnRef}
                    type="button"
                    aria-label="切换改动文件"
                    aria-expanded={fileMenuOpen}
                    onClick={() => {
                      setActionsOpen(false);
                      setFileMenuOpen((value) => !value);
                    }}
                    className="hover-surface inline-flex h-7 max-w-[190px] items-center gap-1 rounded-[var(--radius-sm)] px-2 font-mono text-[12px] font-medium text-foreground"
                  >
                    <span className="truncate">
                      {activeFileObj ? baseName(activeFileObj.path) : `全部文件 (${files.length})`}
                    </span>
                    <ChevronDown size={12} className="shrink-0 text-faint" />
                  </button>

                  {(stats.added > 0 || stats.removed > 0) && (
                    <span className="hidden shrink-0 items-center gap-1.5 font-mono text-[12px] tabular-nums sm:inline-flex">
                      <span className="text-success">+{stats.added}</span>
                      <span className="text-danger">-{stats.removed}</span>
                    </span>
                  )}

                  <PopoverPanel
                    open={fileMenuOpen}
                    onOpenChange={setFileMenuOpen}
                    origin="top-right"
                    triggerRef={fileBtnRef}
                    label="改动文件"
                    className="w-[272px]"
                  >
                    <div className="mb-1.5 px-1 pt-0.5">
                      <Input
                        aria-label="筛选改动文件"
                        placeholder="筛选文件…"
                        value={fileQuery}
                        onChange={(event) => setFileQuery(event.target.value)}
                        className="h-7 text-[12px]"
                      />
                    </div>
                    <div className="scrollbar-thin max-h-64 overflow-y-auto">
                      <button
                        type="button"
                        onClick={() => {
                          setSelectedFile(null);
                          setFileMenuOpen(false);
                        }}
                        className="hover-surface-strong flex w-full items-center justify-between gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[12px] text-foreground"
                      >
                        <span>全部文件 ({files.length})</span>
                        {!selectedFile && <Check size={12} />}
                      </button>
                      {filteredFiles.map((file) => {
                        const s = { added: file.added, removed: file.removed };
                        const active = file.path === selectedFile;
                        return (
                          <button
                            key={file.id}
                            type="button"
                            onClick={() => {
                              setSelectedFile(file.path);
                              setFileMenuOpen(false);
                            }}
                            className="hover-surface-strong flex w-full items-center justify-between gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left font-mono text-[12px] text-foreground"
                          >
                            <span className="min-w-0 truncate">{file.path}</span>
                            <span className="flex shrink-0 items-center gap-1.5 text-[11px] tabular-nums">
                              <span className="text-success">+{s.added}</span>
                              <span className="text-danger">-{s.removed}</span>
                              {active && <Check size={12} className="text-foreground" />}
                            </span>
                          </button>
                        );
                      })}
                      {filteredFiles.length === 0 && (
                        <div className="px-2.5 py-3 text-center text-xs text-faint">
                          没有匹配的文件
                        </div>
                      )}
                    </div>
                  </PopoverPanel>
                </div>
              )}

              <IconTooltip label="刷新 Diff">
                <button
                  type="button"
                  onClick={loadDiff}
                  aria-label="刷新 Diff"
                  className="hover-surface inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground"
                >
                  <RefreshCw size={13} />
                </button>
              </IconTooltip>

              <div className="relative">
                <button
                  ref={actionsBtnRef}
                  type="button"
                  aria-label="更多审查操作"
                  aria-expanded={actionsOpen}
                  onClick={() => {
                    setFileMenuOpen(false);
                    setActionsOpen((value) => !value);
                  }}
                  className="hover-surface inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground"
                >
                  <MoreHorizontal size={15} />
                </button>

                <PopoverPanel
                  open={actionsOpen}
                  onOpenChange={setActionsOpen}
                  origin="top-right"
                  triggerRef={actionsBtnRef}
                  label="审查操作"
                  className="min-w-[188px]"
                >
                  <button
                    type="button"
                    disabled={busy}
                    onClick={openCommitPreview}
                    className="hover-surface-strong flex w-full items-center gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[13px] text-foreground disabled:opacity-40"
                  >
                    <GitCommitHorizontal size={13} className="text-muted-foreground" />
                    <span>预览提交</span>
                  </button>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => {
                      setActionsOpen(false);
                      void run(async () => {
                        await api.checkpoint(task.id, false);
                        setPreview(null);
                        await loadDiff();
                      });
                    }}
                    className="hover-surface-strong flex w-full items-center gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[13px] text-foreground disabled:opacity-40"
                  >
                    <History size={13} className="text-muted-foreground" />
                    <span>创建检查点</span>
                  </button>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => {
                      setActionsOpen(false);
                      void run(async () => {
                        if (!window.confirm('回退到最近检查点？当前未提交改动会被覆盖。可备份的改动会先另存为检查点。')) return;
                        await api.checkpoint(task.id, true);
                        setPreview(null);
                        await loadDiff();
                      });
                    }}
                    className="hover-surface-strong flex w-full items-center gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[13px] text-foreground disabled:opacity-40"
                  >
                    <span>回退检查点</span>
                  </button>
                  <div className="my-1 h-px bg-border" />
                  {inlineScope && (
                    <button
                      type="button"
                      onClick={() => {
                        setActionsOpen(false);
                        setDraftDialog(true);
                      }}
                      className="hover-surface-strong flex w-full items-center justify-between gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[13px] text-foreground"
                    >
                      <span>审查草稿</span>
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => {
                      setActionsOpen(false);
                      setShowExtras((current) => (current === 'summary' ? 'none' : 'summary'));
                    }}
                    className="hover-surface-strong flex w-full items-center justify-between gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[13px] text-foreground"
                  >
                    <span>PR 交付摘要</span>
                    {showExtras === 'summary' && <Check size={12} />}
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setActionsOpen(false);
                      setShowExtras((current) => (current === 'preflight' ? 'none' : 'preflight'));
                    }}
                    className="hover-surface-strong flex w-full items-center justify-between gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[13px] text-foreground"
                  >
                    <span>本地集成预检</span>
                    {showExtras === 'preflight' && <Check size={12} />}
                  </button>
                </PopoverPanel>
              </div>
            </div>
          )}
        </div>

        <TabsContent value="review" className="mt-0 flex min-h-0 flex-1 flex-col overflow-hidden">
          {preview && (
            <div className="border-b border-border bg-muted/40 px-4 py-2.5">
              <div className="flex items-center gap-2">
                <Input
                  value={commitMessage}
                  onChange={(event) => setCommitMessage(event.target.value)}
                  placeholder="提交说明"
                  className="h-8 text-[13px]"
                />
                <Button
                  size="sm"
                  disabled={busy || !commitMessage.trim()}
                  onClick={() =>
                    run(async () => {
                      await api.commit(preview, commitMessage.trim());
                      setPreview(null);
                      setCommitMessage('');
                      await loadDiff();
                    })
                  }
                >
                  提交
                </Button>
                <Button size="sm" variant="ghost" onClick={() => setPreview(null)}>
                  取消
                </Button>
              </div>
              <div className="mt-1.5 text-[11px] text-muted-foreground">
                将提交当前工作树的全部改动到 {task.branch}
                {selectedFile && activeFileObj ? '；当前仅预览所选文件。' : '。'}
              </div>
            </div>
          )}

          {showExtras === 'summary' && (
            <div className="border-b border-border px-4 py-3">
              <DeliverySummary key={task.id} task={task} verification={verifyRows} />
            </div>
          )}
          {showExtras === 'preflight' && (
            <div className="border-b border-border px-4 py-3">
              <IntegrationPreflight
                key={JSON.stringify([inlineScope, task.id, preflightEpoch, portSource])}
                task={task.id}
                available={!!inlineScope && portSource !== 'unavailable'}
              />
            </div>
          )}

          <DiffView
            key={`${task.id}:${preview ? 'preview' : 'working'}`}
            diff={activeDiff}
            files={files}
            allLines={allLines}
            inlineScope={preview ? undefined : (inlineScope ?? undefined)}
            reviewPlacement={reviewPlacement}
            ready={diffReady}
            revision={diffRevision}
            selectedFile={selectedFile}
            onClearFile={() => setSelectedFile(null)}
            draftDialog={draftDialog}
            onDraftDialogChange={setDraftDialog}
          />
        </TabsContent>

        <TabsContent value="verify" className="relative mt-0 flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="flex shrink-0 items-center justify-between gap-2 px-4 pt-3 pb-1">
            <div className="flex items-center gap-1.5">
              <Button
                size="sm"
                disabled={busy}
                onClick={() => run(() => api.verify(task.id, 'fast'))}
              >
                <Play size={13} strokeWidth={1.6} />
                快速验收
              </Button>
              <Button
                size="sm"
                variant="secondary"
                disabled={busy}
                onClick={() => run(() => api.verify(task.id, 'full'))}
              >
                完整验收
              </Button>
            </div>
          </div>

          <VerifyHistory
            key={task.id}
            taskId={task.id}
            rows={verifyRows}
            selected={verifyRunId}
            onSelect={setVerifyRunId}
          />

          <div className="pointer-events-none absolute right-4 bottom-4">
            <Button
              size="sm"
              disabled={busy}
              onClick={() => {
                setTab('review');
                openCommitPreview();
              }}
              className="pointer-events-auto shadow-panel"
            >
              交付改动
            </Button>
          </div>
        </TabsContent>

        <TabsContent value="terminal" className="mt-0 flex min-h-0 flex-1 flex-col gap-2 overflow-hidden p-3">
          {tab === 'terminal' && (
            <>
              <WorkspacePorts task={task} source={portSource} />
              <TaskTerminal
                key={task.id}
                taskId={task.id}
                serverOpen={task.terminal_open}
                onChanged={onChanged}
              />
            </>
          )}
        </TabsContent>
      </Tabs>
    </aside>
  );
}
