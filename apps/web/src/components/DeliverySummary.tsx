import { useEffect, useRef, useState } from 'react';
import { api } from '../lib/api';
import { deliverySummary, type RemoteChecks } from '../lib/delivery-summary';
import type { Task, TranscriptRow } from '../lib/types';
import { Button } from './ui/button';
import { GitHubChecks } from './GitHubChecks';

type VerifyRow = Extract<TranscriptRow, { kind: 'verify' }>;

export function DeliverySummary({ task, verification }: { task: Task; verification: VerifyRow[] }) {
  const [diff, setDiff] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [feedback, setFeedback] = useState('');
  const [remote, setRemote] = useState<RemoteChecks | null>(null);
  const request = useRef(0);

  useEffect(() => () => { request.current++; }, []);

  async function generate() {
    const operation = ++request.current;
    setDiff(null);
    setFeedback('');
    setBusy(true);
    try {
      const result = await api.diff(task.id);
      if (operation === request.current) setDiff(result);
    } catch {
      if (operation === request.current) setFeedback('无法读取当前改动，请重试。');
    } finally {
      if (operation === request.current) setBusy(false);
    }
  }

  const summary = diff === null ? null : deliverySummary(task, diff, verification, remote);
  return (
    <div className="shrink-0 space-y-2">
      <GitHubChecks onResult={setRemote} />
      <Button size="sm" variant="ghost" disabled={busy} onClick={generate}>
        {busy ? '正在读取改动…' : summary === null ? '生成 PR 交付摘要' : '刷新 PR 交付摘要'}
      </Button>
      {summary !== null && (
        <>
          <textarea aria-label="PR 交付摘要" readOnly value={summary} rows={7}
            className="w-full resize-y rounded-md border border-border bg-card p-2 font-mono text-xs" />
          <Button size="sm" variant="secondary" onClick={async () => {
            try {
              await navigator.clipboard.writeText(summary);
              setFeedback('已复制');
            } catch {
              setFeedback('无法访问剪贴板，可手动选中并复制。');
            }
          }}>复制摘要</Button>
          <Button size="sm" variant="ghost" onClick={() => { setDiff(null); setFeedback(''); }}>关闭摘要</Button>
        </>
      )}
      {feedback && <p role="status" className="text-xs text-muted-foreground">{feedback}</p>}
    </div>
  );
}
