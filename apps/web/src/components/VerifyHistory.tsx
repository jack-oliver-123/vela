import { useEffect, useRef, useState } from 'react';
import { Check, Circle, Loader2, XCircle } from 'lucide-react';
import { EVIDENCE_BYTES_LIMIT, previewEvidence, type EvidencePreview } from '../lib/evidence-preview';
import { api } from '../lib/api';
import { LatestReviewRequest } from '../lib/review-diff';
import type { EvidenceEntry } from '../lib/types';
import { verifyRuns, type VerifyRow } from '../lib/verify-history';
import { verifyStatusLabel, verifyStatusTone } from '../lib/verify-status';
import { cn } from '../lib/utils';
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
    return (
      <div className="py-16 text-center text-[13px] text-faint">
        暂无验收记录
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {runs.length > 1 && (
        <div className="flex shrink-0 flex-wrap items-center gap-1 px-4 pt-2 pb-1">
          {runs.map((run) => {
            const isSelected = run.id === active.id;
            return (
              <button
                key={run.id}
                type="button"
                onClick={() => onSelect(run.id === runs[0].id ? '' : run.id)}
                className={cn(
                  'h-6 rounded-full px-2.5 text-[11px] font-medium tabular-nums transition-colors duration-150',
                  isSelected
                    ? 'bg-active text-foreground'
                    : 'text-faint hover:bg-muted/60 hover:text-foreground',
                )}
              >
                #{run.number} · {run.steps[0].tier === 'full' ? '完整' : '快速'}
              </button>
            );
          })}
        </div>
      )}
      <VerifyRun key={active.id} taskId={taskId} rows={active.steps} />
    </div>
  );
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
    <div className="scrollbar-thin min-h-0 flex-1 overflow-auto px-4 pt-2 pb-16">
      {rows.map((row) => {
        const tone = verifyStatusTone(row.status, row.exit);
        const failed = tone === 'danger';
        return (
          <details key={row.key} open={failed || row.files.length > 0} className="group border-b border-border last:border-b-0">
            <summary className="flex cursor-pointer list-none items-center justify-between gap-3 py-3 text-[13px] transition-colors duration-150 hover:text-foreground">
              <span className="flex min-w-0 items-center gap-2.5">
                {tone === 'running' ? (
                  <Loader2 aria-hidden size={13} className="shrink-0 animate-spin text-info" />
                ) : tone === 'danger' ? (
                  <XCircle aria-hidden size={13} className="shrink-0 text-danger" />
                ) : tone === 'success' ? (
                  <Check aria-hidden size={13} className="shrink-0 text-success" />
                ) : (
                  <Circle aria-hidden size={13} className="shrink-0 text-muted-foreground" />
                )}
                <span className={cn('truncate font-mono text-[12.5px]', failed ? 'text-danger' : 'text-foreground')}>
                  {row.name}
                </span>
              </span>
              <span className="shrink-0 text-[12px] text-faint tabular-nums">
                {tone === 'success' && row.duration
                  ? `${(row.duration / 1000).toFixed(1)}s`
                  : row.duration
                    ? `${verifyStatusLabel(row.status)} · ${(row.duration / 1000).toFixed(1)}s`
                    : verifyStatusLabel(row.status)}
              </span>
            </summary>

            <div className="mb-3 ml-5 border-l border-border pl-3">
              {row.log && (
                <pre className="scrollbar-thin max-h-40 overflow-auto whitespace-pre-wrap font-mono text-[11.5px] leading-[1.6] text-muted-foreground">
                  {row.log}
                </pre>
              )}
              {row.files.length > 0 && (
                <Button
                  size="sm"
                  variant="ghost"
                  className="mt-1.5 h-6 px-1.5 text-[12px]"
                  onClick={() => openEvidence(row)}
                >
                  查看 {row.files.length} 项证据
                </Button>
              )}
            </div>
          </details>
        );
      })}

      {evidenceKey && (
        <div
          aria-label="验收证据"
          role="region"
          className="mt-3 rounded-[var(--radius-md)] border border-border bg-muted/40 p-3"
        >
          <div className="mb-2 text-[12px] font-medium text-foreground">
            {rows.find((row) => row.key === evidenceKey)?.name}
          </div>
          <div className="flex flex-wrap gap-1.5">
            {evidence.map((entry) => (
              <button
                key={entry.name}
                type="button"
                onClick={() => loadEvidence(entry)}
                className="rounded-[var(--radius-xs)] border border-border bg-card px-2 py-0.5 font-mono text-[11px] text-foreground transition-colors duration-150 hover:border-border-strong"
              >
                {entry.name}
              </button>
            ))}
          </div>
          {loading && <p role="status" className="mt-2 text-xs text-muted-foreground">正在读取证据…</p>}
          {error && <p role="alert" className="mt-2 text-xs text-danger">{error}</p>}
          {!loading && !error && evidence.length === 0 && (
            <p className="mt-2 text-xs text-muted-foreground">没有可显示的证据。</p>
          )}
          {preview?.kind === 'unsupported' && (
            <p role="status" className="mt-2 text-xs text-muted-foreground">{preview.message}</p>
          )}
          {preview?.kind === 'image' && (
            <img
              src={preview.src}
              alt={previewName}
              className="mt-2 max-h-64 max-w-full rounded-[var(--radius-sm)] object-contain"
              onError={() =>
                setPreview((current) =>
                  current === preview ? { kind: 'unsupported', message: '图片无法解码。' } : current,
                )
              }
            />
          )}
          {preview?.kind === 'text' && (
            <>
              <pre className="scrollbar-thin mt-2 max-h-48 overflow-auto whitespace-pre-wrap rounded-[var(--radius-sm)] bg-card p-2.5 font-mono text-[11px]">
                {preview.text || '文件为空。'}
              </pre>
              {preview.truncated && (
                <p role="status" className="mt-1 text-xs text-muted-foreground">文本过长，仅显示开头。</p>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );
}
