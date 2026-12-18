import { useEffect, useRef, useState } from 'react';
import { CheckCircle2, Circle, RefreshCw, XCircle } from 'lucide-react';
import { EVIDENCE_BYTES_LIMIT, previewEvidence, type EvidencePreview } from '../lib/evidence-preview';
import { api } from '../lib/api';
import { LatestReviewRequest } from '../lib/review-diff';
import type { EvidenceEntry } from '../lib/types';
import { verifyRuns, type VerifyRow } from '../lib/verify-history';
import { Badge } from './ui/badge';
import { Button } from './ui/button';

interface VerifyHistoryProps {
  taskId: string;
  rows: VerifyRow[];
  selected: string;
  onSelect: (run: string) => void;
}

export function VerifyHistory({ taskId, rows, selected, onSelect }: VerifyHistoryProps) {
  const runs = verifyRuns(rows);
  const active = runs.find((run) => run.id === selected) ?? runs[0];

  if (!active) {
    return <div className="py-8 text-center text-xs text-muted-foreground">还没有验收记录。</div>;
  }

  return (
    <>
      <select aria-label="验收轮次" className="h-8 rounded-md border border-border bg-card px-2 text-xs"
        value={selected === active.id ? selected : ''} onChange={(event) => onSelect(event.target.value)}>
        <option value="">最新一轮 · 第 {runs[0].number} 轮</option>
        {runs.map((run) => <option key={run.id} value={run.id}>第 {run.number} 轮 · {run.steps[0].tier === 'full' ? '完整验收' : '快速验收'}</option>)}
      </select>
      <VerifyRun key={active.id} taskId={taskId} rows={active.steps} />
    </>
  );
}

function verifyStatus(status: string) {
  switch (status) {
    case 'running': return '进行中';
    case 'failed': return '失败';
    case 'timeout': return '超时';
    case 'passed': return '通过';
    case 'skipped': return '已跳过';
    case 'cancelled': return '已取消';
    default: return '状态未知';
  }
}

function VerifyRun({ taskId, rows }: { taskId: string; rows: VerifyRow[] }) {
  const request = useRef(new LatestReviewRequest());
  const [evidence, setEvidence] = useState<EvidenceEntry[]>([]);
  const [preview, setPreview] = useState<EvidencePreview | null>(null);
  const [previewName, setPreviewName] = useState('');
  const [evidenceKey, setEvidenceKey] = useState('');
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    const pending = request.current;
    return () => pending.invalidate();
  }, []);

  async function openEvidence(row: VerifyRow) {
    if (row.files.length === 0) return;
    const isCurrent = request.current.begin();
    setEvidence([]);
    setPreview(null);
    setEvidenceKey(`${row.run}:${row.step}`);
    setError('');
    setLoading(true);
    try {
      const entries = await api.evidenceIndex(taskId, row.run, row.step);
      if (isCurrent()) setEvidence(entries.filter((entry) => entry.run === row.run && entry.step === row.step));
    } catch (reason) {
      if (isCurrent()) setError(`无法读取证据列表：${String(reason)}`);
    } finally {
      if (isCurrent()) setLoading(false);
    }
  }

  async function loadEvidence(entry: EvidenceEntry) {
    if (evidenceKey !== `${entry.run}:${entry.step}`) return;
    const isCurrent = request.current.begin();
    setPreview(null);
    setError('');
    setPreviewName(entry.name);
    if (entry.size > EVIDENCE_BYTES_LIMIT) {
      setLoading(false);
      setPreview({ kind: 'unsupported', message: '证据超过 8 MiB，无法预览。' });
      return;
    }
    setLoading(true);
    try {
      const content = await api.evidence(taskId, entry.run, entry.step, entry.name);
      if (isCurrent()) setPreview(previewEvidence(content, entry.kind));
    } catch (reason) {
      if (isCurrent()) setError(`无法读取证据：${String(reason)}`);
    } finally {
      if (isCurrent()) setLoading(false);
    }
  }

  return (
    <div className="scrollbar-thin min-h-0 flex-1 overflow-auto">
      {rows.map((row) => (
        <div
          key={row.key}
          className="mb-2 rounded-[var(--radius-md)] border border-border bg-card p-2.5 text-xs"
        >
          <div className="flex items-center gap-1.5">
            {row.status === 'running' ? (
              <RefreshCw aria-hidden size={12} className="animate-spin text-info" />
            ) : row.status === 'failed' || row.status === 'timeout' ? (
              <XCircle aria-hidden size={12} className="text-danger" />
            ) : row.status === 'passed' ? (
              <CheckCircle2 aria-hidden size={12} className="text-success" />
            ) : (
              <Circle aria-hidden size={12} className="text-muted-foreground" />
            )}
            <span className="font-medium">{row.name}</span>
            <Badge variant="outline">{verifyStatus(row.status)}</Badge>
            <span className="ml-auto text-muted-foreground">
              {row.duration ? `${(row.duration / 1000).toFixed(1)}s` : ''}
            </span>
          </div>
          {row.log && (
            <pre className="scrollbar-thin mt-2 max-h-28 overflow-auto whitespace-pre-wrap font-mono text-[10.5px] text-muted-foreground">
              {row.log}
            </pre>
          )}
          {row.files.length > 0 && (
            <Button
              size="sm"
              variant="ghost"
              className="mt-1 h-6 px-1.5"
              onClick={() => openEvidence(row)}
            >
              查看 {row.files.length} 项证据
            </Button>
          )}
        </div>
      ))}
      {evidenceKey && (
        <div aria-label="验收证据" role="region" className="rounded-[var(--radius-md)] border border-border bg-subtle p-2.5">
          <div className="mb-1.5 text-xs font-medium">证据 · {rows.find((row) => row.key === evidenceKey)?.name}</div>
          <div className="flex flex-wrap gap-1">
            {evidence.map((entry) => (
              <button
                key={entry.name}
                type="button"
                onClick={() => loadEvidence(entry)}
                className="rounded border border-border bg-card px-1.5 py-0.5 font-mono text-[10px] hover:border-border-strong"
              >
                {entry.name}
              </button>
            ))}
          </div>
          {loading && <p role="status">正在读取证据…</p>}
          {error && <p role="alert" className="mt-1 text-danger">{error}</p>}
          {!loading && !error && evidence.length === 0 && <p>没有可显示的证据。</p>}
          {preview?.kind === 'unsupported' && <p role="status" className="mt-2 text-xs">{preview.message}</p>}
          {preview?.kind === 'image' && (
            <img
              src={preview.src}
              alt={previewName}
              className="mt-2 max-h-64 max-w-full object-contain"
              onError={() => setPreview((current) => current === preview
                ? { kind: 'unsupported', message: '图片无法解码。' }
                : current)}
            />
          )}
          {preview?.kind === 'text' && (
            <>
              <pre className="scrollbar-thin mt-2 max-h-48 overflow-auto whitespace-pre-wrap rounded bg-card p-2 font-mono text-[10.5px]">
                {preview.text || '文件为空。'}
              </pre>
              {preview.truncated && <p role="status" className="text-xs text-muted-foreground">文本过长，仅显示开头。</p>}
            </>
          )}
        </div>
      )}
    </div>
  );
}
