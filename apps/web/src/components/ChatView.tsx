import {
  approvalAllowBlocked,
  approvalCardKey,
  approvalDetailMeta,
  approvalDraftBound,
  approvalDraftCardChanged,
  approvalPreviewState,
  approvalShortcut,
  approvalTarget,
  approvalTextChoice,
  editApprovalDraftBinding,
  type ApprovalDraftBinding,
  type ApprovalPreviewFetch,
  type ApprovalPreviewState,
} from '../lib/approval';
import { memo, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { TaskStream } from '../app/taskStream';
import {
  Archive,
  ArrowUp,
  CheckCircle2,
  ChevronRight,
  Circle,
  Loader2,
  Moon,
  Sun,
  XCircle,
} from 'lucide-react';
import type { Approval, MemorySave, Task, TranscriptRow } from '../lib/types';
import { cn } from '../lib/utils';
import { Button } from './ui/button';
import { IconTooltip } from './ui/tooltip';
import { SessionHandoffDialog } from './SessionHandoffDialog';
import { ModelPicker } from './ModelPicker';
import { MemoryCandidateRow, SkillRow } from './ChatSkillMemory';
import type { HandoffPlacement, SessionDraft } from '../lib/sessionHandoff';
import { verifyStatusLabel, verifyStatusTone } from '../lib/verify-status';
import {
  TRANSCRIPT_RENDER_WINDOW,
  chatTaskView,
  transcriptRowKey,
  visibleTranscriptRows,
} from '../lib/taskProjection';

interface ChatViewProps {
  task: Task;
  stream: TaskStream;
  approvals: Approval[] | null;
  busy: boolean;
  reviewOpen: boolean;
  onStop: () => void;
  onArchive: () => void;
  onToggleReview: () => void;
  draft: {
    subscribe: (listener: () => void) => () => void;
    read: () => SessionDraft;
    draftAvailable: boolean;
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
    /** 决定已发出的审批 request 集合，对应卡锁定防重复决定（issue #90/#156）。 */
    lockedApprovals: ReadonlySet<string>;
    /** 待审内容预览（只驻内存，按 request 绑定；issue #95）。 */
    approvalPreview?: { request: string; preview: string } | null;
    /** 预览取数状态：未就绪时禁止盲批允许（issue #227）。 */
    approvalPreviewFetch: ApprovalPreviewFetch;
    onRetryApprovalPreview: () => void;
    onApprovalText: (turn: string, request: string, text: string, revision: number) => void;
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

const VerifyInlineRow = memo(function VerifyInlineRow({
  row,
}: {
  row: Extract<TranscriptRow, { kind: 'verify' }>;
}) {
  const tone = verifyStatusTone(row.status, row.exit);
  const failed = tone === 'danger';
  return (
    <details className="group text-[12px] text-faint">
      <summary className="inline-flex cursor-pointer list-none items-center gap-1.5 py-0.5 transition-colors duration-150 ease-[var(--ease-out)] hover:text-muted-foreground">
        {tone === 'running' ? (
          <Loader2 size={12} className="animate-spin text-info" />
        ) : tone === 'danger' ? (
          <XCircle size={12} className="text-danger" />
        ) : tone === 'success' ? (
          <CheckCircle2 size={12} className="text-success" />
        ) : (
          <Circle size={12} className="text-muted-foreground" />
        )}
        <span className={cn('font-mono text-[12px]', failed ? 'text-danger' : 'text-muted-foreground')}>
          {row.name}
        </span>
        <span className="tabular-nums">
          · {verifyStatusLabel(row.status)}
          {row.duration ? ` · ${(row.duration / 1000).toFixed(1)}s` : ''}
          {row.exit !== null && row.exit !== 0 ? ` · exit ${row.exit}` : ''}
        </span>
      </summary>
      {(row.log || row.files.length > 0) && (
        <div className="mt-1 ml-1.5 border-l border-border pl-3">
          {row.log && (
            <pre className="scrollbar-thin max-h-40 overflow-auto whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed text-muted-foreground">
              {row.log}
            </pre>
          )}
          {row.files.length > 0 && (
            <div className="mt-1.5 flex flex-wrap gap-1">
              {row.files.map((file) => (
                <span key={file} className="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                  {file}
                </span>
              ))}
            </div>
          )}
        </div>
      )}
    </details>
  );
});

function ApprovalCard({
  approval,
  disabled,
  previewState,
  onRetryPreview,
  onDecide,
}: {
  approval: Approval;
  disabled: boolean;
  previewState: ApprovalPreviewState;
  onRetryPreview: () => void;
  onDecide: (request: string, choice: string) => void;
}) {
  // 预览未就绪时允许类决定不可用（按钮与 Enter 快捷键同口径），拒绝保留（issue #227）。
  const allowBlocked = approvalAllowBlocked(previewState);
  const handleKey = (event: React.KeyboardEvent) => {
    if (disabled) return;
    const choice = approvalShortcut(event);
    if (!choice) return;
    event.preventDefault();
    if (choice !== 'deny' && allowBlocked) return;
    onDecide(approval.request, choice);
  };
  return (
    <div
      role="group"
      aria-label="需要你的批准"
      tabIndex={0}
      onKeyDown={handleKey}
      className="glass-approval my-1.5 flex flex-col gap-2.5 p-4 outline-none focus-visible:ring-2 focus-visible:ring-amber/35"
    >
      <div className="flex items-center justify-between gap-2.5">
        <div className="flex items-center gap-2 text-[15px] font-semibold tracking-[-0.01em] text-foreground">
          <span className="status-dot bg-amber" aria-hidden="true" />
          <span>需要你的批准</span>
        </div>
        <span className="rounded-[var(--radius-xs)] bg-amber/12 px-1.5 py-0.5 font-mono text-[11px] font-medium text-[var(--color-amber-ink)]">
          {approval.rule}
        </span>
      </div>

      <div className="overflow-x-auto rounded-[var(--radius-sm)] border border-amber-border/70 bg-card/65 px-2.5 py-2 font-mono text-[12.5px] whitespace-pre-wrap break-all text-foreground dark:bg-card/55">
        {approvalTarget(approval.target)}
      </div>

      {approval.reason && (
        <div className="break-words text-[12.5px] leading-relaxed text-muted-foreground">
          {approval.reason}
        </div>
      )}

      {approval.detail?.preview !== undefined && (
        <pre className="scrollbar-thin max-h-48 overflow-auto whitespace-pre-wrap break-words rounded-[var(--radius-sm)] bg-card/60 px-2.5 py-2 font-mono text-[11px] leading-relaxed text-foreground">
          {approval.detail.preview || '（空内容）'}
        </pre>
      )}

      {previewState === 'loading' && (
        <div role="status" className="flex items-center gap-1.5 text-[12px] text-muted-foreground">
          <Loader2 size={12} className="animate-spin" aria-hidden="true" />
          <span>正在加载内容预览，加载好之前不能允许。</span>
        </div>
      )}

      {previewState === 'unavailable' && (
        <div role="status" className="flex flex-wrap items-center gap-2 text-[12px] text-danger">
          <span>内容预览没取到，暂时不能允许。可以重试，或先拒绝。</span>
          <Button size="sm" variant="secondary" disabled={disabled} onClick={onRetryPreview} className="h-7 px-2.5">
            重试加载预览
          </Button>
        </div>
      )}

      {approvalDetailMeta(approval.detail, approval.session) && (
        <div className="text-[11px] text-muted-foreground">
          {approvalDetailMeta(approval.detail, approval.session)}
        </div>
      )}

      <div className="flex flex-wrap items-center justify-end gap-2 pt-0.5">
        <Button
          size="sm"
          variant="secondary"
          disabled={disabled}
          onClick={() => onDecide(approval.request, 'deny')}
          className="h-8 px-3"
        >
          拒绝
        </Button>
        {approval.session && (
          <Button
            size="sm"
            variant="secondary"
            disabled={disabled || allowBlocked}
            onClick={() => onDecide(approval.request, 'allow_session')}
            className="h-8 px-3"
          >
            本次会话允许
          </Button>
        )}
        <Button
          size="sm"
          disabled={disabled || allowBlocked}
          onClick={() => onDecide(approval.request, 'allow_once')}
          className="h-8 px-3.5"
        >
          允许一次
        </Button>
      </div>
    </div>
  );
}

const RowView = memo(function RowView({ row }: { row: TranscriptRow }) {
  switch (row.kind) {
    case 'user':
      return (
        <div className="flex justify-end">
          <div className="max-w-[82%] whitespace-pre-wrap break-words rounded-[18px] bg-muted px-4 py-2.5 text-[14px] leading-[1.6] text-foreground">
            {row.text}
          </div>
        </div>
      );
    case 'agent':
      return (
        <div className="whitespace-pre-wrap break-words text-[14px] leading-[1.65] text-foreground">
          {row.text}
        </div>
      );
    case 'thinking':
      return (
        <details className="group text-[12px] text-faint">
          <summary className="inline-flex cursor-pointer list-none items-center gap-1.5 py-0.5 leading-[1.4] transition-colors duration-150 ease-[var(--ease-out)] hover:text-muted-foreground">
            <ChevronRight
              size={12}
              strokeWidth={1.5}
              className="transition-transform duration-180 ease-[var(--ease-out)] group-open:rotate-90"
            />
            <span>思考过程</span>
          </summary>
          <div className="mt-1 ml-1.5 border-l border-border pl-3 whitespace-pre-wrap break-words text-[12px] leading-[1.6] text-muted-foreground">
            {row.text}
          </div>
        </details>
      );
    case 'system':
      return (
        <div className="break-words border-l border-border pl-3 text-[12px] leading-relaxed text-faint">
          {row.text}
        </div>
      );
    case 'pending':
      return (
        <div className="flex items-center gap-1.5 text-[12px] text-faint">
          <Loader2 size={12} className="animate-spin" />
          <span>{row.label}</span>
        </div>
      );
    case 'tool':
      return (
        <details className="group text-[12px] text-faint">
          <summary className="inline-flex cursor-pointer list-none items-center gap-1.5 py-0.5 leading-[1.4] transition-colors duration-150 ease-[var(--ease-out)] hover:text-muted-foreground">
            <ChevronRight
              size={12}
              strokeWidth={1.5}
              className="transition-transform duration-180 ease-[var(--ease-out)] group-open:rotate-90"
            />
            <span>{row.label}</span>
            <span className="opacity-70">· {row.status}</span>
          </summary>
          <div className="mt-1 ml-1.5 border-l border-border pl-3 font-mono text-[11.5px] leading-[1.6] text-muted-foreground">
            {row.call}
          </div>
        </details>
      );
    case 'verify':
      return <VerifyInlineRow row={row} />;
    case 'skill':
    case 'memory':
      return null;
  }
});

function useComposer({
  task, approvals, busy, draft, approval, stickRef,
}: Pick<ChatViewProps, 'task' | 'approvals' | 'busy' | 'draft' | 'approval'> & { stickRef: React.RefObject<boolean> }) {
  const { text, revision: draftRevision, approvalReply, beforeHandoff, beforeReview } =
    useSyncExternalStore(draft.subscribe, draft.read);
  const { draftAvailable, onSend } = draft;
  const { approvalPreview, approvalPreviewFetch, onApprovalText } = approval;
  const [binding, setBinding] = useState<ApprovalDraftBinding | null>(null);
  const view = chatTaskView(task, { task: task.id, approvals: approvals ?? [] });
  const eligible = view.eligibleApprovals;
  const card = eligible.length === 1 ? eligible[0] : null;
  const cardKey = approvalCardKey(card);
  const choice = eligible.length > 0 || approvalReply ? approvalTextChoice(text) : null;
  // 绑定锚定草稿开始输入时的卡片（issue #203）：打字中途换卡后，
  // 继续编辑不改绑，须清空重输，避免盲批未审阅的新 target。
  const bound = approvalDraftBound(binding, {
    task: task.id,
    card: cardKey,
    revision: draftRevision,
    text,
  });
  // 文字审批与卡片同一门控：预览未就绪时不能盲批允许，拒绝不受影响（issue #227）。
  const cardPreviewState = card
    ? approvalPreviewState(card, approvalPreview, approvalPreviewFetch)
    : null;
  const approvalError =
    eligible.length > 1
      ? '多个待审批，请在卡片上逐条处理'
      : !bound
        ? approvalDraftCardChanged(binding, { task: task.id, card: cardKey })
          ? '审批已变更，请清空后重新输入'
          : '审批已失效'
        : choice && choice !== 'deny' && cardPreviewState && approvalAllowBlocked(cardPreviewState)
          ? cardPreviewState === 'loading'
            ? '内容预览还在加载，加载好之前不能允许'
            : '内容预览没取到，暂时不能允许；请在卡片上重试预览，或先拒绝'
          : choice === 'allow_session' && !card?.session
            ? '此操作不允许会话授权'
            : null;

  const running = view.running;
  const skillCommand = view.builtin && text.trim().startsWith('/skill:');
  const steerAllowed = task.accepting_steers === true && !skillCommand;
  const canSend = !!approvals && (!running || steerAllowed || task.accepting_prompts);

  const submit = (mode?: 'prompt' | 'steer' | 'queue') => {
    const value = text.trim();
    if (!value || busy || !draftAvailable || !approvals) return;
    if (choice) {
      if (!approvalError && card?.turnId) onApprovalText(card.turnId, card.request, text, draftRevision);
      return;
    }
    if (!canSend) return;
    const fallback: 'prompt' | 'steer' | 'queue' = running
      ? steerAllowed
        ? 'steer'
        : 'queue'
      : 'prompt';
    const resolved = running && skillCommand ? 'queue' : (mode ?? fallback);
    stickRef.current = true;
    onSend(value, resolved);
  };
  return {
    text, card, cardKey, choice, approvalError, setBinding, submit, running, steerAllowed, canSend,
    undoHandoffAvailable: beforeHandoff !== undefined, undoReviewAvailable: beforeReview !== undefined,
  };
}

export function ChatView(props: ChatViewProps) {
  const { task, approvals, busy, onArchive, draft, lifecycle } = props;
  const { handoffAvailable, handoffTargets, readHandoffTarget, onApplyHandoff } = draft;
  const { lifecycleAvailable, lifecycleError, onRefreshLifecycle, onSleep, onWake } = lifecycle;
  const stickRef = useRef(true);
  const { meta, running } = chatTaskView(task, { task: task.id, approvals: approvals ?? [] });

  return (
    <section className="flex min-h-0 min-w-0 flex-1 flex-col">
      {/* Quiet contextual strip — review split toggle lives in WindowTitlebar */}
      <header className="flex h-10 shrink-0 items-center justify-between gap-2 px-4">
        <div className="flex min-w-0 items-center gap-2">
          {running && <span className="status-dot breathe bg-info" aria-hidden="true" />}
          <h1 className="truncate text-[13.5px] font-semibold tracking-[-0.01em] text-foreground">
            {task.title}
          </h1>
          <span className="sr-only">{meta.label}</span>
        </div>
        <div className="flex shrink-0 items-center gap-0.5">
          <SessionHandoffDialog
            source={task}
            targets={handoffTargets}
            disabled={busy || !handoffAvailable}
            readTarget={readHandoffTarget}
            onApply={onApplyHandoff}
          />
          {meta.canWake && (
            <IconTooltip label="唤醒">
              <button
                type="button"
                disabled={!lifecycleAvailable}
                onClick={onWake}
                aria-label="唤醒任务"
                className="hover-surface inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground disabled:opacity-40"
              >
                <Sun size={14} />
              </button>
            </IconTooltip>
          )}
          {meta.canSleep && (
            <IconTooltip label="休眠">
              <button
                type="button"
                disabled={!lifecycleAvailable}
                onClick={onSleep}
                aria-label="休眠任务"
                className="hover-surface inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground disabled:opacity-40"
              >
                <Moon size={14} />
              </button>
            </IconTooltip>
          )}
          <IconTooltip label="归档">
            <button
              type="button"
              disabled={busy}
              aria-label="归档任务"
              onClick={() => {
                if (window.confirm('归档这个任务？')) onArchive();
              }}
              className="hover-surface inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground disabled:opacity-40"
            >
              <Archive size={14} />
            </button>
          </IconTooltip>
        </div>
      </header>

      {lifecycleError && (
        <div className="mx-5 mb-2 flex shrink-0 items-center gap-2 rounded-[var(--radius-sm)] border border-danger-border bg-danger-soft px-3 py-2 text-xs text-danger">
          <p role="alert" className="min-w-0 flex-1 break-words">
            {lifecycleError}
          </p>
          {onRefreshLifecycle && (
            <Button size="sm" variant="ghost" disabled={busy} onClick={onRefreshLifecycle}>
              重新读取任务
            </Button>
          )}
        </div>
      )}

      <ChatTranscript {...props} stickRef={stickRef} />
      <Composer {...props} stickRef={stickRef} />
    </section>
  );
}

type PanelProps = ChatViewProps & { stickRef: React.RefObject<boolean> };

function ChatTranscript({ task, stream, approvals, busy, stickRef, approval, rows }: PanelProps) {
  const { lockedApprovals, approvalPreview, approvalPreviewFetch, onRetryApprovalPreview, onDecide } = approval;
  const { onSkillFeedback, onReadMemory, onResolveMemory } = rows;
  const transcript = useSyncExternalStore(stream.subscribe, stream.snapshot);
  const scrollRef = useRef<HTMLDivElement>(null);
  const [renderLimit, setRenderLimit] = useState(TRANSCRIPT_RENDER_WINDOW);
  const { visible: visibleRows, hidden: hiddenRows } = visibleTranscriptRows(transcript.rows, renderLimit);
  useEffect(() => {
    const element = scrollRef.current;
    if (element && stickRef.current) element.scrollTop = element.scrollHeight;
  }, [stickRef, transcript.rows.length, transcript.cursor, approvals]);

  return (
      <div
        ref={scrollRef}
        onScroll={(event) => {
          const element = event.currentTarget;
          stickRef.current = element.scrollHeight - element.scrollTop - element.clientHeight < 80;
        }}
        className="scrollbar-thin min-h-0 flex-1 overflow-y-auto"
      >
        <div className="mx-auto flex w-full max-w-[720px] flex-col gap-4 px-6 pt-3 pb-10">
          {transcript.rows.length === 0 && (
            <div className="py-16 text-center text-[13px] text-faint">
              发送消息开始对话
            </div>
          )}
          {hiddenRows > 0 && (
            <button
              type="button"
              onClick={() => setRenderLimit(limit => limit + TRANSCRIPT_RENDER_WINDOW)}
              className="self-center rounded-full px-3 py-1 text-[12px] text-faint transition-colors hover:text-muted-foreground"
            >
              显示更早的 {Math.min(hiddenRows, TRANSCRIPT_RENDER_WINDOW)} 条（还有 {hiddenRows} 条未显示）
            </button>
          )}
          {visibleRows.map((row) => {
            if (!approvals && (row.kind === 'memory' || row.kind === 'skill')) return null;
            if (row.kind === 'skill') {
              return (
                <SkillRow
                  key={transcriptRowKey(row)}
                  row={row}
                  onFeedback={onSkillFeedback}
                />
              );
            }
            if (row.kind === 'memory') {
              return task.engine === 'vela-builtin' ? (
                <MemoryCandidateRow
                  key={transcriptRowKey(row)}
                  row={row}
                  onRead={onReadMemory}
                  onResolve={onResolveMemory}
                />
              ) : null;
            }
            return <RowView key={transcriptRowKey(row)} row={row} />;
          })}
          {approvals?.map((pending, index) => (
            <ApprovalCard
              key={pending.request || `approval-${index}`}
              approval={
                approvalPreview?.request === pending.request
                  ? {
                      ...pending,
                      detail: { ...pending.detail, preview: approvalPreview.preview },
                    }
                  : pending
              }
              disabled={busy || lockedApprovals.has(pending.request)}
              previewState={approvalPreviewState(pending, approvalPreview, approvalPreviewFetch)}
              onRetryPreview={onRetryApprovalPreview}
              onDecide={onDecide}
            />
          ))}
        </div>
      </div>

  );
}

function Composer(props: PanelProps) {
  const { task, busy, onStop, draft } = props;
  const { draftAvailable, onUndoReview, onUndoHandoff, onChangeText } = draft;
  const {
    text, card, cardKey, choice, approvalError, setBinding, submit, running, steerAllowed, canSend,
    undoHandoffAvailable, undoReviewAvailable,
  } = useComposer(props);
  return (
      <div className="composer-dock px-5 pt-1 pb-4">
        <div className="mx-auto w-full max-w-[720px]">
          {undoReviewAvailable && (
            <div className="mb-1.5 flex items-center justify-between gap-2 px-2 text-xs text-muted-foreground">
              <span role="status">已加入审查反馈，尚未发送。</span>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={busy || !draftAvailable}
                onClick={onUndoReview}
              >
                撤销审查附加
              </Button>
            </div>
          )}
          {undoHandoffAvailable && (
            <div className="mb-1.5 flex items-center justify-between gap-2 px-2 text-xs text-muted-foreground">
              <span role="status">已加入交接草稿，尚未发送。</span>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={busy || !draftAvailable}
                onClick={onUndoHandoff}
              >
                撤销交接
              </Button>
            </div>
          )}

          <div className="glass-composer px-4 pt-3 pb-2.5 pr-3">
            <textarea
              value={text}
              rows={1}
              aria-label="消息草稿"
              readOnly={busy || !draftAvailable}
              onChange={(event) => {
                const next = event.currentTarget.value;
                const reply = card && approvalTextChoice(next);
                const revision = onChangeText(next, !!reply);
                setBinding((previous) =>
                  editApprovalDraftBinding(previous, {
                    task: task.id,
                    card: cardKey,
                    before: text,
                    next,
                    revision,
                  }),
                );
              }}
              onKeyDown={(event) => {
                if (
                  event.key === 'Enter' &&
                  !event.shiftKey &&
                  !event.nativeEvent.isComposing &&
                  event.keyCode !== 229
                ) {
                  event.preventDefault();
                  if (!event.repeat) submit();
                }
              }}
              placeholder={
                running
                  ? !steerAllowed && task.accepting_prompts
                    ? '排队发送…'
                    : '继续对话，Enter 发送…'
                  : '继续对话…'
              }
              className="block min-h-[28px] w-full resize-none border-0 bg-transparent pb-2 text-[14px] leading-[1.6] text-foreground outline-none"
            />
            <div className="flex items-center justify-between gap-2">
              <div className="flex min-w-0 items-center gap-1.5">
                {choice ? (
                  approvalError ? (
                    <span role="alert" className="text-xs text-danger">
                      {approvalError}
                    </span>
                  ) : (
                    <Button
                      size="sm"
                      disabled={busy || !draftAvailable}
                      onClick={() => submit()}
                    >
                      {text.trim()}
                    </Button>
                  )
                ) : running ? (
                  <>
                    {steerAllowed && (
                      <Button
                        size="sm"
                        variant="soft"
                        onClick={() => submit('steer')}
                        disabled={!text.trim() || busy || !draftAvailable}
                        className="h-7 rounded-full px-2.5 text-[12px]"
                      >
                        插话
                      </Button>
                    )}
                    {task.accepting_prompts && <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => submit('queue')}
                      disabled={!text.trim() || busy || !draftAvailable || !canSend}
                      className="h-7 rounded-full px-2.5 text-[12px]"
                    >
                      排队
                    </Button>}
                  </>
                ) : (
                  <ModelPicker
                    taskId={task.id}
                    disabled={busy || running}
                    onChanged={() => undefined}
                  />
                )}
              </div>

              <div className="flex shrink-0 items-center gap-1.5">
                {running && text.trim() === '' ? (
                  <button
                    type="button"
                    disabled={busy}
                    onClick={onStop}
                    aria-label="停止"
                    title="停止"
                    className="focus-fade inline-flex size-8 items-center justify-center rounded-full bg-primary text-primary-foreground shadow-[0_2px_6px_rgb(31_30_28/18%),inset_0_1px_0_rgb(255_255_255/18%)] hover:opacity-90 disabled:opacity-35"
                  >
                    <span className="block size-2.5 rounded-[2px] bg-current" />
                  </button>
                ) : (
                  <>
                    {running && (
                      <button
                        type="button"
                        disabled={busy}
                        onClick={onStop}
                        aria-label="停止"
                        title="停止"
                        className="hover-surface-strong inline-flex size-7 items-center justify-center rounded-full text-muted-foreground hover:text-foreground disabled:opacity-35"
                      >
                        <span className="block size-2.5 rounded-[2px] bg-current" />
                      </button>
                    )}
                    <button
                      type="button"
                      onClick={() => submit()}
                      disabled={!text.trim() || busy || !draftAvailable || (!choice && !canSend) || Boolean(choice && approvalError)}
                      aria-label="发送"
                      className="focus-fade inline-flex size-8 items-center justify-center rounded-full bg-primary text-primary-foreground shadow-[0_2px_6px_rgb(31_30_28/18%),inset_0_1px_0_rgb(255_255_255/18%)] hover:opacity-90 disabled:opacity-35"
                    >
                      <ArrowUp size={15} strokeWidth={1.8} />
                    </button>
                  </>
                )}
              </div>
            </div>
          </div>
        </div>
      </div>
  );
}
