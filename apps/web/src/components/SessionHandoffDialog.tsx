import { useState } from 'react';
import { ArrowRightLeft } from 'lucide-react';
import { handoffContent, MAX_HANDOFF_LENGTH, type HandoffPlacement } from '../lib/sessionHandoff';
import type { Task } from '../lib/types';
import { Button } from './ui/button';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from './ui/dialog';
import { Textarea } from './ui/input';

interface HandoffProps {
  source: Task;
  targets: Task[];
  disabled: boolean;
  readTarget: (id: string) => { revision: number; hasText: boolean } | null;
  onApply: (placement: HandoffPlacement) => boolean;
}

interface HandoffPreview {
  targetId: string;
  text: string;
  revision: number;
  conflict: boolean;
}

export function SessionHandoffDialog({ source, targets, disabled, readTarget, onApply }: HandoffProps) {
  const [open, setOpen] = useState(false);
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger asChild>
        <Button type="button" size="sm" variant="ghost" disabled={disabled} title="交接到同项目会话">
          <ArrowRightLeft size={14} aria-hidden="true" />
          交接
        </Button>
      </DialogTrigger>
      <DialogContent className="w-[min(92vw,560px)]">
        <HandoffEditor source={source} targets={targets} disabled={disabled}
          readTarget={readTarget} onApply={onApply} close={() => setOpen(false)} />
      </DialogContent>
    </Dialog>
  );
}

function HandoffEditor({ source, targets, disabled, readTarget, onApply, close }: HandoffProps & { close: () => void }) {
  const [targetId, setTargetId] = useState('');
  const [text, setText] = useState('');
  const [preview, setPreview] = useState<HandoffPreview | null>(null);
  const [append, setAppend] = useState(false);
  const [error, setError] = useState('');
  const chosen = targets.find((target) => target.id === (preview?.targetId ?? targetId));
  const shortLabel = (task: Task) => `${task.title}${task.branch && ` · ${task.branch}`}`;
  const fullLabel = (task: Task) => {
    const label = shortLabel(task);
    return targets.some((other) => other.id !== task.id && shortLabel(other) === label)
      ? `${label} · ${task.id}` : label;
  };
  const current = preview && chosen ? readTarget(chosen.id) : null;
  const stale = !!preview && (!current || current.revision !== preview.revision);

  function prepare() {
    setError('');
    const content = handoffContent(text);
    const draft = chosen && readTarget(chosen.id);
    if (disabled || !content || !draft || !chosen) return;
    setAppend(false);
    setPreview({targetId:chosen.id, text:content, revision:draft.revision, conflict:draft.hasText});
  }

  function apply() {
    if (!preview || disabled || stale || (preview.conflict && !append)) return;
    if (onApply({targetId:preview.targetId, text:preview.text, revision:preview.revision, append})) {
      close();
    } else {
      setError('会话或目标草稿已变化，请重新预览。');
      setPreview(null);
    }
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>会话交接</DialogTitle>
        <DialogDescription>只填入目标的消息草稿，不会发送。</DialogDescription>
      </DialogHeader>
      <div className="min-h-0 space-y-3 overflow-y-auto">
        <p className="truncate text-xs text-muted-foreground">来源：{source.title}</p>
        {preview ? (
          <>
            <p className="truncate text-sm font-medium">目标：{chosen ? fullLabel(chosen) : '会话已不可用'}</p>
            <pre aria-label="交接预览" className="max-h-52 overflow-auto whitespace-pre-wrap break-words rounded-md bg-subtle p-2 text-sm">{preview.text}</pre>
            {preview.conflict && !stale && (
              <label className="flex items-center gap-2 text-sm">
                <input type="checkbox" checked={append} onChange={(event) => setAppend(event.currentTarget.checked)} />
                追加到现有草稿
              </label>
            )}
            {stale && <p role="alert" className="text-xs text-danger">会话或目标草稿已变化，请重新预览。</p>}
          </>
        ) : (
          <>
            <label className="grid gap-1 text-xs">
              目标会话
              <select
                aria-label="目标会话"
                className="min-w-0 rounded-md border border-border bg-card px-2 py-1.5 text-sm"
                value={chosen?.id ?? ''}
                onChange={(event) => setTargetId(event.currentTarget.value)}
              >
                <option value="">选择同项目会话</option>
                {targets.map((target) => (
                  <option key={target.id} value={target.id}>{fullLabel(target)}</option>
                ))}
              </select>
            </label>
            {targets.length === 0 && <p className="text-xs text-muted-foreground">同项目中没有可交接的其他会话。</p>}
            <Textarea aria-label="交接内容" placeholder="写下已完成的工作、待办和验收方式"
              value={text} onChange={(event) => setText(event.currentTarget.value)} maxLength={MAX_HANDOFF_LENGTH} />
          </>
        )}
      </div>
      {error && <p role="alert" className="text-xs text-danger">{error}</p>}
      <div className="flex items-center justify-end gap-2">
        <Button type="button" variant="ghost" size="sm" onClick={close}>取消</Button>
        {preview ? (
          <>
            <Button type="button" variant="secondary" size="sm" onClick={() => { setPreview(null); setError(''); }}>返回编辑</Button>
            <Button type="button" size="sm" disabled={disabled || stale || (preview.conflict && !append)} onClick={apply}>
              放入目标草稿
            </Button>
          </>
        ) : (
          <Button type="button" size="sm" disabled={disabled || !chosen || !handoffContent(text)} onClick={prepare}>预览交接</Button>
        )}
      </div>
    </>
  );
}
