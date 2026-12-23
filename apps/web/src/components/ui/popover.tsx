import { useEffect, useRef, type ReactNode, type RefObject } from 'react';
import { cn } from '../../lib/utils';

export type PopoverOrigin = 'bottom-left' | 'bottom-right' | 'top-left' | 'top-right';

const originClass: Record<PopoverOrigin, string> = {
  'bottom-left': 'origin-bottom-left bottom-[calc(100%+10px)] left-0',
  'bottom-right': 'origin-bottom-right bottom-[calc(100%+10px)] right-0',
  'top-left': 'origin-top-left top-[calc(100%+6px)] left-0',
  'top-right': 'origin-top-right top-[calc(100%+6px)] right-0',
};

export function PopoverPanel({
  open,
  onOpenChange,
  origin = 'bottom-left',
  triggerRef,
  className,
  children,
  label,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  origin?: PopoverOrigin;
  triggerRef?: RefObject<HTMLElement | null>;
  className?: string;
  children: ReactNode;
  label?: string;
}) {
  const panelRef = useRef<HTMLDivElement>(null);
  const focusInside = useRef(false);

  useEffect(() => {
    if (!open) return;
    focusInside.current = false;

    const handlePointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (panelRef.current?.contains(target)) {
        focusInside.current = true;
        return;
      }
      focusInside.current = false;
      if (triggerRef?.current?.contains(target)) return;
      onOpenChange(false);
    };

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.isComposing || event.keyCode === 229) return;
      event.stopPropagation();
      onOpenChange(false);
      triggerRef?.current?.focus();
    };

    document.addEventListener('pointerdown', handlePointerDown);
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      document.removeEventListener('pointerdown', handlePointerDown);
      document.removeEventListener('keydown', handleKeyDown);
      // Selection inside the panel unmounts the focused item; return focus to
      // the trigger instead of leaving it on document.body.
      if (focusInside.current && (document.activeElement === document.body || document.activeElement === null)) {
        triggerRef?.current?.focus();
      }
    };
  }, [open, onOpenChange, triggerRef]);

  if (!open) return null;

  return (
    <div
      ref={panelRef}
      role="dialog"
      aria-label={label}
      onFocusCapture={() => {
        focusInside.current = true;
      }}
      className={cn(
        'glass-popover absolute z-50 min-w-[216px] p-1.5',
        originClass[origin],
        className,
      )}
    >
      {children}
    </div>
  );
}
