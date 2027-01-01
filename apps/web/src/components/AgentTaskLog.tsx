import { useEffect, useRef, useState } from 'react';
import {
  ChevronDown,
  ChevronRight,
  Clock3,
  CornerDownRight,
  MessageSquare,
  MoreHorizontal,
  Pause,
  Plus,
} from 'lucide-react';
import { engineAvatars, type AgentLogItem, type EngineAvatar } from '../lib/agentTaskLog';
import { cn } from '../lib/utils';

interface AgentTaskLogProps {
  items: AgentLogItem[];
  open: boolean;
  busy?: boolean;
  pauseSummary: string;
  onClose: () => void;
  onSelectTask: (id: string) => void;
  onNewTask: () => void;
  onPauseAll: () => void;
}

function AvatarStack({ items }: { items: AgentLogItem[] }) {
  const { shown, extra } = engineAvatars(items);
  if (shown.length === 0) return null;
  return (
    <span className="flex shrink-0 items-center -space-x-1.5" aria-hidden="true">
      {shown.map((avatar) => (
        <span
          key={avatar.key}
          title={avatar.label}
          className="inline-flex size-5 items-center justify-center rounded-full border border-card text-[10px] font-semibold text-white"
          style={{ backgroundColor: avatar.color }}
        >
          {avatar.label.slice(0, 1).toUpperCase()}
        </span>
      ))}
      {extra > 0 && (
        <span className="inline-flex size-5 items-center justify-center rounded-full border border-card bg-muted text-[10px] font-medium text-muted-foreground">
          +{extra}
        </span>
      )}
    </span>
  );
}

function ToneBadge({ item }: { item: AgentLogItem }) {
  return (
    <span
      className={cn(
        'inline-flex shrink-0 items-center rounded-full px-1.5 py-0.5 text-[10px] font-medium leading-none',
        item.tone === 'high' && 'bg-amber-soft text-amber',
        item.tone === 'cyan' && 'bg-[rgb(8_145_178/10%)] text-cyan',
        item.tone === 'normal' && 'bg-info-soft text-info',
      )}
    >
      {item.status}
    </span>
  );
}

