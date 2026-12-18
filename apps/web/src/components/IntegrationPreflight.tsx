import { useEffect, useRef, useState } from 'react';
import { api } from '../lib/api';
import { readIntegrationPreflight, type IntegrationPreflight as Result } from '../lib/integrationPreflight';
import { Button } from './ui/button';

export function IntegrationPreflight({ task, available }: { task: string; available: boolean }) {
  const ticket = useRef(0);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const [result, setResult] = useState<Result | null>(null);
  useEffect(() => () => { ticket.current++; }, []);

  async function inspect() {
    if (!available || busy) return;
    const current = ++ticket.current;
    setResult(null);
    setFailed(false);
    setBusy(true);
    try {
      const snapshot = readIntegrationPreflight(await api.integrationPreflight(task), task);
      if (current === ticket.current) {
        setResult(snapshot);
        setFailed(snapshot === null);
      }
    } catch {
      if (current === ticket.current) setFailed(true);
    } finally {
      if (current === ticket.current) setBusy(false);
    }
  }

  const current = available ? result : null;
  const tree = current?.workingTree === 'clean' ? '干净'
    : current?.workingTree === 'dirty' ? '有未提交改动' : '未确认';
  const treeNote = current?.workingTreeReason === 'filter_configuration'
    ? '检测到 Git 过滤器配置（可能来自全局设置）。为避免执行过滤命令，未读取工作树状态。'
    : current?.workingTreeReason === 'submodule'
      ? '工作树含子模块。预检未读取子模块状态。' : null;
  const commits = current?.independentCommits === true ? '有'
    : current?.independentCommits === false ? '没有' : '未确认';

  return (
    <section aria-label="本地集成预检" className="shrink-0 space-y-2 border-t border-border pt-2">
      <Button size="sm" variant="ghost" onClick={inspect} disabled={!available || busy}>
        检查本地集成条件
      </Button>
      {available && busy && <p role="status" className="text-xs text-muted-foreground">正在读取当前任务的集成条件…</p>}
      {(!available || failed) && <p role="status" className="text-xs text-muted-foreground">暂无法读取本地集成条件。</p>}
      {current && (
        <div className="max-h-36 space-y-1 overflow-y-auto text-xs">
          <dl className="grid grid-cols-[max-content_minmax(0,1fr)] gap-x-2 gap-y-1">
            <dt>任务分支</dt><dd className="break-all">{current.worktreeBranch}</dd>
            <dt>集成目标</dt><dd className="break-all">{current.targetBranch ?? '未确认'}</dd>
            <dt>工作树状态</dt><dd>{tree}</dd>
            <dt>独立提交</dt><dd>{commits}</dd>
            <dt>验证配置</dt><dd>{current.verificationConfigured ? '已配置 build / test' : '缺少有效的 build / test'}</dd>
          </dl>
          {treeNote && <p className="text-muted-foreground">{treeNote}</p>}
          <p role="status" className="font-medium">
            {current.ready ? '条件齐备，未执行集成。' : '条件未齐备，未执行集成。'}
          </p>
          <p className="text-muted-foreground">这不是执行授权。</p>
        </div>
      )}
    </section>
  );
}
