import { useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import type { SnapshotRevision } from '../app/snapshotRefresh';
import {
  Activity,
  AlertTriangle,
  ChevronDown,
  Coins,
  HeartPulse,
  ListChecks,
  RefreshCw,
  Timer,
  X,
} from 'lucide-react';
import { api } from '../lib/api';
import {
  buildObservability,
  formatCost,
  formatDuration,
  formatTokens,
  type AttentionItem,
  type HealthStats,
  type ObservabilityReport,
  type ObservationTone,
  type TaskProgress,
  type ToolDurationStats,
  type UsageStats,
} from '../lib/observability';
import type { Event, Task } from '../lib/types';
import { cn } from '../lib/utils';

type CardId = 'attention' | 'progress' | 'tools' | 'usage' | 'health';

interface AgentObservabilityStackProps {
  open: boolean;
  tasks: Task[];
  selectedTaskId: string | null;
  scope: string | null;
  revisions: SnapshotRevision;
  onClose: () => void;
  onSelectTask: (id: string) => void;
}

const EVENT_PAGE_SIZE = 1000;
const MAX_TASKS = 12;

export function AgentObservabilityStack({
  open,
  tasks,
  selectedTaskId,
  scope,
  revisions,
  onClose,
  onSelectTask,
}: AgentObservabilityStackProps) {
  const [eventsByTask, setEventsByTask] = useState<Record<string, Event[]>>({});
  const [loadState, setLoadState] = useState<'idle' | 'loading' | 'ready'>('idle');
  const [failedCount, setFailedCount] = useState(0);
  const [reloadNonce, setReloadNonce] = useState(0);
  const [expanded, setExpanded] = useState<CardId | 'none' | null>(null);

  const refreshTick = useSyncExternalStore(revisions.subscribe, () => open ? revisions.read() : 0);
  const loadTarget = useMemo(() => {
    const ordered = [...tasks].sort((a, b) => b.updated - a.updated);
    const selected = selectedTaskId
      ? tasks.find((task) => task.id === selectedTaskId && !ordered.slice(0, MAX_TASKS).includes(task))
      : null;
    const target = selected ? [selected, ...ordered.slice(0, MAX_TASKS - 1)] : ordered.slice(0, MAX_TASKS);
    const ids = target.map((task) => task.id);
    return { key: JSON.stringify([scope, refreshTick, ids]), ids };
  }, [scope, refreshTick, tasks, selectedTaskId]);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    const targetIds = loadTarget.ids;
    setLoadState('loading');
    setFailedCount(0);
    Promise.allSettled(
      targetIds.map(async (taskId) => {
        const events = await api.events(taskId, 0, EVENT_PAGE_SIZE);
        return [taskId, events] as const;
      }),
    ).then((results) => {
      if (cancelled) return;
      const next: Record<string, Event[]> = {};
      let failed = 0;
      for (const result of results) {
        if (result.status === 'fulfilled') {
          next[result.value[0]] = result.value[1];
        } else {
          failed += 1;
        }
      }
      setEventsByTask(next);
      setFailedCount(failed);
      setLoadState('ready');
    });
    return () => {
      cancelled = true;
    };
  }, [open, loadTarget.key, reloadNonce]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !event.isComposing && !event.defaultPrevented) {
        event.preventDefault();
        onClose();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [open, onClose]);

  const report = useMemo(
    () => buildObservability(tasks, selectedTaskId, eventsByTask),
    [tasks, selectedTaskId, eventsByTask],
  );

  // 默认展开第一张有内容的卡：有待处理优先，否则看用量，再看当前会话。
  const effectiveExpanded = expanded === 'none' ? null : (expanded ?? defaultCard(report));

  if (!open) return null;

  const cards: CardId[] = ['attention', 'progress', 'tools', 'usage', 'health'];

  return (
    <aside
      aria-label="运行概览"
      className="fixed top-14 right-3 z-30 flex max-h-[calc(100vh-4.5rem)] w-[320px] flex-col gap-1.5 overflow-y-auto scrollbar-thin"
    >
      <div className="glass-popover flex h-8 shrink-0 items-center justify-between px-2.5">
        <div className="flex items-center gap-1.5 text-[11px] font-medium text-muted-foreground">
          <Activity size={13} />
          <span>运行概览</span>
          <span className="tabular-nums text-faint">{report.totals.tasks} 个会话</span>
        </div>
        <div className="flex items-center gap-0.5">
          <button
            type="button"
            aria-label="刷新概览"
            onClick={() => setReloadNonce((value) => value + 1)}
            className="hover-surface-strong inline-flex size-6 items-center justify-center rounded-[var(--radius-xs)] text-faint hover:text-foreground"
          >
            <RefreshCw size={12} className={cn(loadState === 'loading' && 'animate-spin')} />
          </button>
          <button
            type="button"
            aria-label="关闭概览"
            onClick={onClose}
            className="hover-surface-strong inline-flex size-6 items-center justify-center rounded-[var(--radius-xs)] text-faint hover:text-foreground"
          >
            <X size={13} />
          </button>
        </div>
      </div>

      {failedCount > 0 && (
        <div className="glass-popover flex items-center gap-2 px-2.5 py-1.5 text-[11px] text-danger">
          <span className="min-w-0 flex-1">{failedCount} 个会话记录载入失败</span>
          <button
            type="button"
            onClick={() => setReloadNonce((value) => value + 1)}
            className="shrink-0 underline underline-offset-2"
          >
            重试
          </button>
        </div>
      )}

      {loadState === 'loading' && Object.keys(eventsByTask).length === 0 && (
        <div className="glass-popover px-3 py-2 text-[11px] text-faint">载入中…</div>
      )}

      {cards.map((id) => (
        <StackCard
          key={id}
          id={id}
          expanded={effectiveExpanded === id}
          report={report}
          onToggle={() => setExpanded(effectiveExpanded === id ? 'none' : id)}
          onSelectTask={onSelectTask}
        />
      ))}
    </aside>
  );
}

