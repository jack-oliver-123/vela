import type { Task } from './types';

type Role = 'running' | 'attention' | 'review' | 'sleeping' | 'archived' | 'unknown';

function describeState(
  role: Role,
  label: string,
  variant: 'info' | 'warning' | 'secondary' | 'outline' = 'outline',
  dot = 'bg-border-strong',
) {
  return {
    label, variant, dot,
    running: role === 'running',
    needsYou: role === 'attention',
    canReview: role === 'review',
    canRemember: role !== 'archived',
    canReceiveHandoff: role !== 'archived' && role !== 'sleeping',
    sleeping: role === 'sleeping',
  };
}

const states = new Map([
  ['WORKING', describeState('running', '运行中', 'info', 'bg-info breathe')],
  ['NEEDS_YOU', describeState('attention', '需要你', 'warning', 'bg-amber')],
  ['VERIFYING', describeState('running', '验收中', 'info', 'bg-cyan')],
  ['READY_FOR_REVIEW', describeState('review', '待审查', 'secondary', 'bg-success')],
  ['SLEEPING_DONE', describeState('sleeping', '已休眠', 'outline', 'bg-sleeping')],
]);

export const taskStateOptions = Array.from(states, ([state, meta]) => [state, meta.label] as const);

export function taskState(state: string) {
  const archived = state === 'ARCHIVED' || state === 'ARCHIVING';
  return states.get(state) ?? describeState(archived ? 'archived' : 'unknown', state);
}

export function taskCapabilities(
  task: Pick<Task, 'state' | 'slot' | 'terminal_open'>,
  pendingApproval = false,
) {
  const meta = taskState(task.state);
  const running = meta.running || (meta.needsYou && pendingApproval);
  const assigned = task.slot !== null;
  return {
    ...meta,
    running,
    canWake: meta.sleeping && !assigned,
    canSleep: !meta.sleeping && assigned && !running,
    canBatchVerify: meta.canReview && assigned && !task.terminal_open,
  };
}

export function StatusDot({ state, className = '' }: { state: string; className?: string }) {
  return <span aria-hidden className={`status-dot ${taskState(state).dot} ${className}`} />;
}
