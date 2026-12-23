import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import {
  GitCommitHorizontal,
  History,
  MessageSquarePlus,
  Play,
  RefreshCw,
} from 'lucide-react';
import { api } from '../lib/api';
import type { CommitPreview, Task, TranscriptState } from '../lib/types';
import { cn } from '../lib/utils';
import { filterReviewFiles, groupReviewDiff, LatestReviewRequest } from '../lib/review-diff';
import { VerifyHistory } from './VerifyHistory';
import { IntegrationPreflight } from './IntegrationPreflight';
import { DeliverySummary } from './DeliverySummary';
import { InlineReviewDrafts, type InlineReviewStart } from './InlineReviewDrafts';
import { inlineDraftStore, inlineReviewRows, reviewAnchorLabel, type ReviewDraftPlacement, type ReviewRow } from '../lib/inlineReview';
import { Button } from './ui/button';
import { Input } from './ui/input';
import { TaskTerminal } from './TaskTerminal';
import { WorkspacePorts } from './WorkspacePorts';
import { Tabs, TabsContent, TabsList, TabsTrigger } from './ui/tabs';

interface ReviewViewProps {
  task: Task;
  transcript: TranscriptState;
  portSource: 'local' | 'remote' | 'unavailable';
  inlineScope: string | null;
  reviewPlacement?: ReviewDraftPlacement;
  navigation?: { tab: 'review' | 'verify'; nonce: number };
  sync: {
    onChanged: () => void;
    onError: (message: string) => void;
  };
}

