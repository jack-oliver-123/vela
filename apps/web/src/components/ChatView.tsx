import { motion } from 'motion/react';
import { useEffect, useRef, useState } from 'react';
import {
  Archive,
  CheckCircle2,
  ChevronRight,
  CircleStop,
  GitBranch,
  Loader2,
  Moon,
  PanelRight,
  Sun,
  XCircle,
} from 'lucide-react';
import { StatusDot, stateMeta } from '../lib/status';
import type { Approval, Task, TranscriptRow, TranscriptState } from '../lib/types';
import { cn, shortPath } from '../lib/utils';
import { SendButton } from './HomeView';
import { SidebarToggle } from './Sidebar';
import { Button } from './ui/button';
import { Textarea } from './ui/input';

interface ChatViewProps {
  onBack: () => void;
  task: Task;
  repoName: string;
  transcript: TranscriptState;
  busy: boolean;
  reviewOpen: boolean;
  sidebarCollapsed: boolean;
  onToggleSidebar: () => void;
  onSend: (text: string, mode: 'prompt' | 'steer' | 'queue') => void;
  onStop: () => void;
  onSleep: () => void;
  onWake: () => void;
  onArchive: () => void;
  onDecide: (request: string, choice: string) => void;
  onToggleReview: () => void;
}

const statusWords: Record<string, string> = {
  completed: '完成',
  failed: '失败',
  cancelled: '已取消',
  error: '出错',
};

/** "completed · 48210ms" → "完成 · 48.2s" */
function formatToolStatus(status: string) {
  return status
    .split(' · ')
    .map((part) => {
      const ms = /^(\d+)ms$/.exec(part);
      if (ms) {
        const value = Number(ms[1]);
        return value >= 1000 ? `${(value / 1000).toFixed(1)}s` : `${value}ms`;
      }
      return statusWords[part] ?? part;
    })
    .join(' · ');
}

function VerifyRow({ row }: { row: Extract<TranscriptRow, { kind: 'verify' }> }) {
  const failed = row.status === 'failed' || (row.exit !== null && row.exit !== 0);
  const running = row.status === 'running';
  const meta = [
    row.tier,
    row.duration ? `${(row.duration / 1000).toFixed(1)}s` : '',
    failed && row.exit !== null ? `退出码 ${row.exit}` : '',
    row.optional ? '可选' : '',
  ].filter(Boolean).join(' · ');
  const hasDetail = !!row.log || row.files.length > 0;
  const Icon = running ? Loader2 : failed ? XCircle : CheckCircle2;
  return (
    <details className="group text-xs" open={failed || undefined}>
      <summary
        className={cn(
          'inline-flex list-none items-center gap-1.5 py-0.5',
          hasDetail ? 'cursor-pointer' : 'cursor-default',
          failed ? 'text-danger' : 'text-faint hover:text-muted-foreground',
        )}
      >
        <Icon
          size={13}
          className={cn(running && 'animate-spin text-cyan', !running && !failed && 'text-success')}
        />
        <span className={failed ? 'font-medium' : 'text-muted-foreground'}>{row.name}</span>
        {meta && <span className="text-faint">{meta}</span>}
      </summary>
      {hasDetail && (
        <div className="ml-1.5 mt-1.5 border-l border-border pl-3">
          {row.log && (
            <pre className="scrollbar-thin max-h-48 overflow-auto whitespace-pre-wrap break-words font-mono text-[11px] leading-[1.55] text-muted-foreground">
              {row.log}
            </pre>
          )}
          {row.files.length > 0 && (
            <div className="mt-1.5 flex flex-wrap gap-1">
              {row.files.map((file) => (
                <span key={file} className="rounded-[var(--radius-xs)] bg-muted px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground">
                  {file}
                </span>
              ))}
            </div>
          )}
        </div>
      )}
    </details>
  );
}

