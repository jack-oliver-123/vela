import { Sparkles } from 'lucide-react';
import { cn } from '../../lib/utils';
import { VelaMiniMark } from '../VelaLogo';

export type SidebarMode = 'vela' | 'agents';

export function ModeSegmented({
  mode,
  onChange,
  pendingCount = 0,
}: {
  mode: SidebarMode;
  onChange: (mode: SidebarMode) => void;
  pendingCount?: number;
}) {
  const index = mode === 'agents' ? 1 : 0;

  return (
    <div
      role="tablist"
      aria-label="模式切换"
      className="glass-track relative grid grid-cols-2 items-center p-[3px]"
    >
      <span
        aria-hidden="true"
        className="glass-thumb pointer-events-none absolute top-[3px] bottom-[3px] left-[3px] w-[calc(50%-3px)] transition-transform duration-200 ease-[var(--ease-out)]"
        style={{ transform: `translateX(${index * 100}%)` }}
      />
      <button
        type="button"
        role="tab"
        aria-selected={mode === 'vela'}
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
        type="button"
        role="tab"
        aria-selected={mode === 'agents'}
        onClick={() => onChange('agents')}
        className={cn(
          'relative z-10 inline-flex h-7 items-center justify-center gap-1.5 rounded-full px-2.5 text-[13px] font-medium whitespace-nowrap transition-colors duration-150 ease-[var(--ease-out)] active:scale-[0.98]',
          mode === 'agents' ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
        )}
      >
        <Sparkles size={13} strokeWidth={1.5} />
        <span>Agents</span>
        {pendingCount > 0 && (
          <span className="focus-fade inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-amber px-1 text-[11px] leading-none font-semibold text-white tabular-nums">
            {pendingCount}
          </span>
        )}
      </button>
    </div>
  );
}
