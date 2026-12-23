import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { GitBranch, Plus } from 'lucide-react';
import {
  addTaskGraphNode,
  emptyGraphNode,
  formatTaskGraphPlan,
  MAX_GRAPH_NODES,
  normalizeTaskGraph,
  readTaskGraphDraft,
  removeTaskGraphNode,
  taskGraphStorageKey,
  validateTaskGraphPreview,
  type TaskGraphNode,
  type TaskGraphPreview,
} from '../lib/taskGraphPlan';
import { Button } from './ui/button';
import {
  SchedulerRecoveryRehearsal,
  validateSchedulerRehearsal,
  type RehearsalState,
} from './SchedulerRecoveryRehearsal';
import { TaskGraphTransfer } from './TaskGraphTransfer';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from './ui/dialog';
import { Input, Textarea } from './ui/input';

type PreviewState =
  | { status: 'idle' | 'pending' }
  | { status: 'failed'; message: string }
  | { status: 'verified'; preview: TaskGraphPreview; input: TaskGraphNode[] };

const boundText = (text: string, limit: number) => [...text].slice(0, limit).join('');

function loadDraft(key: string | null): { nodes: TaskGraphNode[]; error: string | null } {
  if (key === null) return { nodes:[emptyGraphNode('task-1')], error:null };
  try {
    return {nodes: readTaskGraphDraft(window.localStorage.getItem(key)), error:null};
  } catch {
    return {nodes:[emptyGraphNode('task-1')], error:'本地草稿无法读取。未覆盖已保存的内容。'};
  }
}