function defaultCard(report: ObservabilityReport): CardId {
  if (report.attention.length > 0) return 'attention';
  if (report.usage.samples > 0) return 'usage';
  return 'progress';
}

interface StackCardProps {
  id: CardId;
  expanded: boolean;
  report: ObservabilityReport;
  onToggle: () => void;
  onSelectTask: (id: string) => void;
}

const CARD_META: Record<CardId, { title: string; icon: typeof Activity; tone: ObservationTone }> = {
  attention: { title: '待处理', icon: AlertTriangle, tone: 'warning' },
  progress: { title: '当前会话', icon: ListChecks, tone: 'info' },
  tools: { title: '工具耗时', icon: Timer, tone: 'cyan' },
  usage: { title: '模型用量', icon: Coins, tone: 'success' },
  health: { title: '运行健康度', icon: HeartPulse, tone: 'neutral' },
};

function StackCard({ id, expanded, report, onToggle, onSelectTask }: StackCardProps) {
  const meta = CARD_META[id];
  const Icon = meta.icon;
  const metric = cardMetric(id, report);
  const tone = id === 'attention'
    ? (report.attention.some((item) => item.tone === 'danger') ? 'danger' : 'warning')
    : meta.tone;

  return (
    <section className="glass-popover shrink-0 overflow-hidden">
      <button
        type="button"
        aria-expanded={expanded}
        onClick={onToggle}
        className="flex w-full items-center gap-2 px-2.5 py-2 text-left"
      >
        <span className={cn('inline-flex size-6 shrink-0 items-center justify-center rounded-[var(--radius-xs)]', toneClass(tone, 'soft'))}>
          <Icon size={13} />
        </span>
        <span className="min-w-0 flex-1 truncate text-[12px] font-medium text-foreground">
          {meta.title}
        </span>
        <span className="shrink-0 text-[11px] font-medium tabular-nums text-muted-foreground">
          {metric}
        </span>
        <ChevronDown
          size={12}
          className={cn('shrink-0 text-faint transition-transform duration-150', expanded && 'rotate-180')}
        />
      </button>
      {expanded ? (
        <CardBody id={id} report={report} onSelectTask={onSelectTask} />
      ) : (
        <CollapsedPreview id={id} report={report} />
      )}
    </section>
  );
}

function toneClass(tone: ObservationTone, variant: 'soft' | 'text' | 'bg'): string {
  const soft: Record<ObservationTone, string> = {
    neutral: 'bg-muted text-muted-foreground',
    info: 'bg-info-soft text-info',
    cyan: 'bg-muted text-cyan',
    warning: 'bg-amber-soft text-amber',
    danger: 'bg-danger-soft text-danger',
    success: 'bg-success-soft text-success',
  };
  const text: Record<ObservationTone, string> = {
    neutral: 'text-foreground',
    info: 'text-info',
    cyan: 'text-cyan',
    warning: 'text-amber',
    danger: 'text-danger',
    success: 'text-success',
  };
  const bg: Record<ObservationTone, string> = {
    neutral: 'bg-border-strong',
    info: 'bg-info',
    cyan: 'bg-cyan',
    warning: 'bg-amber',
    danger: 'bg-danger',
    success: 'bg-success',
  };
  return variant === 'soft' ? soft[tone] : variant === 'text' ? text[tone] : bg[tone];
}

