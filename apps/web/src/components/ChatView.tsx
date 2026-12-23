import { stateLabels } from '../lib/taskStateLabels';
import { approvalDetailMeta, approvalShortcut, approvalTarget, approvalTextChoice } from '../lib/approval';
import { useEffect, useRef, useState } from 'react';
import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  ChevronRight,
  Circle,
  CircleStop,
  GitBranch,
  Loader2,
  Moon,
  PanelRight,
  Send,
  Sun,
  XCircle,
} from 'lucide-react';
import type { Approval, MemorySave, Task, TranscriptRow, TranscriptState } from '../lib/types';
import { cn, shortPath } from '../lib/utils';
import { Badge } from './ui/badge';
import { Button } from './ui/button';
import { Textarea } from './ui/input';
import { SessionHandoffDialog } from './SessionHandoffDialog';
import { MemoryCandidateRow, SkillRow } from './ChatSkillMemory';
import type { HandoffPlacement } from '../lib/sessionHandoff';
import { verifyStatusLabel, verifyStatusTone } from '../lib/verify-status';

interface ChatViewProps {
  task: Task;
  transcript: TranscriptState;
  busy: boolean;
  reviewOpen: boolean;
  onStop: () => void;
  onArchive: () => void;
  onToggleReview: () => void;
  draft: {
    text: string;
    draftAvailable: boolean;
    undoHandoffAvailable: boolean;
    undoReviewAvailable: boolean;
    draftRevision: number;
    approvalReply: boolean;
    onChangeText: (text: string, approvalReply: boolean) => number;
    onUndoHandoff: () => void;
    onUndoReview: () => void;
    handoffAvailable: boolean;
    handoffTargets: Task[];
    readHandoffTarget: (id: string) => { revision: number; hasText: boolean } | null;
    onApplyHandoff: (placement: HandoffPlacement) => boolean;
    onSend: (text: string, mode: 'prompt' | 'steer' | 'queue') => void;
  };
  approval: {
    /** 当前审批 request 的决定已发出，审批卡锁定防重复决定（issue #90）。 */
    approvalLocked: boolean;
    /** 待审内容预览（只驻内存，按 request 绑定；issue #95）。 */
    approvalPreview?: { request: string; preview: string } | null;
    onApprovalText: (turn: string, request: string, text: string) => void;
    onDecide: (request: string, choice: string) => void;
  };
  lifecycle: {
    lifecycleAvailable: boolean;
    lifecycleError?: string;
    onRefreshLifecycle?: () => void;
    onSleep: () => void;
    onWake: () => void;
  };
  rows: {
    onSkillFeedback: (activation: number, useful: boolean) => Promise<boolean>;
    onReadMemory: (turnId: string, project: boolean) => Promise<string>;
    onResolveMemory: (turnId: string, save: MemorySave | null) => Promise<void>;
  };
}