function DiffView({ diff, inlineScope, ready, revision, reviewPlacement }: {
  diff: string;
  inlineScope?: string;
  ready: boolean;
  revision: number;
  reviewPlacement?: ReviewDraftPlacement;
}) {
  const [draftDialog, setDraftDialog] = useState<InlineReviewStart | null>(null);
  const returnFocus = useRef<HTMLElement | null>(null);
  const drafts = useSyncExternalStore(inlineDraftStore.subscribe, () => inlineDraftStore.read(inlineScope ?? ''));
  const rowPositions = useMemo(() => {
    if (!inlineScope) return new Map<number, ReviewRow>();
    return inlineReviewRows(diff);
  }, [diff, inlineScope]);
  const [expanded, setExpanded] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  const [query, setQuery] = useState('');
  const { files, lines: allLines } = useMemo(() => groupReviewDiff(diff), [diff]);
  const positionsByLine = useMemo(() => new Map(allLines.map((line, index) => [line, rowPositions.get(index)])), [allLines, rowPositions]);
  const filtered = filterReviewFiles(files, query);
  const active = files.find((file) => file.path === selected);
  const lines = active?.lines ?? allLines;

  function selectFile(path: string | null) {
    setSelected(path);
    setExpanded(false);
  }
  const visible = lines.length > 2000 && !expanded ? lines.slice(0, 400) : lines;
  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2">
      {(files.length > 0 || (inlineScope && drafts.length > 0)) && (
        <div className="flex flex-wrap items-center gap-2">
          {files.length > 0 && <>
            <Input
              aria-label="筛选改动文件"
              placeholder="筛选改动文件"
              className="w-44"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
            <select
              aria-label="跳转到改动文件"
              className="h-8 min-w-0 max-w-full rounded-md border border-border bg-card px-2 text-xs"
              value={active ? String(active.id) : ''}
              onChange={(event) => selectFile(event.target.value === ''
                ? null
                : files[Number(event.target.value)]?.path ?? null)}
            >
              <option value="">全部文件（{files.length}）</option>
              {active && !filtered.includes(active) && (
                <option value={active.id}>{active.path}（当前）</option>
              )}
              {filtered.map((file) => <option key={file.id} value={file.id}>{file.path}</option>)}
            </select>
            {filtered.length === 0 && <span role="status" className="text-xs text-muted-foreground">没有匹配的文件</span>}
          </>}
          {inlineScope && (
            <Button size="sm" variant="ghost" className="ml-auto" onClick={(event) => {
              returnFocus.current = event.currentTarget;
              setDraftDialog(true);
            }}>
              审查草稿{drafts.length > 0 ? `（${drafts.length}）` : ''}
            </Button>
          )}
        </div>
      )}
      <div key={active?.id ?? 'all'} className="scrollbar-thin min-h-0 flex-1 overflow-auto rounded-[var(--radius-md)] border border-border bg-card">
        {diff.trim() === '' ? (
          <div className="p-6 text-center text-xs text-muted-foreground">当前没有未提交改动。</div>
        ) : (
          <div className="min-w-max py-1 font-mono text-[11px] leading-[1.65]">
            {visible.map((line, index) => {
              const position = positionsByLine.get(line);
              const kind = position?.kind ?? line.kind;
              const anchor = position?.anchor;
              return <div
                key={index}
                className={cn(
                  'flex whitespace-pre',
                  kind === '+' && 'bg-[#edf7f0] text-[#24613f]',
                  kind === '-' && 'bg-[#fbeeed] text-[#8f2f28]',
                  kind === '@' && 'bg-info-soft text-info',
                  kind === 'file' && 'border-t border-border bg-subtle py-0.5 text-muted-foreground first:border-t-0',
                )}
              >
                {inlineScope && (
                  <span className="flex w-6 shrink-0 items-center justify-center">
                    {anchor && ready && (
                      <button
                        type="button"
                        aria-label={`评论 ${reviewAnchorLabel(anchor)}`}
                        title="评论此行"
                        className="pointer-events-auto rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:outline-2 focus-visible:outline-primary"
                        onClick={(event) => {
                          returnFocus.current = event.currentTarget;
                          setDraftDialog({ anchor, revision });
                        }}
                      >
                        <MessageSquarePlus size={13} />
                      </button>
                    )}
                  </span>
                )}
                <span className="w-10 shrink-0 select-none pr-2 text-right text-muted-foreground/55">
                  {(position ? position.old : line.old) ?? ''}
                </span>
                <span className="w-10 shrink-0 select-none pr-2 text-right text-muted-foreground/55">
                  {(position ? position.new : line.new) ?? ''}
                </span>
                <span className="pr-4">{line.text}</span>
              </div>;
            })}
            {lines.length > 2000 && !expanded && (
              <div className="border-t border-border p-2 text-center">
                <Button size="sm" variant="secondary" onClick={() => setExpanded(true)}>
                  展开全部 {lines.length} 行
                </Button>
              </div>
            )}
          </div>
        )}
      </div>
      {inlineScope && draftDialog && (
        <InlineReviewDrafts
          start={draftDialog} scope={inlineScope} diff={diff} revision={revision} ready={ready} drafts={drafts}
          reviewPlacement={reviewPlacement} returnFocus={returnFocus.current} onClose={() => setDraftDialog(null)}
        />
      )}
    </div>
  );
}