function ApprovalCard({
  approval,
  onDecide,
}: {
  approval: Approval;
  onDecide: (request: string, choice: string) => void;
}) {
  const handleKey = (event: React.KeyboardEvent) => {
    if (event.repeat || event.nativeEvent.isComposing) return;
    if (event.key === 'Enter' && event.target === event.currentTarget) {
      event.preventDefault();
      onDecide(approval.request, 'allow_once');
    } else if (event.key === 'Escape') {
      event.preventDefault();
      onDecide(approval.request, 'deny');
    }
  };
  return (
    <motion.div
      initial={{ opacity: 0, y: 6 }}
      animate={{ opacity: 1, y: 0 }}
      tabIndex={0}
      onKeyDown={handleKey}
      aria-keyshortcuts="Enter Escape"
      title="Enter 允许一次，Esc 拒绝"
      className="rounded-[var(--radius-md)] border border-amber-border bg-amber-soft p-4 outline-none focus-visible:ring-4 focus-visible:ring-amber/20"
    >
      <div className="flex items-center gap-2 text-[13px] font-semibold text-accent-foreground">
        <span className="status-dot bg-amber" aria-hidden />
        需要你批准
        <span className="ml-auto min-w-0 truncate font-mono text-[11px] font-normal text-muted-foreground" title="命中规则">
          {approval.rule}
        </span>
      </div>
      <div className="mt-2.5 break-all rounded-[var(--radius-sm)] bg-card/70 px-3 py-2 font-mono text-xs leading-[1.55] text-foreground">
        {approval.target}
      </div>
      {approval.reason && (
        <p className="mt-2 text-[13px] leading-relaxed text-muted-foreground">{approval.reason}</p>
      )}
      <div className="mt-3.5 flex flex-wrap items-center gap-2">
        <Button size="sm" onClick={() => onDecide(approval.request, 'allow_once')}>
          允许一次
        </Button>
        {approval.session && (
          <Button size="sm" variant="secondary" onClick={() => onDecide(approval.request, 'allow_session')}>
            本次会话允许
          </Button>
        )}
        <Button size="sm" variant="ghost" className="ml-auto text-danger hover:text-danger" onClick={() => onDecide(approval.request, 'deny')}>
          拒绝
        </Button>
      </div>
    </motion.div>
  );
}

function RowView({ row }: { row: TranscriptRow }) {
  switch (row.kind) {
    case 'user':
      return (
        <div className="flex justify-end">
          <div className="max-w-[82%] whitespace-pre-wrap break-words rounded-[18px] bg-muted px-4 py-2.5 text-sm leading-[1.65]">
            {row.text}
          </div>
        </div>
      );
    case 'agent':
      return <div className="whitespace-pre-wrap break-words text-sm leading-[1.7]">{row.text}</div>;
    case 'system':
      return <div className="text-xs leading-relaxed text-faint">{row.text}</div>;
    case 'pending':
      return (
        <div className="flex items-center justify-end gap-1.5 text-xs text-faint">
          <Loader2 size={12} className="animate-spin" />
          {row.label}
        </div>
      );
    case 'tool':
      return (
        <details className="group text-xs text-faint">
          <summary className="inline-flex cursor-pointer list-none items-center gap-1.5 py-0.5 transition-colors hover:text-muted-foreground">
            <ChevronRight size={12} className="transition-transform duration-200 group-open:rotate-90" />
            <span className="text-muted-foreground">{row.label}</span>
            <span>{formatToolStatus(row.status)}</span>
          </summary>
          <div className="ml-1.5 mt-1 border-l border-border pl-3 font-mono text-[11px]">
            调用编号 {row.call}
          </div>
        </details>
      );
    case 'verify':
      return <VerifyRow row={row} />;
  }
}

/** Groups consecutive tool/verify rows so they sit tight together. */
function groupRows(rows: TranscriptRow[]) {
  const groups: { compact: boolean; rows: TranscriptRow[]; start: number }[] = [];
  rows.forEach((row, index) => {
    const compact = row.kind === 'tool' || row.kind === 'verify';
    const last = groups[groups.length - 1];
    if (last && last.compact && compact) last.rows.push(row);
    else groups.push({ compact, rows: [row], start: index });
  });
  return groups;
}

