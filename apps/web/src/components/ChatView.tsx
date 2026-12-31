import {
  approvalAllowBlocked,
  approvalCardKey,
  approvalDetailMeta,
  approvalDraftBound,
  approvalDraftCardChanged,
  approvalPreviewMatches,
  approvalPreviewState,
  approvalShortcut,
  approvalTarget,
  approvalTextChoice,
  editApprovalDraftBinding,
  type ApprovalDraftBinding,
  type ApprovalPreview,
  type ApprovalPreviewFetch,
  type ApprovalPreviewState,
} from '../lib/approval';
import { memo, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { TaskStream } from '../app/taskStream';
import {
  Archive,
  ArrowUp,
  AtSign,
  CheckCircle2,
  ChevronRight,
  Circle,
  Loader2,
  Moon,
  Sun,
  X,
  XCircle,
} from 'lucide-react';
import { botMentionCandidates, botMentionQuery, isComposingKey, stripBotMentionQuery } from '../lib/bots';
import type { Approval, Bot, MemorySave, Task, TranscriptRow } from '../lib/types';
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
  bots?: Bot[];
  onDelegate?: (botId: string, text: string) => Promise<string | null>;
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
    /** 待审内容预览（只驻内存，按任务+request+哈希绑定；issue #95/#412）。 */
    approvalPreview?: ApprovalPreview | null;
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
          {approval.detail?.unknownSemantics ? (
            <span>这个请求含无法核对的未知字段，实际执行范围可能与预览不一致，不能允许。请拒绝，让它去掉未知字段再请求。</span>
          ) : approval.detail?.previewTruncated ? (
            <span>内容过长，预览已截断，尾部无法核对，不能允许。请拒绝，让它拆小后重新请求。</span>
          ) : approval.detail?.previewUnavailable ? (
            <span>敏感操作没有可核对的内容预览，不能允许。请拒绝，让它带上内容再请求。</span>
          ) : (
            <>
              <span>内容预览没取到，暂时不能允许。可以重试，或先拒绝。</span>
              <Button size="sm" variant="secondary" disabled={disabled} onClick={onRetryPreview} className="h-7 px-2.5">
                重试加载预览
              </Button>
            </>
          )}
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
  task, approvals, busy, draft, approval, bots = [], onDelegate, stickRef,
}: Pick<PanelProps, 'task' | 'approvals' | 'busy' | 'draft' | 'approval' | 'bots' | 'onDelegate' | 'stickRef'>) {
  const { text, revision: draftRevision, approvalReply, beforeHandoff, beforeReview } =
    useSyncExternalStore(draft.subscribe, draft.read);
  const { draftAvailable, onChangeText, onSend } = draft;
  const { approvalPreview, approvalPreviewFetch, onApprovalText } = approval;
  const [binding, setBinding] = useState<ApprovalDraftBinding | null>(null);
  const [mention, setMention] = useState<{ query: string; cursor?: number } | null>(null);
  const [pickerIndex, setPickerIndex] = useState(0);
  const [delegations, setDelegations] = useState<Bot[]>([]);
  const [delegateError, setDelegateError] = useState('');
  const [delegating, setDelegating] = useState(false);
  const composingRef = useRef(false);
  const candidates = mention
    ? botMentionCandidates(bots, mention.query, delegations.map((entry) => entry.id))
    : [];
  const closePicker = () => {
    setMention(null);
    setPickerIndex(0);
  };
  const updateMention = (element: HTMLTextAreaElement) => {
    if (composingRef.current || !bots.length) return;
    const cursor = element.selectionStart;
    const found = botMentionQuery(element.value, cursor);
    setMention(found ? { query: found.query, cursor } : null);
    setPickerIndex(0);
  };
  const toggleQuick = (bot: Bot) => {
    setDelegations((current) => current.some((entry) => entry.id === bot.id)
      ? current.filter((entry) => entry.id !== bot.id)
      : [...current, bot]);
    setDelegateError('');
    closePicker();
  };
  const selectCandidate = (bot: Bot) => {
    // 仅键入 @ 打开的候选有光标位置，按钮打开的选择器保留原文。
    if (mention?.cursor !== undefined) onChangeText(stripBotMentionQuery(text, mention.cursor), false);
    toggleQuick(bot);
  };
  const sendDelegation = async (value: string) => {
    if (!onDelegate) return;
    setDelegating(true);
    setDelegateError('');
    closePicker();
    stickRef.current = true;
    const pending = [...delegations];
    const unsent: Bot[] = [];
    const failed: string[] = [];
    try {
      for (const bot of pending) {
        const failure = await onDelegate(bot.id, value).catch(String);
        if (failure) {
          failed.push(bot.name);
          unsent.push(bot);
          continue;
        }
        // 成功的 Bot 立即移出待发列表，重试时不会再重复委派。
        setDelegations((current) => current.filter((entry) => entry.id !== bot.id));
      }
      if (failed.length > 0) {
        setDelegateError(`委派给 ${failed.join('、')} 失败；仅保留未成功的 Bot，可直接重试。`);
        setDelegations(unsent);
        return;
      }
      setDelegations([]);
      if (draft.read().revision === draftRevision) onChangeText('', false);
    } finally {
      setDelegating(false);
    }
  };

  const view = chatTaskView(task, { task: task.id, approvals: approvals ?? [] });
  const eligible = view.eligibleApprovals;
  // 多卡守卫按可见待审批总数（issue #361）：1 张合格卡 + 1 张不合格卡
  // 时用户看到两张，整句指令指代不明，不得只绑合格卡盲批。
  const card = view.pendingApprovalCount === 1 && eligible.length === 1 ? eligible[0] : null;
  // 锚点含卡片全部内容字段与单独取回的预览（issue #395）：同 reqId
  // 原地更新 target/session/detail 或预览迟到，键即变化。
  const cardKey = approvalCardKey(card, approvalPreview);
  const choice = eligible.length > 0 || approvalReply ? approvalTextChoice(text) : null;
  // 绑定锚定草稿开始输入时的卡片（issue #203）：打字中途换卡或同卡
  // 内容变更后，继续编辑不改绑，须清空重输，避免盲批未审阅的新 target。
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
    view.pendingApprovalCount > 1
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
  const readOnly = busy || !draftAvailable || delegating;
  const sendDisabled = !text.trim() || readOnly || !approvals ||
    (delegations.length > 0 ? !onDelegate : choice ? Boolean(approvalError) : !canSend);

  const submit = (mode?: 'prompt' | 'steer' | 'queue') => {
    if (sendDisabled) return;
    const value = text.trim();
    if (delegations.length > 0) {
      void sendDelegation(value);
      return;
    }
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
    text, card, cardKey, choice, approvalError, setBinding, submit, running, steerAllowed, sendDisabled, readOnly,
    bots, delegations, delegateError, toggleQuick, composingRef, updateMention,
    mention, setMention, candidates, pickerIndex, setPickerIndex, closePicker, selectCandidate,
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
                approvalPreviewMatches(pending, approvalPreview)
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
  const { onUndoReview, onUndoHandoff, onChangeText } = draft;
  const {
    text, card, cardKey, choice, approvalError, setBinding, submit, running, steerAllowed, sendDisabled, readOnly,
    bots, delegations, delegateError, toggleQuick, composingRef, updateMention,
    mention, setMention, candidates, pickerIndex, setPickerIndex, closePicker, selectCandidate,
    undoHandoffAvailable, undoReviewAvailable,
  } = useComposer(props);
  return (
      <div className="composer-dock px-5 pt-1 pb-4">
        <div className="mx-auto w-full max-w-[720px]">
          {delegateError && (
            <div role="alert" className="mb-1.5 px-1 text-xs text-danger">{delegateError}</div>
          )}
          {bots.length > 0 && (
            <div className="mb-1.5 flex flex-wrap items-center gap-1.5 px-1">
              <span className="text-[11px] text-faint">快捷委派</span>
              {bots.filter((entry) => entry.enabled).map((entry) => {
                const selected = delegations.some((item) => item.id === entry.id);
                return (
                  <button
                    key={entry.id}
                    type="button"
                    disabled={readOnly}
                    onClick={() => toggleQuick(entry)}
                    aria-label={'快捷委派给 ' + entry.name}
                    aria-pressed={selected}
                    title={entry.name}
                    className={cn(
                      'inline-flex size-6 items-center justify-center rounded-[var(--radius-xs)] border text-[11px] font-semibold transition-colors duration-150 ease-[var(--ease-out)]',
                      selected
                        ? 'border-primary bg-primary text-primary-foreground'
                        : 'border-border bg-card text-muted-foreground hover:text-foreground',
                    )}
                  >
                    {entry.name.slice(0, 1)}
                  </button>
                );
              })}
            </div>
          )}
          {mention && (
            <div
              role="listbox"
              aria-label="选择要委派的 Bot"
              className="glass-popover absolute bottom-full right-5 left-5 z-20 mb-2 max-h-56 overflow-y-auto p-1.5"
            >
              {candidates.length === 0 ? (
                <div className="px-2.5 py-2 text-xs text-muted-foreground">没有匹配的可用 Bot</div>
              ) : candidates.map((entry, index) => (
                <button
                  key={entry.id}
                  type="button"
                  role="option"
                  disabled={readOnly}
                  aria-selected={index === pickerIndex}
                  onMouseEnter={() => setPickerIndex(index)}
                  onClick={() => selectCandidate(entry)}
                  className={cn(
                    'flex w-full items-center gap-2 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[13px]',
                    index === pickerIndex ? 'bg-active text-foreground' : 'hover-surface text-foreground',
                  )}
                >
                  <span className="inline-flex size-6 shrink-0 items-center justify-center rounded-[var(--radius-xs)] border border-border bg-subtle text-[11px] font-semibold text-muted-foreground">
                    {entry.name.slice(0, 1)}
                  </span>
                  <span className="min-w-0 flex-1 truncate">{entry.name}</span>
                  {entry.permission === 'discuss' && <span className="text-[11px] text-faint">仅讨论</span>}
                </button>
              ))}
            </div>
          )}
          {undoReviewAvailable && (
            <div className="mb-1.5 flex items-center justify-between gap-2 px-2 text-xs text-muted-foreground">
              <span role="status">已加入审查反馈，尚未发送。</span>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={readOnly}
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
                disabled={readOnly}
                onClick={onUndoHandoff}
              >
                撤销交接
              </Button>
            </div>
          )}

          <div className="glass-composer px-4 pt-3 pb-2.5 pr-3">
            {delegations.length > 0 && (
              <div className="mb-1.5 flex flex-wrap items-center gap-1">
                {delegations.map((entry) => (
                  <span
                    key={entry.id}
                    className="inline-flex items-center gap-1 rounded-full bg-accent px-2 py-0.5 text-[11px] font-medium text-accent-foreground"
                  >
                    <span>@{entry.name}</span>
                    <button
                      type="button"
                      disabled={readOnly}
                      onClick={() => toggleQuick(entry)}
                      aria-label={'取消委派给 ' + entry.name}
                      className="inline-flex size-3.5 items-center justify-center rounded-full hover:bg-[rgb(124_74_11/12%)]"
                    >
                      <X size={10} />
                    </button>
                  </span>
                ))}
                <span className="text-[11px] text-muted-foreground">将发送到独立私聊</span>
              </div>
            )}
            <textarea
              value={text}
              rows={1}
              aria-label="消息草稿"
              readOnly={readOnly}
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
                updateMention(event.currentTarget);
              }}
              onCompositionStart={() => {
                composingRef.current = true;
                closePicker();
              }}
              onCompositionEnd={(event) => {
                composingRef.current = false;
                updateMention(event.currentTarget);
              }}
              onKeyDown={(event) => {
                if (readOnly || isComposingKey(event.nativeEvent, composingRef.current)) return;
                if (mention && event.key === 'Escape') {
                  event.preventDefault();
                  closePicker();
                  return;
                }
                if (mention && candidates.length > 0) {
                  if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
                    event.preventDefault();
                    setPickerIndex((current) =>
                      (current + (event.key === 'ArrowDown' ? 1 : -1) + candidates.length) % candidates.length,
                    );
                    return;
                  }
                  if (event.key === 'Enter' && !event.shiftKey) {
                    event.preventDefault();
                    if (!event.repeat) selectCandidate(candidates[pickerIndex] ?? candidates[0]);
                    return;
                  }
                }
                if (event.key === 'Enter' && !event.shiftKey) {
                  event.preventDefault();
                  if (!event.repeat) submit();
                }
              }}
              placeholder={
                delegations.length > 0
                  ? '描述要委派的任务，Enter 发送到 Bot 私聊…'
                  : running && !steerAllowed && task.accepting_prompts
                    ? '排队发送…'
                    : bots.length > 0
                      ? '继续对话，输入 @ 选择 Bot…'
                      : running ? '继续对话，Enter 发送…' : '继续对话…'
              }
              className="block min-h-[28px] w-full resize-none border-0 bg-transparent pb-2 text-[14px] leading-[1.6] text-foreground outline-none"
            />
            <div className="flex items-center justify-between gap-2">
              <div className="flex min-w-0 items-center gap-1.5">
                {delegations.length === 0 && bots.length > 0 && (
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    disabled={readOnly}
                    aria-label="选择 Bot"
                    onClick={() => {
                      if (mention) closePicker();
                      else {
                        setMention({ query: '' });
                        setPickerIndex(0);
                      }
                    }}
                    className="h-7 gap-1 rounded-full px-2 text-[12px]"
                  >
                    <AtSign size={13} />
                    选择 Bot
                  </Button>
                )}
                {delegations.length > 0 ? (
                  <span className="text-[12px] text-muted-foreground">委派到独立私聊，不插话或排队</span>
                ) : choice ? (
                  approvalError ? (
                    <span role="alert" className="text-xs text-danger">
                      {approvalError}
                    </span>
                  ) : (
                    <Button
                      size="sm"
                      disabled={readOnly}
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
                        disabled={sendDisabled}
                        className="h-7 rounded-full px-2.5 text-[12px]"
                      >
                        插话
                      </Button>
                    )}
                    {task.accepting_prompts && <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => submit('queue')}
                      disabled={sendDisabled}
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
                      disabled={sendDisabled}
                      aria-label={delegations.length > 0 ? '委派发送' : '发送'}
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
