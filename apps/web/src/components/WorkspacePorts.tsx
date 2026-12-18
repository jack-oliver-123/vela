import { useRef, useState } from 'react';
import type { Task } from '../lib/types';
import { workspacePortRows } from '../lib/workspacePorts';
import { Button } from './ui/button';

type Source = 'local' | 'remote' | 'unavailable';
type PortRows = ReturnType<typeof workspacePortRows>;

export function WorkspacePorts({ task, source }: { task: Task; source: Source }) {
  if (!task.managed) return null;
  const rows = source === 'unavailable' ? [] : workspacePortRows(task, source === 'local');
  // Start fresh for a new allocation so an in-flight clipboard result can't
  // confirm a copy against a different task, environment, or port.
  const scope = JSON.stringify([task.repo, task.id, task.slot, source, rows]);
  return <PortDetails key={scope} rows={rows} source={source} />;
}

function PortDetails({ rows, source }: { rows: PortRows; source: Source }) {
  const latestCopy = useRef(0);
  const [feedback, setFeedback] = useState('');

  async function copy(value: string) {
    const request = ++latestCopy.current;
    setFeedback('');
    try {
      await navigator.clipboard.writeText(value);
      if (latestCopy.current === request) setFeedback(`已复制 ${value}`);
    } catch {
      if (latestCopy.current === request) setFeedback('复制失败，请选中文本手动复制。');
    }
  }

  return (
    <details className="shrink-0 border-b border-border pb-2 text-xs">
      <summary className="cursor-pointer py-1 font-medium">工作树端口</summary>
      {source === 'unavailable' ? (
        <p className="py-1 text-muted-foreground">暂时无法读取工作树端口。</p>
      ) : rows.length === 0 ? (
        <p className="py-1 text-muted-foreground">当前工作树没有分配端口。</p>
      ) : (
        <>
          <p className="py-1 text-muted-foreground">
            {source === 'local' ? '仅显示分配值，未检查服务是否运行。' : '这是 WSL 内的端口，未检查 Windows 是否可访问。'}
          </p>
          <ul className="scrollbar-thin max-h-32 overflow-y-auto">
            {rows.map(({name, value}) => (
              <li key={name} className="flex items-center justify-between gap-2">
                <span className="min-w-0 break-all">
                  {name}: <code>{value}</code>
                </span>
                <Button size="sm" variant="ghost" onClick={() => void copy(value)} aria-label={`复制 ${name} ${value}`}>
                  复制
                </Button>
              </li>
            ))}
          </ul>
          <p role="status" className="text-muted-foreground">{feedback}</p>
        </>
      )}
    </details>
  );
}
