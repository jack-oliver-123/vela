import * as React from 'react';
import * as DialogPrimitive from '@radix-ui/react-dialog';
import { X } from 'lucide-react';
import { cn } from '../../lib/utils';

export const Dialog = DialogPrimitive.Root;
export const DialogTrigger = DialogPrimitive.Trigger;
export const DialogClose = DialogPrimitive.Close;

export function DialogOverlay({
  className,
  instant,
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Overlay> & { instant?: boolean }) {
  return (
    <DialogPrimitive.Overlay
      data-radix-dialog-overlay
      data-instant-overlay={instant ? 'true' : undefined}
      className={cn(
        'fixed inset-0 z-50 bg-[var(--modal-scrim)] backdrop-blur-[4px]',
        className,
      )}
      {...props}
    />
  );
}

export function DialogContent({
  className,
  children,
  instant,
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Content> & { instant?: boolean }) {
  return (
    <DialogPrimitive.Portal>
      <DialogOverlay instant={instant} />
      <DialogPrimitive.Content
        data-radix-dialog-content
        data-instant-dialog={instant ? 'true' : undefined}
        className={cn(
          'glass-modal fixed left-1/2 top-1/2 z-50 grid max-h-[86vh] w-[min(92vw,720px)] gap-4 overflow-hidden rounded-[var(--radius-xl)] p-6',
          className,
        )}
        {...props}
      >
        {children}
        <DialogPrimitive.Close
          aria-label="关闭"
          className="hover-surface absolute right-4 top-4 inline-flex size-7 items-center justify-center rounded-[var(--radius-sm)] text-muted-foreground hover:text-foreground"
        >
          <X size={15} strokeWidth={1.5} />
          <span className="sr-only">关闭</span>
        </DialogPrimitive.Close>
      </DialogPrimitive.Content>
    </DialogPrimitive.Portal>
  );
}

export function DialogHeader({ className, ...props }: React.ComponentProps<'div'>) {
  return <div className={cn('flex flex-col gap-1 pr-6', className)} {...props} />;
}

export function DialogTitle({
  className,
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Title>) {
  return (
    <DialogPrimitive.Title
      className={cn('text-base font-semibold tracking-[-0.01em]', className)}
      {...props}
    />
  );
}

export function DialogDescription({
  className,
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Description>) {
  return (
    <DialogPrimitive.Description
      className={cn('text-sm text-muted-foreground', className)}
      {...props}
    />
  );
}
