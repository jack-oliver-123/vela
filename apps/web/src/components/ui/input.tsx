import * as React from 'react';
import { cn } from '../../lib/utils';

export function Input({ className, ...props }: React.ComponentProps<'input'>) {
  return (
    <input
      className={cn(
        'flex h-9 w-full rounded-[var(--radius-sm)] border border-border-strong bg-card px-3 text-sm text-foreground outline-none transition-[border-color,box-shadow] focus:border-focus/60 focus:ring-4 focus:ring-focus/12 disabled:cursor-not-allowed disabled:opacity-50',
        className,
      )}
      {...props}
    />
  );
}

export function Textarea({ className, ...props }: React.ComponentProps<'textarea'>) {
  return (
    <textarea
      className={cn(
        'flex min-h-[80px] w-full resize-none rounded-[var(--radius-sm)] border border-border-strong bg-card px-3 py-2.5 text-sm leading-relaxed text-foreground outline-none transition-[border-color,box-shadow] focus:border-focus/60 focus:ring-4 focus:ring-focus/12 disabled:cursor-not-allowed disabled:opacity-50',
        className,
      )}
      {...props}
    />
  );
}
