import { useRef, type KeyboardEvent } from 'react';
import { Sparkles } from 'lucide-react';
import { cn } from '../../lib/utils';
import { VelaMiniMark } from '../VelaLogo';

export type SidebarMode = 'vela' | 'agents';

export function ModeSegmented({
  mode,
  onChange,
  pendingCount = 0,
  panelId,
  tabId,
}: {
  mode: SidebarMode;
  onChange: (mode: SidebarMode) => void;
  pendingCount?: number;
  panelId?: string;
  tabId?: (mode: SidebarMode) => string;
}) {
  const index = mode === 'agents' ? 1 : 0;
  const refs = useRef<Record<SidebarMode, HTMLButtonElement | null>>({ vela: null, agents: null });

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229 || event.altKey || event.ctrlKey || event.metaKey) return;
    let next = -1;
    if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') next = 1 - index;
    else if (event.key === 'Home') next = 0;
    else if (event.key === 'End') next = 1;
    if (next < 0) return;
    event.preventDefault();
    const nextMode: SidebarMode = next === 0 ? 'vela' : 'agents';
    onChange(nextMode);
    refs.current[nextMode]?.focus();
  };

  return (
    <div
      role="tablist"
      aria-label="模式切换"
      onKeyDown={onKeyDown}
      className="glass-track relative grid grid-cols-2 items-center p-[3px]"
    >
      <span
        aria-hidden="true"
        className="glass-thumb pointer-events-none absolute top-[3px] bottom-[3px] left-[3px] w-[calc(50%-3px)] transition-transform duration-200 ease-[var(--ease-out)]"
        style={{ transform: `translateX(${index * 100}%)` }}
      />
      <button
        ref={(node) => { refs.current.vela = node; }}
        type="button"
        role="tab"
        id={tabId?.('vela')}
        aria-controls={panelId}
        aria-selected={mode === 'vela'}
        tabIndex={mode === 'vela' ? 0 : -1}
        onClick={() => onChange('vela')}
        className={cn(
          'relative z-10 inline-flex h-7 items-center justify-center gap-1.5 rounded-full px-2.5 text-[13px] font-medium whitespace-nowrap transition-colors duration-150 ease-[var(--ease-out)] active:scale-[0.98]',
          mode === 'vela' ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
        )}
      >
        <VelaMiniMark />
        <span>Vela</span>
      </button>
      <button
        ref={(node) => { refs.current.agents = node; }}
        type="button"
        role="tab"
        id={tabId?.('agents')}
        aria-controls={panelId}
        aria-selected={mode === 'agents'}
        tabIndex={mode === 'agents' ? 0 : -1}
        onClick={() => onChange('agents')}
        className={cn(
          'relative z-10 inline-flex h-7 items-center justify-center gap-1.5 rounded-full px-2.5 text-[13px] font-medium whitespace-nowrap transition-colors duration-150 ease-[var(--ease-out)] active:scale-[0.98]',
          mode === 'agents' ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
        )}
      >
        <Sparkles size={13} strokeWidth={1.5} />
        <span>Agents</span>
        {pendingCount > 0 && (
          <span className="focus-fade inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-amber-soft px-1 text-[11px] leading-none font-semibold text-amber-ink ring-1 ring-amber-border tabular-nums">
            {pendingCount}
          </span>
        )}
      </button>
    </div>
  );
}