export function TeamTaskGraphDialog({
  repoId,
  storageScope,
  disabled,
  open: controlledOpen,
  onOpenChange,
}: {
  repoId: string;
  storageScope?: string;
  disabled: boolean;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
}) {
  const key = storageScope ? taskGraphStorageKey(storageScope, repoId) : null;
  const [initial] = useState(() => loadDraft(key));
  const [nodes, setNodes] = useState<TaskGraphNode[]>(initial.nodes);
  const [internalOpen, setInternalOpen] = useState(false);
  const controlled = controlledOpen !== undefined;
  const open = controlled ? controlledOpen : internalOpen;
  const [preview, setPreview] = useState<PreviewState>({status:'idle'});
  const [rehearsal, setRehearsal] = useState<RehearsalState>({status:'idle'});
  const [storageError, setStorageError] = useState(initial.error);
  const [notice, setNotice] = useState('');
  const [manualCopy, setManualCopy] = useState(false);
  const generation = useRef(0);
  useEffect(() => () => { generation.current++; }, []);

  const hasTitles = nodes.length > 0 && nodes.every((node) => node.title.trim() !== '');
  const input = preview.status === 'verified' ? preview.input : [];
  const result = preview.status === 'verified' ? preview.preview : null;
  const byId = new Map(input.map((node) => [node.id, node]));
  const exportText = result ? formatTaskGraphPlan(input, result) : '';

  function change(updater: (current: TaskGraphNode[]) => TaskGraphNode[]) {
    generation.current++;
    setNodes(updater);
    setRehearsal({status:'idle'});
    setPreview({status:'idle'});
    setManualCopy(false);
    setNotice('');
  }

  const update = (id: string, updater: (node: TaskGraphNode) => TaskGraphNode) =>
    change((current) => current.map((node) => node.id === id ? updater(node) : node));

  function openChanged(value: boolean) {
    if (!value) {
      generation.current++;
      setRehearsal({status:'idle'});
      setPreview((current) => current.status === 'pending' ? {status:'idle'} : current);
    }
    if (!controlled) setInternalOpen(value);
    onOpenChange?.(value);
  }

  function save() {
    if (key === null) return;
    setNotice('');
    try {
      window.localStorage.setItem(key, JSON.stringify(nodes));
      setStorageError(null);
      setNotice('草稿已保存到此设备。');
    } catch {
      setStorageError('本地草稿未保存，当前输入仍保留。');
    }
  }

  async function runPreview() {
    if (!hasTitles || preview.status === 'pending') return;
    const current = ++generation.current;
    const snapshot = normalizeTaskGraph(nodes);
    setPreview({status:'pending'});
    setRehearsal({status:'idle'});
    setNotice('');
    setManualCopy(false);
    try {
      const returned = await invoke<unknown>('vela_preview_task_graph', {nodes:snapshot});
      if (current !== generation.current) return;
      setPreview({status:'verified', preview:validateTaskGraphPreview(returned, snapshot), input:snapshot});
    } catch (error) {
      if (current !== generation.current) return;
      const reason = (error instanceof Error ? error.message : String(error)).trim().slice(0, 500);
      setPreview({status:'failed', message: reason || '暂时无法校验。'});
    }
  }

  async function rehearseRecovery() {
    if (preview.status !== 'verified' || rehearsal.status === 'pending') return;
    const current = ++generation.current;
    const snapshot = preview.input;
    setRehearsal({status:'pending'});
    try {
      const returned = await invoke<unknown>('vela_preview_scheduler_recovery', {nodes:snapshot});
      if (current !== generation.current) return;
      setRehearsal({status:'done', preview:validateSchedulerRehearsal(returned, snapshot)});
    } catch (error) {
      if (current !== generation.current) return;
      const message = (error instanceof Error ? error.message : String(error)).trim().slice(0, 500);
      setRehearsal({status:'error', message:message || '暂时无法演练。'});
    }
  }

  async function copy() {
    if (!exportText) return;
    const current = generation.current;
    try {
      await navigator.clipboard.writeText(exportText);
      if (current === generation.current) setNotice('已复制校验后的计划。');
    } catch {
      if (current === generation.current) {
        setManualCopy(true);
        setNotice('无法访问剪贴板，可手动复制。');
      }
    }
  }

  return (
    <Dialog open={open} onOpenChange={openChanged}>
      {!controlled && (
        <DialogTrigger asChild>
          <Button type="button" variant="ghost" size="sm" disabled={disabled}>
            <GitBranch size={14} aria-hidden="true" /> 团队依赖计划
          </Button>
        </DialogTrigger>
      )}
      <DialogContent className="w-[min(92vw,680px)]">
        <DialogHeader>
          <DialogTitle>团队依赖计划</DialogTitle>
          <DialogDescription>安排角色和前置任务。仅校验顺序，不会创建或启动会话。</DialogDescription>
        </DialogHeader>

        <div className="max-h-[52vh] space-y-3 overflow-y-auto px-1">
          {nodes.map((node, index) => {
            const number = index + 1;
            return (
              <fieldset className="min-w-0 space-y-1.5 border-t border-border pt-1" key={node.id}>
                <legend className="pr-2 text-xs font-medium">任务 {number}</legend>
                <div className="flex flex-wrap gap-2">
                  <Input
                    aria-label={`任务 ${number} 标题`}
                    placeholder="任务标题"
                    className="min-w-32 flex-1"
                    value={node.title}
                    onChange={(event) => {
                      const title = boundText(event.currentTarget.value, 160);
                      update(node.id, (old) => ({ ...old, title }));
                    }}
                  />
                  <Input
                    aria-label={`任务 ${number} 角色`}
                    placeholder="角色（可选）"
                    className="w-32"
                    value={node.role}
                    onChange={(event) => {
                      const role = boundText(event.currentTarget.value, 64);
                      update(node.id, (old) => ({ ...old, role }));
                    }}
                  />
                  <Button
                    type="button" size="sm" variant="ghost" aria-label={`删除任务 ${number}`}
                    onClick={() => change((current) => removeTaskGraphNode(current, node.id))}
                  >删除</Button>
                </div>
                {nodes.length > 1 && (
                  <details className="px-1 text-xs text-muted-foreground">
                    <summary className="cursor-pointer" aria-label={`选择任务 ${number} 的依赖`}>
                      前置任务{node.dependsOn.length > 0 ? `（${node.dependsOn.length}）` : ''}
                    </summary>
                    <div className="mt-1 grid gap-0.5 sm:grid-cols-2">
                      {nodes.map((candidate, candidateIndex) => candidate.id !== node.id && (
                        <label key={candidate.id} className="flex min-w-0 items-center gap-2 py-0.5">
                          <input
                            type="checkbox"
                            aria-label={`任务 ${number} 依赖任务 ${candidateIndex + 1}`}
                            checked={node.dependsOn.includes(candidate.id)}
                            onChange={(event) => {
                              const checked = event.currentTarget.checked;
                              update(node.id, (old) => ({
                                ...old,
                                dependsOn: checked ? [...old.dependsOn, candidate.id]
                                  : old.dependsOn.filter((id) => id !== candidate.id),
                              }));
                            }}
                          />
                          <span className="truncate">{candidate.title.trim() || `任务 ${candidateIndex + 1}`}</span>
                        </label>
                      ))}
                    </div>
                  </details>
                )}
              </fieldset>
            );
          })}
          <Button
            type="button" variant="ghost" size="sm" disabled={nodes.length >= MAX_GRAPH_NODES}
            onClick={() => change(addTaskGraphNode)}
          ><Plus size={14} aria-hidden="true" /> 添加任务</Button>
          {preview.status === 'failed' && <p role="alert" className="break-words text-xs text-danger">校验未通过：{preview.message}</p>}
          {result && (
            <section aria-label="执行分层" className="space-y-2 border-t border-border pt-2">
              <h3 className="text-sm font-medium">执行分层</h3>
              <ol className="space-y-2">
                {result.layers.map((layer, index) => (
                  <li key={index} className="border-l border-border pl-2">
                    <h4 className="text-xs font-medium">第 {index + 1} 层{layer.length > 1 ? ' · 可并行安排' : ''}</h4>
                    <ul className="mt-0.5 space-y-0.5 text-xs text-muted-foreground">
                      {layer.map((id) => {
                        const node = byId.get(id)!;
                        return (
                          <li key={id} className="break-words">
                            {node.title}{node.role && `（${node.role}）`}
                            {node.dependsOn.length > 0 && <span className="ml-1">等待：{node.dependsOn.map((dependency) => byId.get(dependency)!.title).join('、')}</span>}
                          </li>
                        );
                      })}
                    </ul>
                  </li>
                ))}
              </ol>
            </section>
          )}
          {result && <SchedulerRecoveryRehearsal nodes={input} state={rehearsal} onRun={rehearseRecovery} />}
          {manualCopy && exportText && <Textarea aria-label="已校验的计划文本" readOnly value={exportText} />}
          <TaskGraphTransfer nodes={nodes} onApply={(next) => change(() => next)} />
        </div>

        <div className="flex flex-wrap items-center gap-2 border-t border-border pt-2">
          <Button type="button" variant="ghost" size="sm" disabled={key === null} onClick={save}>保存本地草稿</Button>
          <Button type="button" variant="secondary" size="sm" disabled={!hasTitles || preview.status === 'pending'} onClick={runPreview}>
            {preview.status === 'pending' ? '正在校验…' : '校验计划'}
          </Button>
          <Button type="button" size="sm" disabled={!result} onClick={copy}>复制已校验计划</Button>
        </div>
        {key === null && <p className="text-xs text-muted-foreground">当前环境未就绪，暂不能保存草稿。</p>}
        {storageError && <p role="alert" className="text-xs text-danger">{storageError}</p>}
        {notice && <p role="status" className="text-xs text-muted-foreground">{notice}</p>}
      </DialogContent>
    </Dialog>
  );
}