function VerifyRow({ row }: { row: Extract<TranscriptRow, { kind: 'verify' }> }) {
  const tone = verifyStatusTone(row.status, row.exit);
  const failed = tone === 'danger';
  return (
    <div
      className={cn(
        'my-1.5 rounded-[var(--radius-md)] border px-3 py-2.5 text-xs',
        failed
          ? 'border-danger-border bg-danger-soft'
          : 'border-border bg-card',
      )}
    >
      <div className="flex items-center gap-2">
        {tone === 'running' ? (
          <Loader2 size={13} className="animate-spin text-info" />
        ) : tone === 'danger' ? (
          <XCircle size={13} className="text-danger" />
        ) : tone === 'success' ? (
          <CheckCircle2 size={13} className="text-success" />
        ) : (
          <Circle size={13} className="text-muted-foreground" />
        )}
        <span className="font-medium text-foreground">{row.name}</span>
        <Badge variant="outline">{verifyStatusLabel(row.status)}</Badge>
        <span className="text-muted-foreground">{row.tier}</span>
        {row.hook && <Badge variant="outline">hook</Badge>}
        {row.optional && <Badge variant="outline">可选</Badge>}
        <span className="ml-auto text-muted-foreground">
          {row.duration ? `${(row.duration / 1000).toFixed(1)}s` : ''}
          {row.exit !== null ? ` · exit ${row.exit}` : ''}
        </span>
      </div>
      {row.log && (
        <pre className="scrollbar-thin mt-2 max-h-40 overflow-auto whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed text-muted-foreground">
          {row.log}
        </pre>
      )}
      {row.files.length > 0 && (
        <div className="mt-2 flex flex-wrap gap-1">
          {row.files.map((file) => (
            <span key={file} className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px]">
              {file}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

function ApprovalCard({
  approval,
  disabled,
  onDecide,
}: {
  approval: Approval;
  disabled: boolean;
  onDecide: (request: string, choice: string) => void;
}) {
  const handleKey = (event: React.KeyboardEvent) => {
    if (disabled) return;
    const choice = approvalShortcut(event);
    if (!choice) return;
    event.preventDefault();
    onDecide(approval.request, choice);
  };
  return (
    <div
      role="group"
      aria-label="需要你的批准"
      tabIndex={0}
      onKeyDown={handleKey}
      className="my-2 rounded-[var(--radius-md)] border border-amber-border bg-amber-soft p-3.5 outline-none focus:ring-2 focus:ring-[#c98a1b]/25"
    >
      <div className="flex items-center gap-2 text-xs font-medium text-accent-foreground">
        <AlertTriangle size={14} strokeWidth={1.8} />
        需要你的批准
        <span className="ml-auto min-w-0 break-all font-mono text-xs text-foreground">
          {approval.rule}
        </span>
      </div>
      <div className="mt-2 whitespace-pre-wrap break-all font-mono text-xs text-foreground">{approvalTarget(approval.target)}</div>
      <div className="mt-1 break-words text-xs leading-relaxed text-foreground">{approval.reason}</div>
      {approval.detail?.preview !== undefined && (
        <pre className="scrollbar-thin mt-2 max-h-48 overflow-auto whitespace-pre-wrap break-words rounded bg-background/60 px-2.5 py-2 font-mono text-[11px] leading-relaxed text-foreground">
          {approval.detail.preview || '（空内容）'}
        </pre>
      )}
      {approvalDetailMeta(approval.detail, approval.session) && (
        <div className="mt-1.5 text-[11px] text-muted-foreground">
          {approvalDetailMeta(approval.detail, approval.session)}
        </div>
      )}
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <Button size="sm" disabled={disabled} onClick={() => onDecide(approval.request, 'allow_once')}>
          允许一次
        </Button>
        {approval.session && (
          <Button
            size="sm"
            variant="secondary"
            disabled={disabled}
            onClick={() => onDecide(approval.request, 'allow_session')}
          >
            本次会话允许
          </Button>
        )}
        <Button
          size="sm"
          variant="secondary"
          className="text-danger"
          disabled={disabled}
          onClick={() => onDecide(approval.request, 'deny')}
        >
          拒绝
        </Button>
        <span className="ml-auto text-[10px] text-muted-foreground">卡片聚焦时：Enter 允许 · Esc 拒绝</span>
      </div>
    </div>
  );
}

function RowView({ row }: { row: TranscriptRow }) {
  switch (row.kind) {
    case 'user':
      return (
        <div className="flex justify-end">
          <div className="max-w-[82%] whitespace-pre-wrap break-words rounded-[var(--radius-md)] bg-[#efebe2] px-3.5 py-2.5 text-[13px] leading-relaxed text-foreground">
            {row.text}
          </div>
        </div>
      );
    case 'agent':
      return (
        <div className="max-w-[90%] whitespace-pre-wrap break-words text-[13px] leading-[1.75] text-foreground">
          {row.text}
        </div>
      );
    case 'system':
      return (
        <div className="break-words border-l-2 border-border pl-3 text-xs leading-relaxed text-muted-foreground">
          {row.text}
        </div>
      );
    case 'pending':
      return (
        <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
          <Loader2 size={12} className="animate-spin" />
          {row.label}
        </div>
      );
    case 'tool':
      return (
        <details className="group text-xs text-muted-foreground">
          <summary className="inline-flex cursor-pointer list-none items-center gap-1.5 py-0.5 transition-colors hover:text-foreground">
            <ChevronRight
              size={12}
              strokeWidth={1.5}
              className="transition-transform group-open:rotate-90"
            />
            <span>{row.label}</span>
            <span className="text-muted-foreground/70">· {row.status}</span>
          </summary>
          <div className="ml-1.5 mt-1 border-l border-border pl-3 font-mono text-[11px]">
            调用编号 {row.call}
          </div>
        </details>
      );
    case 'verify':
      return <VerifyRow row={row} />;
    case 'skill':
    case 'memory':
      return null;
  }
}

export function ChatView({
  task, transcript, busy, reviewOpen, onStop, onArchive, onToggleReview,
  draft: {
    text,
    draftAvailable,
    undoHandoffAvailable,
    undoReviewAvailable,
    draftRevision,
    approvalReply,
    onChangeText,
    onUndoHandoff,
    onUndoReview,
    handoffAvailable,
    handoffTargets,
    readHandoffTarget,
    onApplyHandoff,
    onSend,
  },
  approval: {
    approvalLocked,
    approvalPreview,
    onApprovalText,
    onDecide,
  },
  lifecycle: {
    lifecycleAvailable,
    lifecycleError,
    onRefreshLifecycle,
    onSleep,
    onWake,
  },
  rows: {
    onSkillFeedback,
    onReadMemory,
    onResolveMemory,
  },
}: ChatViewProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const stickRef = useRef(true);
  // A request object survives incremental events, not replacement or task navigation.
  const [binding, setBinding] = useState<{ card: Approval; revision: number; text: string } | null>(null);
  const pending = transcript.approval;
  const card = task.engine === 'vela-builtin' && transcript.task === task.id && pending?.task === task.id
    && pending.turnId && pending.callId && pending.request ? pending : null;
  const choice = card || approvalReply ? approvalTextChoice(text) : null;
  const bound = card && binding?.card === card && binding.revision === draftRevision && binding.text === text;
  const approvalError = !bound ? '审批已失效'
    : choice === 'allow_session' && !card?.session ? '此操作不允许会话授权' : null;
  const meta = stateLabels[task.state] ?? { label: task.state, variant: 'outline' as const };
  const running = task.state === 'WORKING' || task.state === 'VERIFYING'
    || (task.state === 'NEEDS_YOU' && transcript.task === task.id && !!transcript.approval);
  // Built-in /skill: commands must enter the queue; they never steer the active turn.
  const skillCommand = task.engine === 'vela-builtin' && text.trim().startsWith('/skill:');
  const steerAllowed = task.accepting_prompts && !skillCommand;

  useEffect(() => {
    const element = scrollRef.current;
    if (element && stickRef.current) {
      element.scrollTop = element.scrollHeight;
    }
  }, [transcript.rows.length, transcript.cursor]);

  const submit = (mode?: 'prompt' | 'steer' | 'queue') => {
    const value = text.trim();
    if (!value || busy || !draftAvailable) return;
    if (choice) {
      if (!approvalError && card?.turnId) onApprovalText(card.turnId, card.request, text);
      return;
    }
    const fallback: 'prompt' | 'steer' | 'queue' = running
      ? (steerAllowed ? 'steer' : 'queue')
      : 'prompt';
    const resolved = running && skillCommand ? 'queue' : (mode ?? fallback);
    stickRef.current = true;
    onSend(value, resolved);
  };

  return (
    <section className="flex min-h-0 min-w-0 flex-1 flex-col">
      <header className="flex h-14 shrink-0 items-center gap-3 border-b border-border bg-background px-4">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <h1 className="truncate text-[14px] font-semibold tracking-tight">{task.title}</h1>
            <Badge variant={meta.variant}>{meta.label}</Badge>
          </div>
          <div className="mt-0.5 flex items-center gap-2 text-[11px] text-muted-foreground">
            <span className="inline-flex items-center gap-1">
              <GitBranch size={11} strokeWidth={1.5} />
              {task.branch || 'local'}
            </span>
            <span className="truncate">{shortPath(task.path, 56)}</span>
          </div>
        </div>
        <div className="flex items-center gap-1">
          <SessionHandoffDialog source={task} targets={handoffTargets} disabled={busy || !handoffAvailable}
            readTarget={readHandoffTarget} onApply={onApplyHandoff} />
          {task.state === 'SLEEPING_DONE' && task.slot === null && (
            <Button variant="ghost" size="sm" disabled={!lifecycleAvailable} onClick={onWake} title="唤醒任务">
              <Sun size={14} strokeWidth={1.5} />
              唤醒
            </Button>
          )}
          {task.state !== 'SLEEPING_DONE' && task.slot !== null && !running && (
            <Button variant="ghost" size="sm" disabled={!lifecycleAvailable} onClick={onSleep} title="休眠任务">
              <Moon size={14} strokeWidth={1.5} />
              休眠
            </Button>
          )}
          <Button
            variant="ghost"
            size="sm"
            disabled={busy}
            onClick={() => {
              if (window.confirm('归档这个任务？')) onArchive();
            }}
            title="归档任务"
          >
            <Archive size={14} strokeWidth={1.5} />
          </Button>
          <Button
            variant={reviewOpen ? 'soft' : 'ghost'}
            size="sm"
            onClick={onToggleReview}
            title="审查面板"
            aria-expanded={reviewOpen}
          >
            <PanelRight size={14} strokeWidth={1.5} />
            审查
          </Button>
        </div>
      </header>
      {lifecycleError && (
        <div className="flex shrink-0 items-center gap-2 border-b border-danger-border bg-danger-soft px-4 py-2 text-xs text-danger">
          <p role="alert" className="min-w-0 flex-1 break-words">{lifecycleError}</p>
          {onRefreshLifecycle && <Button size="sm" variant="ghost" disabled={busy} onClick={onRefreshLifecycle}>重新读取任务</Button>}
        </div>
      )}

      <div
        ref={scrollRef}
        onScroll={(event) => {
          const element = event.currentTarget;
          stickRef.current = element.scrollHeight - element.scrollTop - element.clientHeight < 80;
        }}
        className="scrollbar-thin min-h-0 flex-1 overflow-y-auto"
      >
        <div className="mx-auto flex w-full max-w-[820px] flex-col gap-3.5 px-5 py-5">
          {transcript.rows.length === 0 && (
            <div className="py-16 text-center text-sm text-muted-foreground">
              发一条消息开始这个会话。
            </div>
          )}
          {transcript.rows.map((row, index) => {
            if (row.kind === 'skill') {
              return (
                <SkillRow
                  key={`skill-${row.activation}`}
                  row={row}
                  onFeedback={onSkillFeedback}
                />
              );
            }
            if (row.kind === 'memory') {
              return task.engine === 'vela-builtin' ? (
                <MemoryCandidateRow
                  key={`memory-${row.turnId}`}
                  row={row}
                  onRead={onReadMemory}
                  onResolve={onResolveMemory}
                />
              ) : null;
            }
            return <RowView key={index} row={row} />;
          })}
          {transcript.approval && (
            <ApprovalCard
              approval={approvalPreview?.request === transcript.approval.request
                ? { ...transcript.approval, detail: { ...transcript.approval.detail, preview: approvalPreview.preview } }
                : transcript.approval}
              disabled={busy || approvalLocked}
              onDecide={onDecide}
            />
          )}
        </div>
      </div>

      <div className="shrink-0 border-t border-border bg-background px-4 py-3">
        <div className="mx-auto w-full max-w-[820px]">
          {undoReviewAvailable && (
            <div className="mb-1 flex items-center justify-between gap-2 text-xs text-muted-foreground">
              <span role="status">已加入审查反馈，尚未发送。</span>
              <Button type="button" variant="ghost" size="sm" disabled={busy || !draftAvailable} onClick={onUndoReview}>撤销审查附加</Button>
            </div>
          )}
          {undoHandoffAvailable && (
            <div className="mb-1 flex items-center justify-between gap-2 text-xs text-muted-foreground">
              <span role="status">已加入交接草稿，尚未发送。</span>
              <Button type="button" variant="ghost" size="sm" disabled={busy || !draftAvailable} onClick={onUndoHandoff}>撤销交接</Button>
            </div>
          )}
          <div className="rounded-[var(--radius-lg)] border border-border-strong bg-card p-2 shadow-[0_2px_10px_rgba(40,35,25,0.04)] focus-within:border-[#c9a25f]">
            <Textarea
              value={text}
              aria-label="消息草稿"
              readOnly={busy || !draftAvailable}
              onChange={(event) => {
                const next = event.currentTarget.value;
                const reply = card && approvalTextChoice(next);
                const revision = onChangeText(next, !!reply);
                setBinding(card && reply ? { card, revision, text: next } : null);
              }}
              onKeyDown={(event) => {
                if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing && event.keyCode !== 229) {
                  event.preventDefault();
                  if (!event.repeat) submit();
                }
              }}
              placeholder={
                running
                  ? skillCommand
                    ? '排队，Enter 发送，Shift+Enter 换行'
                    : '插话或排队，Enter 发送，Shift+Enter 换行'
                  : '输入消息，Enter 发送'
              }
              className="min-h-[64px] border-0 bg-transparent px-2 py-1.5 focus:ring-0"
            />
            <div className="flex items-center gap-1.5 px-1 pb-0.5 pt-1">
              {choice ? (
                approvalError ? (
                  <span role="alert" className="text-xs text-danger">{approvalError}</span>
                ) : (
                  <Button size="sm" disabled={busy || !draftAvailable} onClick={() => submit()}>
                    {text.trim()}
                  </Button>
                )
              ) : running ? (
                <>
                  {steerAllowed && (
                    <Button
                      size="sm"
                      onClick={() => submit('steer')}
                      disabled={!text.trim() || busy || !draftAvailable}
                    >
                      <Send size={13} strokeWidth={1.6} />
                      插话
                    </Button>
                  )}
                  <Button
                    size="sm"
                    variant={steerAllowed ? 'secondary' : 'default'}
                    onClick={() => submit('queue')}
                    disabled={!text.trim() || busy || !draftAvailable}
                  >
                    排队
                  </Button>
                </>
              ) : (
                <>
                  <span className="text-[11px] text-muted-foreground">
                    {task.engine === 'vela-builtin' ? 'Vela 自研内核' : task.engine}
                  </span>
                  <Button
                    size="sm"
                    className="ml-auto"
                    onClick={() => submit('prompt')}
                    disabled={!text.trim() || busy || !draftAvailable}
                  >
                    <Send size={13} strokeWidth={1.6} />
                    发送
                  </Button>
                </>
              )}
              {running && (
                <Button size="sm" variant="secondary" className="ml-auto text-danger" disabled={busy} onClick={onStop}>
                  <CircleStop size={13} strokeWidth={1.6} />
                  停止
                </Button>
              )}
            </div>
          </div>
        </div>
      </div>
    </section>
  );
}
