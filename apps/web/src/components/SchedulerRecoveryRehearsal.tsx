import type { TaskGraphNode } from '../lib/taskGraphPlan';
import { Button } from './ui/button';

const statusLabel = {
  awaiting_dependencies: '等待依赖',
  ready: '可安排',
  blocked: '已阻塞',
  running: '运行中（模拟）',
  unreconciled: '待对账（模拟）',
  failed: '失败（模拟）',
  succeeded: '成功（模拟）',
} as const;
type SchedulerStatus = keyof typeof statusLabel;

interface NodeSnapshot { id: string; status: SchedulerStatus }
interface Rehearsal {
  interruptedNode: string;
  beforeRestart: NodeSnapshot[];
  afterRestart: NodeSnapshot[];
  readyAfterRestart: string[];
}

export type RehearsalState =
  | { status: 'idle' | 'pending' }
  | { status: 'error'; message: string }
  | { status: 'done'; preview: Rehearsal };

export function validateSchedulerRehearsal(raw: unknown, nodes: TaskGraphNode[]): Rehearsal {
  const message = '离线演练返回了无法识别的结果。';
  if (!raw || typeof raw !== 'object') throw new Error(message);
  const data = raw as Record<string, unknown>;
  const ids = new Set(nodes.map(({ id }) => id));
  const interruptedNode = data.interruptedNode;
  if (typeof interruptedNode !== 'string' || !ids.has(interruptedNode)) throw new Error(message);

  function readRows(value: unknown): NodeSnapshot[] {
    if (!Array.isArray(value) || value.length !== ids.size) throw new Error(message);
    const seen = new Set<string>();
    return value.map((row: unknown) => {
      if (!row || typeof row !== 'object') throw new Error(message);
      const { id, status } = row as Record<string, unknown>;
      if (typeof id !== 'string' || !ids.has(id) || seen.has(id)
        || typeof status !== 'string' || !Object.hasOwn(statusLabel, status)) throw new Error(message);
      seen.add(id);
      return { id, status: status as SchedulerStatus };
    });
  }

  const beforeRestart = readRows(data.beforeRestart);
  const afterRestart = readRows(data.afterRestart);
  const readyAfterRestart = data.readyAfterRestart;
  if (!Array.isArray(readyAfterRestart) || new Set(readyAfterRestart).size !== readyAfterRestart.length
    || readyAfterRestart.some((id: unknown) =>
      typeof id !== 'string' || !afterRestart.some((row) => row.id === id && row.status === 'ready'))
    || !beforeRestart.some((row) => row.id === interruptedNode && row.status === 'running')
    || !afterRestart.some((row) => row.id === interruptedNode && row.status === 'unreconciled')) throw new Error(message);
  return { interruptedNode, beforeRestart, afterRestart, readyAfterRestart };
}

export function SchedulerRecoveryRehearsal({ nodes, state, onRun }: {
  nodes: TaskGraphNode[];
  state: RehearsalState;
  onRun: () => void;
}) {
  const names = new Map(nodes.map(({ id, title }) => [id, title]));
  const preview = state.status === 'done' ? state.preview : null;
  return (
    <section aria-label="离线调度恢复演练" className="space-y-1.5 border-t border-border pt-2">
      <h3 className="text-sm font-medium">离线调度恢复演练</h3>
      <p className="text-xs text-muted-foreground">只模拟中断后会发生什么，不会启动 Agent 或真实任务。</p>
      <Button type="button" size="sm" variant="ghost" disabled={state.status === 'pending'} onClick={onRun}>
        {state.status === 'pending' ? '正在演练…' : '演练调度恢复'}
      </Button>
      {state.status === 'error' && <p role="alert" className="break-words text-xs text-danger">演练失败：{state.message}</p>}
      {preview && (
        <div className="space-y-1 text-xs" aria-live="polite">
          <p>模拟中断：{names.get(preview.interruptedNode)}</p>
          <ul className="space-y-0.5 text-muted-foreground">
            {preview.afterRestart.map(({ id, status }) => {
              const before = preview.beforeRestart.find((row) => row.id === id)?.status ?? status;
              return (
                <li key={id} className="break-words">
                  {names.get(id)}：{before !== status && <>{statusLabel[before]} → </>}{statusLabel[status]}
                </li>
              );
            })}
          </ul>
          <p className="break-words">
            恢复后可安排（模拟）：{preview.readyAfterRestart.map((id) => names.get(id)).join('、') || '无'}
          </p>
        </div>
      )}
    </section>
  );
}
