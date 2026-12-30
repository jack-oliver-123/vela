import { taskCapabilities } from '../lib/taskState';
import {
  markVerificationBatchInterrupted,
  type VerificationBatchState,
} from '../lib/verificationBatch';
import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import type { Repository, Task } from '../lib/types';
import { Button } from './ui/button';

const labels = {
  ready: '就绪', awaiting_dependencies: '等待前置任务', blocked: '已阻塞',
  running: '验收中', unreconciled: '待核对', failed: '未通过', succeeded: '通过',
};

type Batch = VerificationBatchState;

const request = (action: object) => invoke<Batch | null>('vela_verification_batch', { action });

export function VerificationBatch({ tasks, repos, revision, navigate }: {
  tasks: Task[];
  repos: Repository[];
  revision: number;
  navigate: (task: string) => void;
}) {
  const [batch, setBatch] = useState<Batch | null>(null);
  const [selected, setSelected] = useState<string[]>([]);
  const [after, setAfter] = useState<Record<string, string>>({});
  const [parallel, setParallel] = useState(2);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState('');
  const submitting = useRef(false);
  const byId = new Map(tasks.map(task => [task.id, task]));
  const repo = byId.get(selected[0])?.repo;
  const available = (task: Task) => taskCapabilities(task).canBatchVerify && (!repo || repo === task.repo);
  const busy = pending || batch?.phase === 'running';

  useEffect(() => {
    let stale = false;
    request({ kind: 'read' }).then(value => {
      if (!stale) setBatch(value);
    }).catch(cause => {
      if (stale) return;
      setError(String(cause));
      // No executor call is in flight from this page, so a record still
      // saying running is stale, not busy: show it as interrupted.
      if (!pending) {
        setBatch(value => value && markVerificationBatchInterrupted(value));
      }
    });
    return () => { stale = true; };
  }, [revision, pending]);

  async function run(action: object) {
    if (busy || submitting.current) return;
    submitting.current = true;
    setPending(true);
    setError('');
    try {
      setBatch(await request(action));
      setSelected([]);
      setAfter({});
    } catch (cause) {
      setError(String(cause));
      // The call has ended, so this batch is no longer running even if
      // settling or re-reading its state failed. The read effect replaces
      // this with the stored state when it can.
      setBatch(value => value && markVerificationBatchInterrupted(value));
    } finally {
      submitting.current = false;
      setPending(false);
    }
  }

  const valid = selected.length >= 2 && selected.every(id => {
    const task = byId.get(id);
    return task && available(task);
  });

  return (
    <div className="scrollbar-thin max-h-[55vh] overflow-auto text-sm">
      {error && <p role="alert" className="break-words text-danger">{error}</p>}
      {batch && (
        <section className="mb-3 border-b border-border pb-2">
          <h3 className="font-medium">{batch.phase === 'interrupted' ? '批次已中断，未自动重跑' :
            batch.phase === 'running' ? '正在验收' : '最近一次验收'}</h3>
          {batch.steps.map(([id, status]) => (
            <div className="flex items-center gap-2 py-1" key={id}>
              <button className="min-w-0 flex-1 truncate text-left hover:underline" disabled={!byId.has(id)}
                onClick={() => navigate(id)}>{byId.get(id)?.title ?? id}</button>
              <span className="text-xs text-muted-foreground">{labels[status]}</span>
              {status === 'failed' && (batch.phase === 'settled' || batch.phase === 'interrupted') &&
                <Button size="sm" variant="secondary" disabled={busy || !byId.has(id)}
                  onClick={() => void run({ kind: 'retry', run: batch.runId, revision: batch.revision, node: id })}>
                  重试
                </Button>}
            </div>
          ))}
          {batch.phase === 'running' && <p className="text-xs text-muted-foreground">打开会话可处理审批或停止该任务。</p>}
          {batch.phase === 'interrupted' && <p className="text-xs text-muted-foreground">待核对的步骤不会自动重跑；已确认未通过的步骤可以手动重试，也可以重新发起验收。</p>}
          {batch.phase === 'settled' && batch.steps.some(([, state]) => state === 'failed') &&
            <p className="text-xs text-muted-foreground">重试通过后会继续验收依赖它的任务。</p>}
        </section>
      )}
      {!busy && <>
        <p className="mb-2 text-xs text-muted-foreground">选择同一项目下 2–5 个待审查的工作树，运行项目的 fast 验收。</p>
        {tasks.map(task => {
          const index = selected.indexOf(task.id);
          const choices = selected.slice(0, Math.max(0, index));
          return (
            <div key={task.id} className="flex items-center gap-2 py-1.5">
              <label className="flex min-w-0 flex-1 items-center gap-2">
                <input type="checkbox" checked={index >= 0} disabled={index < 0 && (!available(task) || selected.length >= 5)}
                  onChange={event => {
                    if (event.target.checked) setSelected([...selected, task.id]);
                    else {
                      setSelected(selected.filter(id => id !== task.id));
                      setAfter(Object.fromEntries(Object.entries(after).filter(([id, dep]) => id !== task.id && dep !== task.id)));
                    }
                  }} />
                <span className="min-w-0">
                  <span className="block truncate">{task.title}</span>
                  <span className="block truncate text-xs text-muted-foreground">{repos.find(r => r.id === task.repo)?.name} · {task.branch}</span>
                </span>
              </label>
              {choices.length > 0 &&
                <select className="max-w-[45%] bg-card text-xs" aria-label={task.title + ' 的前置任务'}
                  value={after[task.id] ?? ''} onChange={event => setAfter({...after, [task.id]:event.target.value})}>
                  <option value="">独立验收</option>
                  {choices.map(id => <option key={id} value={id}>等 {byId.get(id)?.title} 通过</option>)}
                </select>}
            </div>
          );
        })}
        <div className="mt-3 flex items-center justify-between">
          <label>并发上限 <select className="bg-card" value={parallel} onChange={e => setParallel(Number(e.target.value))}>
            {[1, 2, 3].map(n => <option key={n}>{n}</option>)}
          </select></label>
          <Button size="sm" disabled={!valid} onClick={() => void run({
            kind: 'start', parallel, nodes: selected.map(id => ({
              id, title: byId.get(id)?.title, role: '', dependsOn: after[id] ? [after[id]] : [],
            })),
          })}>开始验收</Button>
        </div>
      </>}
    </div>
  );
}