export function ChatView({
  onBack,
  task,
  repoName,
  transcript,
  busy,
  reviewOpen,
  sidebarCollapsed,
  onToggleSidebar,
  onSend,
  onStop,
  onSleep,
  onWake,
  onArchive,
  onDecide,
  onToggleReview,
}: ChatViewProps) {
  const [text, setText] = useState('');
  const scrollRef = useRef<HTMLDivElement>(null);
  const stickRef = useRef(true);
  const meta = stateMeta(task.state);
  const running = task.state === 'WORKING' || task.state === 'VERIFYING';

  useEffect(() => {
    const element = scrollRef.current;
    if (element && stickRef.current) {
      element.scrollTop = element.scrollHeight;
    }
  }, [transcript.rows.length, transcript.cursor]);

  const submit = (mode: 'prompt' | 'steer' | 'queue') => {
    const value = text.trim();
    if (!value || busy) return;
    setText('');
    stickRef.current = true;
    onSend(value, mode);
  };

  return (
    <section className="flex min-h-0 min-w-0 flex-1 flex-col">
      <header className="drag-region flex h-11 shrink-0 items-center gap-1 px-3">
        <SidebarToggle collapsed={sidebarCollapsed} onToggle={onToggleSidebar} />
        <nav aria-label="位置" className="flex min-w-0 items-center gap-1.5 px-1 text-[13px]">
          <button onClick={onBack} className="shrink-0 rounded-[var(--radius-xs)] px-1 text-muted-foreground hover:text-foreground">
            {repoName}
          </button>
          <span className="text-faint">/</span>
          <h1 className="truncate font-medium" title={task.title}>{task.title}</h1>
        </nav>
        <span className={cn('ml-2 flex shrink-0 items-center gap-1.5 text-xs', meta.tone)}>
          <StatusDot state={task.state} />
          {meta.label}
        </span>
        <div className="ml-auto flex items-center gap-0.5">
          {task.slot === null ? (
            <Button variant="ghost" size="icon" className="size-7" onClick={onWake} title="唤醒" aria-label="唤醒">
              <Sun size={15} />
            </Button>
          ) : (
            !running && (
              <Button variant="ghost" size="icon" className="size-7" onClick={onSleep} title="休眠" aria-label="休眠">
                <Moon size={15} />
              </Button>
            )
          )}
          <Button
            variant="ghost"
            size="icon"
            className="size-7"
            onClick={() => {
              if (window.confirm('归档这个会话？')) onArchive();
            }}
            title="归档"
            aria-label="归档"
          >
            <Archive size={15} />
          </Button>
          <Button
            variant={reviewOpen ? 'soft' : 'ghost'}
            size="sm"
            className="ml-1 gap-1.5"
            onClick={onToggleReview}
            aria-expanded={reviewOpen}
          >
            <PanelRight size={15} />
            审查
          </Button>
        </div>
      </header>

      <div
        ref={scrollRef}
        onScroll={(event) => {
          const element = event.currentTarget;
          stickRef.current = element.scrollHeight - element.scrollTop - element.clientHeight < 80;
        }}
        className="scrollbar-thin min-h-0 flex-1 overflow-y-auto"
      >
        <div className="mx-auto flex w-full max-w-[720px] flex-col gap-5 px-6 pb-10 pt-4">
          <div className="flex items-center gap-1.5 text-xs text-faint" title={task.path}>
            <GitBranch size={13} />
            <span className="truncate">{task.branch || 'local'}</span>
            <span className="truncate">· {shortPath(task.path, 48)}</span>
          </div>
          {transcript.rows.length === 0 && (
            <div className="py-20 text-center text-sm text-faint">发一条消息开始这个会话</div>
          )}
          {groupRows(transcript.rows).map((group) =>
            group.compact ? (
              <div key={group.start} className="flex flex-col gap-1">
                {group.rows.map((row, index) => <RowView key={group.start + index} row={row} />)}
              </div>
            ) : (
              <RowView key={group.start} row={group.rows[0]} />
            ),
          )}
          {transcript.approval && <ApprovalCard approval={transcript.approval} onDecide={onDecide} />}
        </div>
      </div>

      <div className="scroll-edge shrink-0 px-6 pb-5">
        <div className="mx-auto w-full max-w-[720px]">
          <div className="composer p-2">
            <Textarea
              aria-label="会话消息"
              value={text}
              onChange={(event) => setText(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  submit(running ? (task.accepting_prompts ? 'steer' : 'queue') : 'prompt');
                }
              }}
              placeholder={running ? '补充要求，Agent 会在下一步看到' : '继续对话'}
              className="min-h-[52px] border-0 bg-transparent px-2.5 pt-2 text-sm leading-[1.6] shadow-none focus:ring-0"
            />
            <div className="flex items-center gap-1 px-0.5">
              {running ? (
                <>
                  <Button variant="ghost" size="sm" className="text-danger hover:text-danger" onClick={onStop}>
                    <CircleStop size={14} />
                    停止
                  </Button>
                  {task.accepting_prompts && (
                    <Button
                      variant="ghost"
                      size="sm"
                      className="ml-auto"
                      onClick={() => submit('queue')}
                      disabled={!text.trim() || busy}
                    >
                      排队
                    </Button>
                  )}
                  <SendButton
                    className={task.accepting_prompts ? 'ml-0' : undefined}
                    label={task.accepting_prompts ? '插话' : '排队'}
                    onClick={() => submit(task.accepting_prompts ? 'steer' : 'queue')}
                    disabled={!text.trim() || busy}
                  />
                </>
              ) : (
                <>
                  <span className="truncate px-1.5 text-xs text-faint">
                    {task.engine === 'vela-builtin' ? 'Vela' : task.engine}
                  </span>
                  <SendButton label="发送" onClick={() => submit('prompt')} disabled={!text.trim() || busy} />
                </>
              )}
            </div>
          </div>
        </div>
      </div>
    </section>
  );
}
