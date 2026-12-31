/**
 * 运行概览的归一化计算（纯函数）。
 *
 * 输入只有快照任务与 `events.seq` 归一化事件，不触碰 ACP 原始报文，
 * 也不为展示编造指标：没有采样时返回 null / 空数组，由界面显示「暂无」。
 */
import { normalizeReasonKind } from './taskProjection';
import { taskState } from './taskState';
import type { Event, Task } from './types';

export type ObservationTone = 'neutral' | 'info' | 'cyan' | 'warning' | 'danger' | 'success';

export interface AttentionItem {
  taskId: string;
  title: string;
  label: string;
  tone: 'warning' | 'danger';
}

export interface ProgressStage {
  label: string;
  count: number;
}

export interface TaskProgress {
  taskId: string;
  title: string;
  stateLabel: string;
  stages: ProgressStage[];
  total: number;
}

export interface ToolDurationStats {
  count: number;
  failed: number;
  p50Ms: number | null;
  p95Ms: number | null;
  maxMs: number | null;
  /** 最近 24 次有效耗时，供柱状概览使用。 */
  recent: number[];
}

export interface UsageTurn {
  seq: number;
  input: number;
  cached: number;
  output: number;
}

export interface UsageStats {
  samples: number;
  input: number;
  cached: number;
  output: number;
  /** 全部样本都有费用时才有值；否则为 null，界面显示「费用未知」。 */
  cost: number | null;
  /** 最近 14 次用量，按 seq 升序。 */
  recent: UsageTurn[];
}

export interface HealthStats {
  total: number;
  completed: number;
  failed: number;
  /** 工具成功率，无采样时为 null。 */
  rate: number | null;
  verifyPassed: number;
  verifyFailed: number;
}

export interface ObservabilityReport {
  attention: AttentionItem[];
  progress: TaskProgress | null;
  tools: ToolDurationStats;
  usage: UsageStats;
  health: HealthStats;
  totals: {
    tasks: number;
    events: number;
    turns: number;
  };
}

const RECENT_TOOL_SAMPLES = 24;
const RECENT_USAGE_SAMPLES = 14;

function str(data: Record<string, unknown>, key: string): string {
  return typeof data[key] === 'string' ? (data[key] as string) : '';
}

function nonNegative(data: Record<string, unknown>, key: string): number {
  const value = data[key];
  return typeof value === 'number' && Number.isFinite(value) && value > 0 ? value : 0;
}

function percentile(sorted: number[], p: number): number {
  const rank = Math.min(Math.max(Math.ceil((p / 100) * sorted.length), 1), sorted.length);
  return sorted[rank - 1] ?? 0;
}

/** 最近一次 state_changed 的 reason；按归一化语义分类，不耦合后端文案。 */
function latestReasonKind(events: Event[]): ReturnType<typeof normalizeReasonKind> | null {
  for (let index = events.length - 1; index >= 0; index -= 1) {
    if (events[index].kind === 'task.state_changed') {
      const { data } = events[index];
      return normalizeReasonKind(str(data, 'reason'), data.reasonCode);
    }
  }
  return null;
}

