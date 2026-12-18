export interface StateMeta {
  label: string;
  /** Tailwind background class for the status dot; null means no dot. */
  dot: string | null;
  /** Text tone for the label. */
  tone: string;
  breathe?: boolean;
}

const states: Record<string, StateMeta> = {
  NEEDS_YOU: { label: '需要你', dot: 'bg-amber', tone: 'text-accent-foreground' },
  WORKING: { label: '运行中', dot: 'bg-info', tone: 'text-info', breathe: true },
  VERIFYING: { label: '验收中', dot: 'bg-cyan', tone: 'text-cyan' },
  READY_FOR_REVIEW: { label: '待审查', dot: 'bg-success', tone: 'text-success' },
  SLEEPING_DONE: { label: '已休眠', dot: null, tone: 'text-faint' },
};

export function stateMeta(state: string): StateMeta {
  return states[state] ?? { label: state, dot: null, tone: 'text-muted-foreground' };
}

export function StatusDot({ state, className = '' }: { state: string; className?: string }) {
  const meta = stateMeta(state);
  if (!meta.dot) return null;
  return (
    <span
      aria-hidden
      className={`status-dot ${meta.dot} ${meta.breathe ? 'breathe' : ''} ${className}`}
    />
  );
}