export function AgentTaskLog({
  items,
  open,
  busy = false,
  pauseSummary,
  onClose,
  onSelectTask,
  onNewTask,
  onPauseAll,
}: AgentTaskLogProps) {
  const [expanded, setExpanded] = useState(true);
  const [menuOpen, setMenuOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Element)) return;
      if (!menuRef.current?.contains(target)) setMenuOpen(false);
      if (!target.closest('#agent-task-log, [aria-controls="agent-task-log"]')) onClose();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.isComposing || event.defaultPrevented) return;
      if (menuOpen) setMenuOpen(false);
      else onClose();
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [open, menuOpen, onClose]);

  useEffect(() => {
    if (!open) setMenuOpen(false);
  }, [open]);

  if (!open) return null;

  const avatarByKey = new Map<string, EngineAvatar>(
    engineAvatars(items, 99).shown.map((avatar) => [avatar.key, avatar]),
  );

  const menu = (
    <div ref={menuRef} className="relative shrink-0">
      <button
        type="button"
        onClick={() => setMenuOpen((value) => !value)}
        aria-label="任务日志操作"
        aria-expanded={menuOpen}
        className="hover-surface inline-flex size-6 items-center justify-center rounded-[var(--radius-xs)] text-muted-foreground hover:text-foreground"
      >
        <MoreHorizontal size={14} />
      </button>
      {menuOpen && (
        <div
          role="menu"
          className="glass-popover absolute right-0 top-[calc(100%+6px)] z-10 w-36 p-1"
        >
          <button
            type="button"
            role="menuitem"
            disabled={busy || items.length === 0}
            onClick={() => {
              setMenuOpen(false);
              setExpanded(true);
              onPauseAll();
            }}
            className="hover-surface flex w-full items-center gap-2 rounded-[var(--radius-xs)] px-2 py-1.5 text-left text-[12px] text-foreground disabled:opacity-40"
          >
            <Pause size={12} />
            全部暂停
          </button>
          <button
            type="button"
            role="menuitem"
            onClick={() => {
              setMenuOpen(false);
              setExpanded(false);
            }}
            className="hover-surface flex w-full items-center gap-2 rounded-[var(--radius-xs)] px-2 py-1.5 text-left text-[12px] text-foreground"
          >
            <ChevronRight size={12} />
            收起日志
          </button>
        </div>
      )}
    </div>
  );

  if (!expanded) {
    return (
      <div
        id="agent-task-log"
        data-agent-task-log="collapsed"
        className="glass-popover fixed top-14 right-4 z-30 flex items-center gap-1.5 rounded-full py-1 pr-1.5 pl-2.5"
      >
        <button
          type="button"
          onClick={() => setExpanded(true)}
          aria-expanded={false}
          className="flex items-center gap-1.5 text-[12px] font-medium text-foreground"
        >
          <span className={cn('status-dot', items.length > 0 ? 'bg-info breathe' : 'bg-sleeping')} />
          <span>进行中 {items.length}</span>
          <ChevronRight size={13} className="text-faint" />
        </button>
        <AvatarStack items={items} />
        {menu}
      </div>
    );
  }

  return (
    <section
      id="agent-task-log"
      data-agent-task-log="expanded"
      aria-label="任务日志"
      className="glass-popover fixed top-14 right-4 z-30 flex max-h-[min(70vh,540px)] w-[340px] flex-col rounded-[var(--radius-lg)] p-1.5"
    >
      <div className="flex shrink-0 items-center gap-1.5 px-2 py-1.5">
        <button
          type="button"
          onClick={() => setExpanded(false)}
          aria-expanded
          className="flex min-w-0 flex-1 items-center gap-1.5 text-[12px] font-medium text-foreground"
        >
          <span className={cn('status-dot', items.length > 0 ? 'bg-info breathe' : 'bg-sleeping')} />
          <span>进行中 {items.length}</span>
          <ChevronDown size={13} className="text-faint" />
        </button>
        <AvatarStack items={items} />
        {menu}
      </div>

      <div className="scrollbar-thin min-h-0 flex-1 overflow-y-auto px-0.5 pb-0.5">
        {pauseSummary && <p role="status" className="px-2.5 py-1 text-xs text-muted-foreground">{pauseSummary}</p>}
        {items.map((item) => (
          <div
            key={item.id}
            className="border-b border-border/70 px-2.5 py-2.5 last:border-b-0"
          >
            <div className="flex items-center gap-1.5">
              <span className="font-mono text-[10px] tracking-[0.02em] text-faint">#{item.code}</span>
              <ToneBadge item={item} />
            </div>
            <button
              type="button"
              onClick={() => onSelectTask(item.id)}
              className="mt-1.5 block w-full text-left text-[13px] leading-snug font-medium text-foreground outline-none hover:underline hover:underline-offset-2"
            >
              {item.title}
            </button>
            <p className="mt-0.5 flex items-start gap-1 text-[11.5px] leading-snug text-muted-foreground">
              <CornerDownRight size={11} className="mt-0.5 shrink-0 text-faint" />
              <span className="min-w-0 flex-1 truncate">{item.activity}</span>
            </p>
            <div className="mt-2 flex items-center gap-2 text-[11px] text-muted-foreground">
              <span className="inline-flex size-4 items-center justify-center rounded-full text-[9px] font-semibold text-white" style={{ backgroundColor: avatarByKey.get(item.engineKey)?.color }} title={item.engineLabel}>
                {item.engineLabel.slice(0, 1).toUpperCase()}
              </span>
              <span className="min-w-0 flex-1 truncate">{item.engineLabel}</span>
              <span className="inline-flex shrink-0 items-center gap-1 tabular-nums">
                <Clock3 size={10} className="text-faint" />
                {item.elapsed}
              </span>
              <button
                type="button"
                onClick={() => onSelectTask(item.id)}
                className={cn(
                  'inline-flex shrink-0 items-center gap-1 rounded-full border px-2 py-0.5 text-[11px] leading-none',
                  item.attention
                    ? 'border-amber-border bg-amber-soft font-medium text-amber'
                    : 'border-border text-muted-foreground hover:text-foreground',
                )}
              >
                <MessageSquare size={10} />
                {item.attention ? '待你' : '对话'}
              </button>
            </div>
          </div>
        ))}
        {items.length === 0 && (
          <p className="px-3 py-8 text-center text-[12px] text-faint">暂无进行中的任务</p>
        )}
      </div>

      <button
        type="button"
        onClick={onNewTask}
        className="hover-surface mt-1 flex shrink-0 items-center gap-1.5 rounded-[var(--radius-sm)] px-2.5 py-1.5 text-left text-[12px] font-medium text-muted-foreground hover:text-foreground"
      >
        <Plus size={13} />
        新建任务
      </button>
    </section>
  );
}
