import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import { GitBranch, X } from 'lucide-react';
import type { SnapshotRevision } from '../app/snapshotRefresh';
import { api } from '../lib/api';
import { buildMergeQueueGraph, summarizeMergeQueue } from '../lib/mergeQueueGraph';
import type { MergeQueueEntry, MergeQueueSnapshot } from '../lib/types';
import { Badge } from './ui/badge';
import { Button } from './ui/button';

interface MergeQueueViewProps {
  repo: string;
  revisions: SnapshotRevision;
  busy: boolean;
  run: (action: () => Promise<void>) => Promise<boolean>;
  onOpenTask: (taskId: string) => void;
  onClose: () => void;
}

const STATUS_LABEL: Record<
  MergeQueueEntry['status'],
  { label: string; variant: 'secondary' | 'info' | 'danger' | 'success' | 'outline' }
> = {
  queued: { label: '排队中', variant: 'secondary' },
  merging: { label: '合并中', variant: 'info' },
  conflicts: { label: '冲突', variant: 'danger' },
  missing: { label: '分支缺失', variant: 'danger' },
  merged: { label: '已合并', variant: 'success' },
  ready: { label: '待入队', variant: 'outline' },
};

function shortLabel(text: string, max = 26): string {
  return text.length > max ? `${text.slice(0, max - 1)}…` : text;
}