export function ReviewView({ task, transcript, portSource, inlineScope, reviewPlacement, navigation, sync: { onChanged, onError } }: ReviewViewProps) {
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

  const diffRequest = useRef(new LatestReviewRequest());
  const previewRequest = useRef(new LatestReviewRequest());

  const loadDiff = useCallback(async () => {
    const isCurrent = diffRequest.current.begin();
    previewRequest.current.invalidate();
    invalidatePreflight((epoch) => epoch + 1);
    setPreview(null);
    setDiffReady(false);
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
    loadDiff();
    const pendingDiff = diffRequest.current;
    const pendingPreview = previewRequest.current;
    return () => {
      pendingDiff.invalidate();
      pendingPreview.invalidate();
    };
  }, [task.id, transcript.diffSeq, loadDiff]);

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

  const verifyRows = transcript.rows.filter(
    (row): row is Extract<typeof row, { kind: 'verify' }> => row.kind === 'verify',
  );

  return (
    <aside className="flex min-w-0 flex-1 flex-col bg-background">
      <Tabs value={tab} onValueChange={(next) => {
        setTab(next);
        // Returning to review (e.g. after editing files in the task terminal)
        // re-reads the working-tree diff so draft anchors are re-validated
        // against current content instead of showing stale anchors as fresh.
        if (next === 'review') void loadDiff();
      }} className="flex min-h-0 flex-1 flex-col">
        <div className="flex h-12 shrink-0 items-center border-b border-border px-3">
          <TabsList>
            <TabsTrigger value="review">审查</TabsTrigger>
            <TabsTrigger value="verify">验收</TabsTrigger>
            <TabsTrigger value="terminal">终端</TabsTrigger>
          </TabsList>
        </div>
        <TabsContent value="review" className="mt-0 flex min-h-0 flex-1 flex-col gap-2 p-3">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-xs font-medium text-muted-foreground">工作树改动</span>
              <Button variant="ghost" size="icon" className="ml-auto" onClick={loadDiff} title="刷新 Diff">
                <RefreshCw size={13} strokeWidth={1.5} />
              </Button>
              <Button
                size="sm"
                variant="secondary"
                disabled={busy}
                onClick={() =>
                  run(async () => {
                    const isCurrent = previewRequest.current.begin();
                    try {
                      const nextPreview = await api.previewCommit(task.id);
                      if (isCurrent() && nextPreview.task === task.id) setPreview(nextPreview);
                    } catch (error) {
                      if (isCurrent()) throw error;
                    }
                  })
                }
              >
                <GitCommitHorizontal size={13} strokeWidth={1.6} />
                预览提交
              </Button>
            </div>
            {preview ? (
              <div className="rounded-[var(--radius-md)] border border-border bg-subtle p-2.5">
                <div className="mb-2 flex gap-2">
                  <Input
                    value={commitMessage}
                    onChange={(event) => setCommitMessage(event.target.value)}
                    placeholder="提交说明"
                    className="h-8"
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
                <div className="text-[11px] text-muted-foreground">
                  将提交当前工作树的全部改动到 {task.branch}。
                </div>
              </div>
            ) : (
              <div className="flex items-center gap-1.5">
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={busy}
                  onClick={() =>
                    run(async () => {
                      await api.checkpoint(task.id, false);
                      await loadDiff();
                    })
                  }
                >
                  <History size={13} strokeWidth={1.5} />
                  创建检查点
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={busy}
                  onClick={() =>
                    run(async () => {
                      if (!window.confirm('回退到最近检查点？当前未提交改动会被覆盖。可备份的改动会先另存为检查点。')) return;
                      await api.checkpoint(task.id, true);
                      await loadDiff();
                    })
                  }
                >
                  回退
                </Button>
              </div>
            )}
            <DeliverySummary key={task.id} task={task} verification={verifyRows} />
            <IntegrationPreflight key={JSON.stringify([inlineScope, task.id, preflightEpoch, portSource])}
              task={task.id} available={!!inlineScope && portSource !== 'unavailable'} />
            <DiffView
              key={`${task.id}:${preview ? "preview" : "working"}`}
              diff={preview?.diff ?? diff}
              inlineScope={preview ? undefined : (inlineScope ?? undefined)}
              reviewPlacement={reviewPlacement}
              ready={diffReady}
              revision={diffRevision}
            />
          </TabsContent>
          <TabsContent value="verify" className="mt-0 flex min-h-0 flex-1 flex-col gap-2 overflow-hidden p-3">
            <div className="flex items-center gap-2">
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
            <VerifyHistory key={task.id} taskId={task.id} rows={verifyRows} selected={verifyRunId} onSelect={setVerifyRunId} />
          </TabsContent>
          <TabsContent value="terminal" className="mt-0 flex min-h-0 flex-1 flex-col gap-2 p-3">
            {tab === 'terminal' && (<>
              <WorkspacePorts task={task} source={portSource} />
              <TaskTerminal key={task.id} taskId={task.id} serverOpen={task.terminal_open} onChanged={onChanged} />
            </>)}
          </TabsContent>
      </Tabs>
    </aside>
  );
}