export function buildObservability(
  tasks: Task[],
  selectedTaskId: string | null,
  eventsByTask: Record<string, Event[]>,
): ObservabilityReport {
  const attention: AttentionItem[] = [];
  const durations: { seq: number; ms: number }[] = [];
  let timedFailures = 0;
  let sampledTasks = 0;
  let toolCompleted = 0;
  let toolFailed = 0;
  let verifyPassed = 0;
  let verifyFailed = 0;
  let eventsCount = 0;
  let turns = 0;
  const usageSamples: UsageTurn[] = [];
  const usageCosts: number[] = [];

  for (const task of tasks) {
    const events = eventsByTask[task.id] ?? [];
    if (eventsByTask[task.id]) sampledTasks += 1;
    eventsCount += events.length;
    if (task.state === 'NEEDS_YOU') {
      const kind = latestReasonKind(events);
      attention.push({
        taskId: task.id,
        title: task.title,
        label: kind === 'verify-failed' ? '验收失败' : '需要你处理',
        tone: kind === 'verify-failed' ? 'danger' : 'warning',
      });
    }
    for (const event of events) {
      switch (event.kind) {
        case 'kernel.usage': {
          const input = nonNegative(event.data, 'input');
          const cached = nonNegative(event.data, 'cached');
          const output = nonNegative(event.data, 'output');
          const cost = event.data.estimatedCostUsd;
          if (input === 0 && output === 0 && cost == null) break;
          usageSamples.push({
            seq: event.seq,
            input,
            cached: Math.min(cached, input),
            output,
          });
          turns += 1;
          if (typeof cost === 'number' && Number.isFinite(cost) && cost >= 0) {
            usageCosts.push(cost);
          }
          break;
        }
        case 'tool.result': {
          const status = str(event.data, 'status');
          if (status === 'completed') toolCompleted += 1;
          else if (status === 'failed') toolFailed += 1;
          const duration = nonNegative(event.data, 'durationMs');
          if (duration > 0) {
            durations.push({ seq: event.seq, ms: duration });
            if (status === 'failed') timedFailures += 1;
          }
          break;
        }
        case 'verify.result': {
          const status = str(event.data, 'status');
          if (status === 'passed') verifyPassed += 1;
          else if (status === 'failed' || status === 'timeout') verifyFailed += 1;
          break;
        }
        default:
          break;
      }
    }
  }

  usageSamples.sort((a, b) => a.seq - b.seq);
  const recentUsage = usageSamples.slice(-RECENT_USAGE_SAMPLES);
  const cost = usageCosts.length === usageSamples.length && usageSamples.length > 0
    ? usageCosts.reduce((sum, value) => sum + value, 0)
    : null;
  const usage: UsageStats = {
    samples: usageSamples.length,
    input: usageSamples.reduce((sum, sample) => sum + sample.input, 0),
    cached: usageSamples.reduce((sum, sample) => sum + sample.cached, 0),
    output: usageSamples.reduce((sum, sample) => sum + sample.output, 0),
    cost,
    recent: recentUsage,
  };

  durations.sort((a, b) => a.seq - b.seq);
  const sortedDurations = durations.map(sample => sample.ms).sort((a, b) => a - b);
  const tools: ToolDurationStats = {
    count: durations.length,
    failed: timedFailures,
    p50Ms: sortedDurations.length > 0 ? percentile(sortedDurations, 50) : null,
    p95Ms: sortedDurations.length > 0 ? percentile(sortedDurations, 95) : null,
    maxMs: sortedDurations.length > 0 ? (sortedDurations.at(-1) ?? null) : null,
    recent: durations.slice(-RECENT_TOOL_SAMPLES).map(sample => sample.ms),
  };

  const toolTotal = toolCompleted + toolFailed;
  const health: HealthStats = {
    total: toolTotal,
    completed: toolCompleted,
    failed: toolFailed,
    rate: toolTotal > 0 ? (toolCompleted / toolTotal) * 100 : null,
    verifyPassed,
    verifyFailed,
  };

  const selected = tasks.find((task) => task.id === selectedTaskId) ?? null;
  let progress: TaskProgress | null = null;
  if (selected) {
    const events = eventsByTask[selected.id] ?? [];
    const stages: ProgressStage[] = [
      { label: '提问', count: 0 },
      { label: '工具', count: 0 },
      { label: '验收', count: 0 },
      { label: '技能', count: 0 },
    ];
    for (const event of events) {
      if (event.kind === 'message.delta' && str(event.data, 'role') === 'user') stages[0].count += 1;
      else if (event.kind === 'tool.call') stages[1].count += 1;
      else if (event.kind === 'verify.result' && str(event.data, 'status') !== 'running') stages[2].count += 1;
      else if (event.kind === 'skill.activated') stages[3].count += 1;
    }
    progress = {
      taskId: selected.id,
      title: selected.title,
      stateLabel: taskState(selected.state).label,
      stages,
      total: stages.reduce((sum, stage) => sum + stage.count, 0),
    };
  }

  return {
    attention,
    progress,
    tools,
    usage,
    health,
    totals: { tasks: sampledTasks, events: eventsCount, turns },
  };
}

export function formatTokens(value: number): string {
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(1)}M`;
  if (value >= 10_000) return `${(value / 1_000).toFixed(0)}K`;
  if (value >= 1_000) return `${(value / 1_000).toFixed(1)}K`;
  return String(value);
}

export function formatDuration(ms: number): string {
  if (ms >= 60_000) return `${(ms / 60_000).toFixed(1)} 分`;
  if (ms >= 1_000) return `${(ms / 1_000).toFixed(1)} 秒`;
  return `${Math.round(ms)} ms`;
}

export function formatCost(cost: number): string {
  return `$${cost < 0.01 ? cost.toFixed(4) : cost.toFixed(2)}`;
}