function cardMetric(id: CardId, report: ObservabilityReport): string {
  switch (id) {
    case 'attention':
      return report.attention.length > 0 ? `${report.attention.length} 项` : '正常';
    case 'progress':
      return report.progress?.stateLabel ?? '—';
    case 'tools':
      return report.tools.p50Ms !== null ? `p50 ${formatDuration(report.tools.p50Ms)}` : '—';
    case 'usage':
      return report.usage.cost !== null
        ? formatCost(report.usage.cost)
        : report.usage.samples > 0
          ? `${formatTokens(report.usage.input + report.usage.output)} token`
          : '—';
    case 'health':
      return report.health.rate !== null ? `${report.health.rate.toFixed(1)}%` : '—';
  }
}

function CollapsedPreview({ id, report }: { id: CardId; report: ObservabilityReport }) {
  return (
    <div className="px-2.5 pb-2" aria-hidden>
      {id === 'attention' && (
        <div className={cn('h-1 rounded-full', report.attention.length > 0 ? toneClass('warning', 'bg') : 'bg-muted')} style={{ width: report.attention.length > 0 ? '100%' : '24%' }} />
      )}
      {id === 'progress' && (
        <MiniBars values={report.progress?.stages.map((stage) => stage.count) ?? []} className="bg-info/70" />
      )}
      {id === 'tools' && (
        <MiniBars values={report.tools.recent} className="bg-cyan/70" />
      )}
      {id === 'usage' && (
        <MiniBars values={report.usage.recent.map((sample) => sample.input + sample.output)} className="bg-success/70" />
      )}
      {id === 'health' && (
        <div className="flex h-1 overflow-hidden rounded-full bg-muted">
          <div className="bg-success" style={{ width: `${report.health.rate ?? 0}%` }} />
          <div className="bg-danger" style={{ width: `${report.health.rate !== null ? 100 - report.health.rate : 0}%` }} />
        </div>
      )}
    </div>
  );
}

function MiniBars({ values, className }: { values: number[]; className: string }) {
  if (values.length === 0) return <div className="h-1 rounded-full bg-muted" style={{ width: '24%' }} />;
  const max = Math.max(...values, 1);
  const shown = values.slice(-24);
  return (
    <div className="flex h-3.5 items-end gap-[2px]">
      {shown.map((value, index) => (
        <span
          key={`${index}-${value}`}
          className={cn('min-w-[2px] flex-1 rounded-[1px]', className)}
          style={{ height: `${Math.max(12, (value / max) * 100)}%`, opacity: 0.45 + 0.55 * (index / shown.length) }}
        />
      ))}
    </div>
  );
}

function CardBody({
  id,
  report,
  onSelectTask,
}: {
  id: CardId;
  report: ObservabilityReport;
  onSelectTask: (id: string) => void;
}) {
  return (
    <div className="border-t border-border/70 px-2.5 pt-2.5 pb-2.5">
      {id === 'attention' && <AttentionBody items={report.attention} onSelectTask={onSelectTask} />}
      {id === 'progress' && <ProgressBody progress={report.progress} onSelectTask={onSelectTask} />}
      {id === 'tools' && <ToolsBody stats={report.tools} />}
      {id === 'usage' && <UsageBody stats={report.usage} />}
      {id === 'health' && <HealthBody stats={report.health} />}
    </div>
  );
}

function AttentionBody({ items, onSelectTask }: { items: AttentionItem[]; onSelectTask: (id: string) => void }) {
  if (items.length === 0) {
    return <p className="text-[11px] text-faint">暂无需要处理的事项</p>;
  }
  return (
    <ul className="flex flex-col gap-1">
      {items.map((item) => (
        <li key={item.taskId}>
          <button
            type="button"
            onClick={() => onSelectTask(item.taskId)}
            className="hover-surface flex w-full items-center gap-2 rounded-[var(--radius-xs)] px-1.5 py-1 text-left"
          >
            <span className={cn('status-dot', toneClass(item.tone, 'bg'))} />
            <span className="min-w-0 flex-1 truncate text-[11px] text-foreground">{item.title}</span>
            <span className={cn('shrink-0 text-[10px]', toneClass(item.tone, 'text'))}>{item.label}</span>
          </button>
        </li>
      ))}
    </ul>
  );
}

