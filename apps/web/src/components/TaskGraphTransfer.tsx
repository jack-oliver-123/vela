import { useState } from 'react';
import { exportTaskGraphDraft, importTaskGraphDraft, MAX_TRANSFER_BYTES } from '../lib/taskGraphTransfer';
import type { TaskGraphNode } from '../lib/taskGraphPlan';
import { Button } from './ui/button';
import { Textarea } from './ui/input';

export function TaskGraphTransfer({ nodes, onApply }: {
  nodes: TaskGraphNode[];
  onApply: (next: TaskGraphNode[]) => void;
}) {
  const [raw, setRaw] = useState('');
  const [error, setError] = useState('');
  const [exporting, setExporting] = useState(false);
  const [applied, setApplied] = useState(false);
  const [staged, setStaged] = useState<{ prior: TaskGraphNode[]; next: TaskGraphNode[] } | null>(null);

  function inspect() {
    setApplied(false);
    setStaged(null);
    setError('');
    try {
      setStaged({ prior: nodes, next: importTaskGraphDraft(raw) });
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : '无法读取草稿。');
    }
  }

  function apply() {
    if (!staged || staged.prior !== nodes) return;
    onApply(staged.next);
    setStaged(null);
    setRaw('');
    setApplied(true);
  }

  return (
    <details className="space-y-2 border-t border-border pt-2">
      <summary className="cursor-pointer text-xs font-medium">导入 / 导出 JSON</summary>
      <Button type="button" size="sm" variant="ghost" onClick={() => setExporting((visible) => !visible)}>
        {exporting ? '收起草稿 JSON' : '导出草稿 JSON'}
      </Button>
      {exporting && (
        <Textarea aria-label="导出的草稿 JSON" readOnly rows={4} value={exportTaskGraphDraft(nodes)} />
      )}
      <Textarea aria-label="待导入的草稿 JSON" placeholder="粘贴团队依赖计划 JSON" value={raw}
        onChange={(event) => {
          // Keep one extra code unit so oversized input is rejected, not silently truncated.
          setRaw(event.currentTarget.value.slice(0, MAX_TRANSFER_BYTES + 1));
          setStaged(null);
          setApplied(false);
          setError('');
        }} />
      <Button type="button" size="sm" variant="secondary" disabled={!raw.trim()} onClick={inspect}>预览导入</Button>
      {error && <p role="alert" className="text-xs text-danger">{error}</p>}
      {staged && staged.prior !== nodes && <p role="status" className="text-xs">当前草稿已更改，请重新预览导入。</p>}
      {staged?.prior === nodes && (
        <section aria-label="导入预览" className="space-y-2 border-l border-border pl-2">
          <p className="text-xs">用 {staged.next.length} 个任务替换当前 {nodes.length} 个任务。尚未校验，不会自动保存或启动。</p>
          <ol className="max-h-24 list-decimal overflow-auto pl-4 text-xs text-muted-foreground">
            {staged.next.map(({ id, title, role, dependsOn }) => (
              <li key={id} className="break-words">
                {title.trim() || '未命名任务'}{role && `（${role}）`}{dependsOn.length > 0 && ` · ${dependsOn.length} 项依赖`}
              </li>
            ))}
          </ol>
          <Button type="button" size="sm" variant="secondary" onClick={apply}>替换当前草稿</Button>
          <Button type="button" size="sm" variant="ghost" onClick={() => setStaged(null)}>取消导入</Button>
        </section>
      )}
      {applied && <p role="status" className="text-xs text-muted-foreground">已替换当前草稿。请重新校验，保存需手动操作。</p>}
    </details>
  );
}
