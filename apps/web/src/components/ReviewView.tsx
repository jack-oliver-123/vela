import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import {
  CheckCircle2,
  GitCommitHorizontal,
  History,
  MessageSquarePlus,
  Play,
  RefreshCw,
  TerminalSquare,
  XCircle,
} from 'lucide-react';
import { api } from '../lib/api';
import type { CommitPreview, EvidenceEntry, Task, TranscriptState } from '../lib/types';
import { cn } from '../lib/utils';
import { filterReviewFiles, groupReviewDiff, LatestReviewRequest } from '../lib/review-diff';
import { DeliverySummary } from './DeliverySummary';
import { InlineReviewDrafts, type InlineReviewStart } from './InlineReviewDrafts';
import { inlineDraftStore, inlineReviewRows, reviewAnchorLabel, type ReviewRow } from '../lib/inlineReview';
import { Badge } from './ui/badge';
import { Button } from './ui/button';
import { Input } from './ui/input';
import { Tabs, TabsContent, TabsList, TabsTrigger } from './ui/tabs';

interface ReviewViewProps {
  task: Task;
  transcript: TranscriptState;
  navigation?: { tab: 'review' | 'verify'; nonce: number };
  onChanged: () => void;
  onError: (message: string) => void;
}

function DiffView({ diff, inlineScope, ready, revision }: {
  diff: string;
  inlineScope?: string;
  ready: boolean;
  revision: number;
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
          returnFocus={returnFocus.current} onClose={() => setDraftDialog(null)}
        />
      )}
    </div>
  );
}