export function MergeQueueView({
  repo,
  revisions,
  busy,
  run,
  onOpenTask,
  onClose,
}: MergeQueueViewProps) {
  const requestId = useRef(0);
  const refreshTick = useSyncExternalStore(revisions.subscribe, revisions.read);
  const [retryTick, setRetryTick] = useState(0);
  const [snapshot, setSnapshot] = useState<MergeQueueSnapshot | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const current = ++requestId.current;
    if (!repo) {
      setSnapshot(null);
      setError(null);
      return;
    }
    setError(null);
    api.mergeQueue(repo)
      .then((next) => {
        if (current === requestId.current) setSnapshot(next);
      })
      .catch((cause: unknown) => {
        if (current === requestId.current) setError(String(cause));
      });
    return () => {
      requestId.current++;
    };
  }, [repo, refreshTick, retryTick]);

  const graph = useMemo(() => snapshot ? buildMergeQueueGraph(snapshot) : null, [snapshot]);
  const summary = useMemo(() => snapshot ? summarizeMergeQueue(snapshot) : null, [snapshot]);
  const colorByBranch = useMemo(
    () => new Map(graph?.branches.map((branch) => [branch.branch, branch.color]) ?? []),
    [graph],
  );
  const drawnBranches = useMemo(() => {
    const seen = new Set<string>();
    return graph?.branches.map((branch) => ({
      branch,
      nodes: branch.nodes.filter((node) => {
        const key = `${node.x}-${node.y}-${node.kind}`;
        if (seen.has(key)) return false;
        seen.add(key);
        return true;
      }),
    })) ?? [];
  }, [graph]);
  const enqueued = snapshot?.entries.some((entry) => entry.position !== null) ?? false;

  return (
    <div className="flex h-full min-h-0 flex-col bg-subtle/60">
      <header className="shrink-0 border-b border-border px-5 py-3">
        <div className="flex items-center justify-between gap-3">
          <div className="flex min-w-0 items-center gap-2">
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="size-7"
              aria-label="关闭合并队列"
              onClick={onClose}
            >
              <X size={14} />
            </Button>
            <h1 className="text-[15px] font-semibold tracking-[-0.01em]">合并队列</h1>
            {summary && (
              <Badge variant={summary.conflicts > 0 ? 'danger' : summary.merging > 0 ? 'info' : 'secondary'}>
                {summary.headline}
              </Badge>
            )}
          </div>
          <Button
            type="button"
            size="sm"
            disabled={!enqueued || busy}
            onClick={() => void run(() => api.mergeQueueRun(repo))}
          >
            开始合并
          </Button>
        </div>
        {snapshot && (
          <div className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 pl-9 text-xs text-muted-foreground">
            <span className="font-mono">{snapshot.target}</span>
            <span className="text-faint">/</span>
            <span className="font-mono">
              {snapshot.merging ?? snapshot.target} → {snapshot.target}
            </span>
          </div>
        )}
        {snapshot?.message && (
          <p className="mt-1.5 truncate pl-9 text-xs text-muted-foreground" title={snapshot.message}>
            {snapshot.message}
          </p>
        )}
      </header>

      <div className="scrollbar-thin min-h-0 flex-1 overflow-y-auto px-5 py-4">
        {error ? (
          <div role="alert" className="flex items-center gap-3 text-xs text-danger">
            <span className="min-w-0 flex-1 break-words">无法读取合并队列：{error}</span>
            <Button type="button" size="sm" variant="outline" onClick={() => setRetryTick((tick) => tick + 1)}>
              重试
            </Button>
          </div>
        ) : !snapshot || !graph ? (
          <p role="status" className="py-4 text-xs text-muted-foreground">
            {repo ? '正在读取合并队列…' : '请先选择一个仓库。'}
          </p>
        ) : (
          <div className="space-y-4">
            <section
              aria-label="分支合并图"
              className="overflow-hidden rounded-[var(--radius-md)] border border-border bg-card px-2 py-3"
            >
              <div className="scrollbar-thin overflow-x-auto px-1">
                <svg
                  role="img"
                  aria-label="合并队列分支图"
                  width={graph.width}
                  height={graph.height}
                  viewBox={`0 0 ${graph.width} ${graph.height}`}
                  className="block"
                >
                  <title>合并队列分支图：{summary?.headline}</title>
                  <path d={graph.targetPath} fill="none" stroke="var(--color-border-strong)" strokeWidth={1.5} />
                  {graph.targetNodes.map((node, index) => (
                    <circle
                      key={`target-${node.sha}-${index}`}
                      cx={node.x}
                      cy={node.y}
                      r={2.5}
                      fill="var(--color-card)"
                      stroke="var(--color-muted-foreground)"
                      strokeWidth={1.4}
                    >
                      <title>{`${node.subject} · ${node.sha}`}</title>
                    </circle>
                  ))}
                  {drawnBranches.map(({ branch, nodes }) => (
                    <g key={branch.branch}>
                      <path d={`${branch.forkPath} ${branch.branchPath}`} fill="none" stroke={branch.color} strokeWidth={1.6}>
                        <title>{`${branch.branch} 从 ${snapshot.target} 分出`}</title>
                      </path>
                      <path
                        d={branch.mergePath}
                        fill="none"
                        stroke={branch.color}
                        strokeWidth={1.6}
                        strokeDasharray={branch.mergeDashed ? '3 3' : undefined}
                      >
                        <title>{`${branch.branch} 合回 ${snapshot.target}`}</title>
                      </path>
                      {nodes.map((node, index) => (
                        <circle
                          key={`${branch.branch}-${node.kind}-${index}`}
                          cx={node.x}
                          cy={node.y}
                          r={node.kind === 'merge' ? 3.5 : 3}
                          fill={node.kind === 'merge' ? node.color : 'var(--color-card)'}
                          stroke={node.color}
                          strokeWidth={1.6}
                        >
                          <title>{`${node.kind === 'merge' ? `合并 ${branch.branch}` : branch.branch} · ${node.subject}${node.sha ? ` · ${node.sha}` : ''}`}</title>
                        </circle>
                      ))}
                      <text
                        x={branch.forkLabel.x}
                        y={branch.forkLabel.y}
                        fontSize={10.5}
                        fill={branch.color}
                        textAnchor={branch.forkLabel.anchor}
                      >
                        <title>{branch.forkLabel.text}</title>
                        {shortLabel(branch.forkLabel.text)}
                      </text>
                      <text
                        x={branch.mergeLabel.x}
                        y={branch.mergeLabel.y}
                        fontSize={9.5}
                        fill="var(--color-muted-foreground)"
                        fontFamily="var(--font-mono)"
                        textAnchor={branch.mergeLabel.anchor}
                      >
                        <title>{`${branch.branch} · ${branch.mergeLabel.text}`}</title>
                        {branch.mergeLabel.text}
                      </text>
                    </g>
                  ))}
                </svg>
              </div>
            </section>

            <section aria-label="队列列表" className="divide-y divide-border border-t border-border">
              {snapshot.entries.length === 0 ? (
                <p className="py-6 text-center text-xs text-muted-foreground">暂无待合并分支。</p>
              ) : snapshot.entries.map((entry) => {
                const status = STATUS_LABEL[entry.status];
                const task = entry.task;
                const color = colorByBranch.get(entry.branch) ?? 'var(--color-muted-foreground)';
                const conflictsText = entry.conflictFiles.length > 0
                  ? entry.conflictFiles.slice(0, 3).join('、') +
                    (entry.conflictFiles.length > 3 ? ` 等 ${entry.conflictFiles.length} 个文件` : '')
                  : null;
                return (
                  <div key={entry.branch} className="flex flex-col gap-1 py-2.5">
                    <div className="flex min-w-0 items-center gap-2.5">
                      <GitBranch size={13} style={{ color }} />
                      <span
                        className="min-w-0 flex-1 truncate font-mono text-[13px] font-medium"
                        title={entry.title ? `${entry.branch} · ${entry.title}` : entry.branch}
                      >
                        {entry.branch}
                      </span>
                      <span className="shrink-0 text-xs tabular-nums text-muted-foreground">
                        {entry.commitCount} commits
                        <span className="ml-2 text-success">+{entry.additions}</span>
                        <span className="ml-1 text-danger">-{entry.deletions}</span>
                      </span>
                      <Badge variant={status.variant}>{status.label}</Badge>
                      <div className="flex shrink-0 items-center gap-1">
                        {entry.status === 'ready' && entry.active && task && (
                          <Button
                            type="button"
                            size="sm"
                            variant="outline"
                            disabled={busy}
                            onClick={() => void run(() => api.mergeQueueEnqueue(task))}
                          >
                            入队
                          </Button>
                        )}
                        {entry.position !== null && (
                          <Button
                            type="button"
                            size="sm"
                            variant="ghost"
                            disabled={busy}
                            onClick={() => void run(() => api.mergeQueueDequeue(entry.branch))}
                          >
                            出队
                          </Button>
                        )}
                        {entry.status === 'conflicts' && task && (
                          <Button
                            type="button"
                            size="sm"
                            variant="outline"
                            onClick={() => onOpenTask(task)}
                          >
                            打开任务
                          </Button>
                        )}
                      </div>
                    </div>
                    {conflictsText && (
                      <p className="truncate pl-[23px] text-[11px] text-muted-foreground" title={entry.conflictFiles.join('、')}>
                        <span className="text-danger">冲突文件：</span>
                        {conflictsText}
                      </p>
                    )}
                  </div>
                );
              })}
            </section>
          </div>
        )}
      </div>
    </div>
  );
}
