import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../../lib/utils';

// Shared warm-window state: first tooltip waits 320ms; moving across
// adjacent toolbar buttons opens subsequent tooltips immediately (0ms).
let warmUntil = 0;

export interface TooltipRect {
  top: number;
  left: number;
  right: number;
  bottom: number;
  width: number;
  height: number;
}

export interface TooltipSize {
  width: number;
  height: number;
}

export interface TooltipPosition {
  top: number;
  left: number;
  originX: number;
  placement: 'top' | 'bottom';
}

export function clampTooltipPosition(
  trigger: TooltipRect,
  bubble: TooltipSize,
  viewport: TooltipSize,
  side: 'top' | 'bottom' = 'bottom',
  gap = 6,
  margin = 8,
): TooltipPosition {
  const triggerCenterX = trigger.left + trigger.width / 2;
  const maxLeft = Math.max(margin, viewport.width - bubble.width - margin);
  const rawLeft = triggerCenterX - bubble.width / 2;
  const left = Math.min(Math.max(rawLeft, margin), maxLeft);

  let placement: 'top' | 'bottom' = side;
  let top =
    side === 'bottom'
      ? trigger.bottom + gap
      : trigger.top - bubble.height - gap;

  if (side === 'bottom' && top + bubble.height > viewport.height - margin) {
    const flipped = trigger.top - bubble.height - gap;
    if (flipped >= margin) {
      top = flipped;
      placement = 'top';
    } else {
      top = Math.max(margin, viewport.height - bubble.height - margin);
    }
  } else if (side === 'top' && top < margin) {
    const flipped = trigger.bottom + gap;
    if (flipped + bubble.height <= viewport.height - margin) {
      top = flipped;
      placement = 'bottom';
    } else {
      top = margin;
    }
  }

  const maxOrigin = Math.max(8, bubble.width - 8);
  const originX = Math.min(Math.max(triggerCenterX - left, 8), maxOrigin);

  return { top, left, originX, placement };
}

export function IconTooltip({
  label,
  shortcut,
  side = 'bottom',
  children,
  className,
}: {
  label: string;
  shortcut?: string;
  side?: 'top' | 'bottom';
  children: ReactNode;
  className?: string;
}) {
  const [open, setOpen] = useState(false);
  const [instant, setInstant] = useState(false);
  const [pos, setPos] = useState<TooltipPosition | null>(null);
  const triggerRef = useRef<HTMLSpanElement>(null);
  const bubbleRef = useRef<HTMLSpanElement>(null);
  const timerRef = useRef<number | null>(null);

  const clearTimer = () => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  };

  useEffect(() => () => clearTimer(), []);

  useLayoutEffect(() => {
    if (!open || !triggerRef.current || !bubbleRef.current) return;
    const update = () => {
      if (!triggerRef.current || !bubbleRef.current) return;
      const triggerRect = triggerRef.current.getBoundingClientRect();
      const bubbleRect = bubbleRef.current.getBoundingClientRect();
      setPos(
        clampTooltipPosition(
          triggerRect,
          { width: bubbleRect.width, height: bubbleRect.height },
          { width: window.innerWidth, height: window.innerHeight },
          side,
        ),
      );
    };
    update();
    window.addEventListener('resize', update);
    window.addEventListener('scroll', update, true);
    return () => {
      window.removeEventListener('resize', update);
      window.removeEventListener('scroll', update, true);
    };
  }, [open, side, label, shortcut]);

  const show = () => {
    clearTimer();
    if (Date.now() < warmUntil) {
      setInstant(true);
      setOpen(true);
      return;
    }
    setInstant(false);
    timerRef.current = window.setTimeout(() => {
      warmUntil = Date.now() + 280;
      setOpen(true);
    }, 320);
  };

  const hide = () => {
    clearTimer();
    if (open) {
      warmUntil = Date.now() + 280;
    }
    setOpen(false);
    setPos(null);
  };

  return (
    <span
      ref={triggerRef}
      className={cn('relative inline-flex items-center', className)}
      onPointerEnter={show}
      onPointerLeave={hide}
      onFocus={show}
      onBlur={hide}
    >
      {children}
      {open &&
        typeof document !== 'undefined' &&
        createPortal(
          <span
            ref={bubbleRef}
            role="tooltip"
            data-instant={instant ? 'true' : undefined}
            className="tooltip-bubble pointer-events-none fixed z-[100] inline-flex items-center gap-1.5 px-2 py-1 text-[11px] font-medium whitespace-nowrap"
            style={
              pos
                ? {
                    top: `${pos.top}px`,
                    left: `${pos.left}px`,
                    transformOrigin: `${pos.originX}px ${pos.placement === 'bottom' ? 'top' : 'bottom'}`,
                  }
                : { top: '-9999px', left: '-9999px', opacity: 0 }
            }
          >
            <span>{label}</span>
            {shortcut && <span className="font-mono text-[10px] opacity-65">{shortcut}</span>}
          </span>,
          document.body,
        )}
    </span>
  );
}