export function ReviewView({ task, transcript, navigation, onChanged, onError }: ReviewViewProps) {
  const [tab, setTab] = useState<string>(navigation?.tab ?? 'review');
  const requestedTab = navigation?.tab;
  const navigationNonce = navigation?.nonce;
  useEffect(() => {
    if (requestedTab) setTab(requestedTab);
  }, [requestedTab, navigationNonce]);
  const [diff, setDiff] = useState('');
  const [diffReady, setDiffReady] = useState(false);
  const [diffRevision, setDiffRevision] = useState(0);
  const acceptedWorkspaceDiff = useRef<string | null>(null);
  const inlineScope = JSON.stringify([task.id, task.repo, task.path]);
  const [commitMessage, setCommitMessage] = useState('');
  const [preview, setPreview] = useState<CommitPreview | null>(null);
  const [busy, setBusy] = useState(false);
  const [evidence, setEvidence] = useState<EvidenceEntry[]>([]);
  const [evidenceText, setEvidenceText] = useState('');
  const [evidenceKey, setEvidenceKey] = useState('');
  const [terminalOpen, setTerminalOpen] = useState(task.terminal_open);
  const [terminalText, setTerminalText] = useState('');
  const [terminalInput, setTerminalInput] = useState('');

  const diffRequest = useRef(new LatestReviewRequest());
  const previewRequest = useRef(new LatestReviewRequest());

  const loadDiff = useCallback(async () => {
    const isCurrent = diffRequest.current.begin();
    previewRequest.current.invalidate();
    setDiffReady(false);
    try {
      const nextDiff = await api.diff(task.id);
      if (isCurrent()) {
        inlineDraftStore.observe(inlineScope, nextDiff);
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
    setPreview(null);
    setEvidence([]);
    setEvidenceText('');
    setEvidenceKey('');
    setTerminalOpen(task.terminal_open);
    loadDiff();
    const pendingDiff = diffRequest.current;
    const pendingPreview = previewRequest.current;
    return () => {
      pendingDiff.invalidate();
      pendingPreview.invalidate();
    };
  }, [task.id, transcript.diffSeq, task.terminal_open, loadDiff]);

  useEffect(() => {
    if (tab !== 'terminal' || !terminalOpen) return;
    let cancelled = false;
    const poll = async () => {
      try {
        const snapshot = await api.terminalSnapshot(task.id);
        if (!cancelled) setTerminalText(snapshot);
      } catch {
        /* 终端关闭后忽略轮询错误 */
      }
    };
    poll();
    const timer = window.setInterval(poll, 350);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [tab, terminalOpen, task.id]);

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

  const openEvidence = async (runId: string, step: number) => {
    try {
      const entries = await api.evidenceIndex(task.id, runId, step);
      setEvidence(entries);
      setEvidenceKey(`${runId}:${step}`);
      setEvidenceText('');
    } catch (error) {
      onError(String(error));
    }
  };

  const loadEvidence = async (entry: EvidenceEntry) => {
    try {
      setEvidenceText(await api.evidence(task.id, entry.run, entry.step, entry.name));
    } catch (error) {
      onError(String(error));
    }
  };

  return (
    <aside className="flex w-[440px] shrink-0 flex-col border-l border-border bg-background">
      <Tabs value={tab} onValueChange={setTab} className="flex min-h-0 flex-1 flex-col">
        <div className="flex h-12 shrink-0 items-center border-b border-border px-3">
          <TabsList>
            <TabsTrigger value="review">审查</TabsTrigger>
            <TabsTrigger value="verify">验收</TabsTrigger>
            <TabsTrigger value="terminal">终端</TabsTrigger>
          </TabsList>
        </div>
        <TabsContent value="review" className="mt-0 flex min-h-0 flex-1 flex-col gap-2 p-3">
            <div className="flex items-center gap-2">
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
                      if (!window.confirm('回退到最近检查点？当前未提交改动会被覆盖。')) return;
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
            <DiffView
              key={`${task.id}:${preview ? "preview" : "working"}`}
              diff={preview?.diff ?? diff}
              inlineScope={preview ? undefined : inlineScope}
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
            <div className="scrollbar-thin min-h-0 flex-1 overflow-auto">
              {verifyRows.length === 0 && (
                <div className="py-8 text-center text-xs text-muted-foreground">还没有验收记录。</div>
              )}
              {verifyRows.map((row) => (
                <div
                  key={row.key}
                  className="mb-2 rounded-[var(--radius-md)] border border-border bg-card p-2.5 text-xs"
                >
                  <div className="flex items-center gap-1.5">
                    {row.status === 'running' ? (
                      <RefreshCw size={12} className="animate-spin text-info" />
                    ) : row.status === 'failed' ? (
                      <XCircle size={12} className="text-danger" />
                    ) : (
                      <CheckCircle2 size={12} className="text-success" />
                    )}
                    <span className="font-medium">{row.name}</span>
                    <Badge variant="outline">{row.tier}</Badge>
                    <span className="ml-auto text-muted-foreground">
                      {row.duration ? `${(row.duration / 1000).toFixed(1)}s` : ''}
                    </span>
                  </div>
                  {row.log && (
                    <pre className="scrollbar-thin mt-2 max-h-28 overflow-auto whitespace-pre-wrap font-mono text-[10.5px] text-muted-foreground">
                      {row.log}
                    </pre>
                  )}
                  {row.files.length > 0 && (
                    <Button
                      size="sm"
                      variant="ghost"
                      className="mt-1 h-6 px-1.5"
                      onClick={() => openEvidence(row.run, row.step)}
                    >
                      查看 {row.files.length} 项证据
                    </Button>
                  )}
                </div>
              ))}
              {evidenceKey && (
                <div className="rounded-[var(--radius-md)] border border-border bg-subtle p-2.5">
                  <div className="mb-1.5 text-xs font-medium">证据 · {evidenceKey}</div>
                  <div className="flex flex-wrap gap-1">
                    {evidence.map((entry) => (
                      <button
                        key={entry.name}
                        type="button"
                        onClick={() => loadEvidence(entry)}
                        className="rounded border border-border bg-card px-1.5 py-0.5 font-mono text-[10px] hover:border-border-strong"
                      >
                        {entry.name}
                      </button>
                    ))}
                  </div>
                  {evidenceText && (
                    <pre className="scrollbar-thin mt-2 max-h-48 overflow-auto whitespace-pre-wrap rounded bg-card p-2 font-mono text-[10.5px]">
                      {evidenceText}
                    </pre>
                  )}
                </div>
              )}
            </div>
          </TabsContent>
          <TabsContent value="terminal" className="mt-0 flex min-h-0 flex-1 flex-col gap-2 p-3">
            <div className="flex items-center gap-2">
              <TerminalSquare size={14} strokeWidth={1.5} className="text-muted-foreground" />
              <span className="text-xs text-muted-foreground">任务终端</span>
              {!terminalOpen ? (
                <Button
                  size="sm"
                  className="ml-auto"
                  disabled={busy}
                  onClick={() =>
                    run(async () => {
                      await api.terminalOpen(task.id, 30, 120);
                      setTerminalOpen(true);
                    })
                  }
                >
                  打开终端
                </Button>
              ) : (
                <Button
                  size="sm"
                  variant="secondary"
                  className="ml-auto"
                  onClick={() =>
                    run(async () => {
                      await api.terminalClose(task.id, '用户关闭');
                      setTerminalOpen(false);
                      setTerminalText('');
                    })
                  }
                >
                  关闭
                </Button>
              )}
            </div>
            {terminalOpen && (
              <>
                <pre className="scrollbar-thin min-h-0 flex-1 overflow-auto whitespace-pre-wrap break-words rounded-[var(--radius-md)] border border-border bg-[#1f1e1b] p-2.5 font-mono text-[11px] leading-relaxed text-[#ece9e1]">
                  {terminalText || '终端已打开，输入命令后回车。'}
                </pre>
                <Input
                  value={terminalInput}
                  onChange={(event) => setTerminalInput(event.target.value)}
                  placeholder="输入命令，Enter 发送"
                  className="font-mono"
                  onKeyDown={(event) => {
                    if (event.key === 'Enter') {
                      event.preventDefault();
                      const value = terminalInput;
                      setTerminalInput('');
                      run(async () => {
                        await api.terminalWrite(task.id, `${value}\r`);
                      });
                    }
                  }}
                />
              </>
            )}
        </TabsContent>
      </Tabs>
    </aside>
  );
}