function ProgressBody({ progress, onSelectTask }: { progress: TaskProgress | null; onSelectTask: (id: string) => void }) {
  if (!progress) {
    return <p className="text-[11px] text-faint">打开一个会话后显示进度</p>;
  }
  const max = Math.max(...progress.stages.map((stage) => stage.count), 1);
  return (
    <div className="flex flex-col gap-2">
      <button
        type="button"
        onClick={() => onSelectTask(progress.taskId)}
        className="hover-surface flex items-center justify-between gap-2 rounded-[var(--radius-xs)] px-1 py-0.5 text-left"
      >
        <span className="min-w-0 truncate text-[11px] font-medium text-foreground">{progress.title}</span>
        <span className="shrink-0 text-[10px] text-info">{progress.stateLabel}</span>
      </button>
      <div className="grid grid-cols-2 gap-x-3 gap-y-2">
        {progress.stages.map((stage) => (
          <div key={stage.label} className="flex flex-col gap-1">
            <div className="flex items-baseline justify-between text-[10px]">
              <span className="text-muted-foreground">{stage.label}</span>
              <span className="tabular-nums text-foreground">{stage.count}</span>
            </div>
            <div className="h-1 overflow-hidden rounded-full bg-muted">
              <div className="h-full rounded-full bg-info/75" style={{ width: `${(stage.count / max) * 100}%` }} />
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}

function ToolsBody({ stats }: { stats: ToolDurationStats }) {
  if (stats.count === 0) {
    return <p className="text-[11px] text-faint">暂无工具调用记录</p>;
  }
  const max = Math.max(...stats.recent, 1);
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center justify-between text-[10px] text-muted-foreground">
        <span>中位 {formatDuration(stats.p50Ms ?? 0)}</span>
        <span>P95 {formatDuration(stats.p95Ms ?? 0)}</span>
        <span>最长 {formatDuration(stats.maxMs ?? 0)}</span>
      </div>
      <div className="flex h-10 items-end gap-[2px]">
        {stats.recent.map((duration, index) => (
          <span
            key={`${index}-${duration}`}
            className="min-w-[2px] flex-1 rounded-[1px] bg-cyan/75"
            style={{ height: `${Math.max(8, (duration / max) * 100)}%` }}
          />
        ))}
      </div>
      <p className="text-[10px] tabular-nums text-faint">
        {stats.count} 次调用 · 失败 {stats.failed} 次
      </p>
    </div>
  );
}

function UsageBody({ stats }: { stats: UsageStats }) {
  if (stats.samples === 0) {
    return <p className="text-[11px] text-faint">暂无用量记录</p>;
  }
  const total = stats.recent.reduce((sum, sample) => Math.max(sum, sample.input + sample.output), 1);
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-baseline justify-between">
        <span className="text-[12px] font-medium tabular-nums text-foreground">
          {formatTokens(stats.input + stats.output)} token
        </span>
        <span className="text-[11px] tabular-nums text-muted-foreground">
          {stats.cost !== null ? formatCost(stats.cost) : '费用未知'}
        </span>
      </div>
      <div className="flex h-10 items-end gap-[3px]">
        {stats.recent.map((sample) => (
          <div key={sample.seq} className="flex h-full min-w-[4px] flex-1 flex-col justify-end gap-[1px]">
            <span
              className="w-full rounded-[1px] bg-success/80"
              style={{ height: `${Math.max(2, (sample.output / total) * 100)}%` }}
            />
            <span
              className="w-full rounded-[1px] bg-info/80"
              style={{ height: `${Math.max(2, (sample.cached / total) * 100)}%` }}
            />
            <span
              className="w-full rounded-[1px] bg-cyan/80"
              style={{ height: `${Math.max(2, ((sample.input - sample.cached) / total) * 100)}%` }}
            />
          </div>
        ))}
      </div>
      <p className="text-[10px] tabular-nums text-faint">
        新输入 {formatTokens(stats.input - stats.cached)} · 缓存 {formatTokens(stats.cached)} · 输出 {formatTokens(stats.output)}
      </p>
    </div>
  );
}

function HealthBody({ stats }: { stats: HealthStats }) {
  if (stats.total === 0 && stats.verifyPassed === 0 && stats.verifyFailed === 0) {
    return <p className="text-[11px] text-faint">暂无运行记录</p>;
  }
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-baseline justify-between text-[11px]">
        <span className="tabular-nums font-medium text-success">
          {stats.rate !== null ? `${stats.rate.toFixed(1)}%` : '—'}
        </span>
        <span className="tabular-nums text-muted-foreground">
          {stats.completed} / {stats.total} 次工具成功
        </span>
      </div>
      <div className="flex h-1.5 overflow-hidden rounded-full bg-muted">
        <div className="bg-success" style={{ width: `${stats.rate ?? 0}%` }} />
        <div className="bg-danger" style={{ width: `${stats.rate !== null ? 100 - stats.rate : 0}%` }} />
      </div>
      <p className="text-[10px] tabular-nums text-faint">
        验收通过 {stats.verifyPassed} · 失败 {stats.verifyFailed}
      </p>
    </div>
  );
}
