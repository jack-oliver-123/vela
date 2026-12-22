import { useEffect, useRef, useState } from 'react';
import { ChevronRight, Sparkles } from 'lucide-react';
import type { MemorySave, TranscriptRow } from '../lib/types';
import { Button } from './ui/button';
import { Textarea } from './ui/input';

type SkillRowData = Extract<TranscriptRow, { kind: 'skill' }>;
type MemoryRowData = Extract<TranscriptRow, { kind: 'memory' }>;

export function SkillRow({
  row,
  onFeedback,
}: {
  row: SkillRowData;
  onFeedback: (activation: number, useful: boolean) => Promise<boolean>;
}) {
  const [pending, setPending] = useState<'useful' | 'useless' | null>(null);
  const [local, setLocal] = useState<'useful' | 'useless' | null>(null);
  const [error, setError] = useState('');
  const inFlight = useRef(false);
  const feedback = row.feedback ?? local;
  const trigger = row.trigger === 'explicit' ? '显式触发' : '隐式触发';

  const submit = async (useful: boolean) => {
    if (feedback || inFlight.current) return;
    inFlight.current = true;
    setPending(useful ? 'useful' : 'useless');
    setError('');
    try {
      const saved = await onFeedback(row.activation, useful);
      if (saved) setLocal(useful ? 'useful' : 'useless');
      else setError('反馈未保存');
    } catch (cause) {
      setError(`反馈未保存：${String(cause)}`);
    } finally {
      inFlight.current = false;
      setPending(null);
    }
  };

  return (
    <div
      className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground"
      data-testid="skill-row"
      data-skill-name={row.name}
      data-activation={row.activation}
      data-trigger={row.trigger}
    >
      <span className="inline-flex min-w-0 flex-wrap items-center gap-1">
        <Sparkles size={12} strokeWidth={1.5} />
        <span className="break-all">
          技能 <span className="font-medium text-foreground">{row.name}</span> · {trigger}
          {feedback && ` · ${feedback === 'useful' ? '已标记有用' : '已标记没用'}`}
        </span>
      </span>
      {!feedback && (
        <span className="inline-flex items-center gap-0.5">
          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="h-6 px-1.5 text-xs"
            disabled={pending !== null}
            onClick={() => void submit(true)}
          >
            有用
          </Button>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="h-6 px-1.5 text-xs"
            disabled={pending !== null}
            onClick={() => void submit(false)}
          >
            没用
          </Button>
        </span>
      )}
      {error && (
        <span role="alert" className="break-words text-danger">
          {error}
        </span>
      )}
    </div>
  );
}

export function MemoryCandidateRow({
  row,
  onRead,
  onResolve,
}: {
  row: MemoryRowData;
  onRead: (turnId: string, project: boolean) => Promise<string>;
  onResolve: (turnId: string, save: MemorySave | null) => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState(row.text ?? '');
  const [touched, setTouched] = useState(false);
  const [project, setProject] = useState(true);
  const [expected, setExpected] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [resolved, setResolved] = useState<'saved' | 'ignored' | null>(null);
  const [error, setError] = useState('');
  const [reloadTick, setReloadTick] = useState(0);
  const inFlight = useRef(false);
  const onReadRef = useRef(onRead);
  const onResolveRef = useRef(onResolve);
  onReadRef.current = onRead;
  onResolveRef.current = onResolve;

  useEffect(() => {
    if (!touched && row.text !== null) setDraft(row.text);
  }, [row.text, touched]);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    setExpected(null);
    setLoading(true);
    setError('');
    onReadRef
      .current(row.turnId, project)
      .then((text) => {
        if (!cancelled) setExpected(text);
      })
      .catch((cause) => {
        if (!cancelled) setError(String(cause));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open, project, row.turnId, reloadTick]);

  const save = async () => {
    if (
      inFlight.current || saving || resolved !== null || expected === null || loading ||
      !draft.trim()
    ) {
      return;
    }
    inFlight.current = true;
    setSaving(true);
    setError('');
    try {
      await onResolveRef.current(row.turnId, {
        project,
        expected,
        text: draft.trim(),
      });
      setResolved('saved');
    } catch (cause) {
      inFlight.current = false;
      setSaving(false);
      setError(String(cause));
    }
  };

  const ignore = async () => {
    if (inFlight.current || saving || resolved !== null) return;
    inFlight.current = true;
    setSaving(true);
    setError('');
    try {
      await onResolveRef.current(row.turnId, null);
      setResolved('ignored');
    } catch (cause) {
      inFlight.current = false;
      setSaving(false);
      setError(String(cause));
    }
  };

  return (
    <details
      className="group text-xs text-muted-foreground"
      data-testid="memory-candidate"
      data-turn={row.turnId}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary className="inline-flex cursor-pointer list-none items-center gap-1.5 py-0.5 transition-colors hover:text-foreground">
        <ChevronRight
          size={12}
          strokeWidth={1.5}
          className="transition-transform group-open:rotate-90"
        />
        <span>建议记住</span>
      </summary>
      <div className="ml-1.5 mt-1 border-l border-border pl-3">
        {resolved ? (
          <p role="status" className="py-1 text-xs text-muted-foreground">
            {resolved === 'saved' ? '已保存' : '已忽略'}
          </p>
        ) : row.text === null ? (
          <p role="status" className="py-1 text-xs text-muted-foreground">
            正在读取建议…
          </p>
        ) : (
          <div className="space-y-2">
            <Textarea
              aria-label="记忆建议"
              value={draft}
              disabled={saving}
              onChange={(event) => {
                setTouched(true);
                setDraft(event.currentTarget.value);
              }}
              className="min-h-[72px] px-2.5 py-2 text-[13px]"
            />
            <div className="flex flex-wrap items-center gap-2">
              <div role="group" aria-label="记忆层" className="inline-flex items-center gap-0.5">
                <Button
                  type="button"
                  size="sm"
                  variant={project ? 'soft' : 'ghost'}
                  aria-pressed={project}
                  disabled={saving}
                  onClick={() => setProject(true)}
                >
                  项目
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant={!project ? 'soft' : 'ghost'}
                  aria-pressed={!project}
                  disabled={saving}
                  onClick={() => setProject(false)}
                >
                  个人
                </Button>
              </div>
              <Button
                type="button"
                size="sm"
                disabled={saving || loading || expected === null || !draft.trim()}
                onClick={() => void save()}
              >
                保存
              </Button>
              <Button
                type="button"
                size="sm"
                variant="secondary"
                disabled={saving}
                onClick={() => void ignore()}
              >
                忽略
              </Button>
              {loading && (
                <span role="status" className="text-[11px] text-muted-foreground">
                  正在读取记忆…
                </span>
              )}
            </div>
            {error && (
              <div className="flex flex-wrap items-center gap-2">
                <span role="alert" className="min-w-0 break-words text-xs text-danger">
                  {error}
                </span>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  disabled={saving || loading}
                  onClick={() => setReloadTick((value) => value + 1)}
                >
                  重新读取
                </Button>
              </div>
            )}
          </div>
        )}
      </div>
    </details>
  );
}
