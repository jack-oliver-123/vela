import { taskState } from './taskState';
import type { Engine, Task, TaskActivity } from './types';

export interface AgentLogItem {
  id: string;
  code: string;
  title: string;
  activity: string;
  status: string;
  tone: 'high' | 'normal' | 'cyan';
  engineLabel: string;
  engineKey: string;
  elapsed: string;
  attention: boolean;
  running: boolean;
  seq: number;
}

export interface EngineAvatar {
  key: string;
  label: string;
  color: string;
}

const AVATAR_COLORS = ['#4f46e5', '#d97706', '#0891b2', '#047857', '#be123c'];

function avatarColor(index: number) {
  return AVATAR_COLORS[index % AVATAR_COLORS.length];
}

export function formatElapsed(ms: number, now = Date.now()) {
  if (!Number.isFinite(ms) || ms <= 0) return '刚刚';
  const minutes = Math.floor(ms / 60_000);
  if (minutes < 1) return '刚刚';
  if (minutes < 60) return `${minutes} 分钟`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} 小时`;
  return `${Math.floor(hours / 24)} 天`;
}

function fallbackActivity(task: Task) {
  const meta = taskState(task.state);
  if (meta.needsYou) return '等待你处理';
  if (task.state === 'VERIFYING') return '正在验收改动';
  if (task.state === 'WORKING') return '正在工作';
  return meta.label;
}

/** 活跃任务日志：只消费快照与归一化活动，不解析 ACP 原始报文。 */
export function buildAgentTaskLog(
  tasks: Task[],
  activities: TaskActivity[],
  engines: Engine[],
  now = Date.now(),
): AgentLogItem[] {
  const byTask = new Map(activities.map((item) => [item.task, item]));
  const engineNames = new Map(engines.map((engine) => [engine.id, engine.name]));
  return tasks
    .filter((task) => {
      const meta = taskState(task.state);
      return meta.running || meta.needsYou;
    })
    .map((task): AgentLogItem => {
      const activity = byTask.get(task.id);
      const meta = taskState(task.state);
      const engineKey = task.engine || 'vela-builtin';
      const updated = task.updated > 0
        ? (task.updated < 1_000_000_000_000 ? task.updated * 1000 : task.updated)
        : 0;
      const elapsedMs = activity?.elapsed_ms ?? (updated > 0 ? Math.max(0, now - updated) : 0);
      return {
        id: task.id,
        code: task.id.slice(0, 6).toUpperCase(),
        title: task.title,
        activity: activity?.label || fallbackActivity(task),
        status: meta.label,
        tone: meta.needsYou ? 'high' : (task.state === 'VERIFYING' ? 'cyan' : 'normal'),
        engineLabel: engineNames.get(engineKey) || engineKey,
        engineKey,
        elapsed: formatElapsed(elapsedMs, now),
        attention: meta.needsYou,
        running: meta.running,
        seq: activity?.seq ?? 0,
      };
    })
    .sort((a, b) => {
      if (a.attention !== b.attention) return a.attention ? -1 : 1;
      return b.seq - a.seq;
    });
}

/** 日志只包含运行中和待处理任务。是否仍有活动回合由 stop 最终确认。 */
export async function pauseLogTasks(items: AgentLogItem[], stop: (id: string) => Promise<void>) {
  let paused = 0;
  let ended = 0;
  const failures: string[] = [];
  for (const item of items) {
    try {
      await stop(item.id);
      paused++;
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      if (message === '任务未运行') ended++;
      else failures.push(`${item.title}：${message}`);
    }
  }
  return { paused, ended, failures };
}

export function engineAvatars(items: AgentLogItem[], limit = 3): {
  shown: EngineAvatar[];
  extra: number;
} {
  const distinct = new Map<string, EngineAvatar>();
  for (const item of items) {
    if (!distinct.has(item.engineKey)) {
      distinct.set(item.engineKey, {
        key: item.engineKey,
        label: item.engineLabel,
        color: '',
      });
    }
  }
  const all = [...distinct.values()].map((avatar, index) => ({
    ...avatar,
    color: avatarColor(index),
  }));
  return { shown: all.slice(0, limit), extra: Math.max(0, all.length - limit) };
}
