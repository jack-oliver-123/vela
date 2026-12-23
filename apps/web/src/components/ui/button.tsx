import * as React from 'react';
import { Slot } from '@radix-ui/react-slot';
import { cva, type VariantProps } from 'class-variance-authority';
import { cn } from '../../lib/utils';

const buttonVariants = cva(
  'inline-flex shrink-0 items-center justify-center gap-1.5 whitespace-nowrap rounded-[var(--radius-sm)] text-sm font-medium transition-[transform,background-color,color,border-color,opacity] duration-150 ease-[var(--ease-out)] select-none active:scale-[0.97] disabled:pointer-events-none disabled:opacity-40',
  {
    variants: {
      variant: {
        default: 'bg-primary text-primary-foreground hover:bg-primary/88 active:bg-primary/80',
        secondary:
          'border border-border-strong bg-card text-foreground shadow-segment hover:bg-muted/60 active:bg-active',
        ghost: 'text-muted-foreground hover-surface hover:text-foreground active:bg-active',
        outline: 'border border-border bg-card text-muted-foreground hover:bg-muted hover:text-foreground active:bg-active',
        destructive: 'bg-danger text-card hover:bg-danger/90',
        soft: 'bg-muted text-foreground hover:bg-active active:bg-active',
      },
      size: {
        default: 'h-9 px-3.5',
        sm: 'h-7 px-2.5 text-[13px]',
        lg: 'h-10 px-4',
        icon: 'size-8 shrink-0 p-0',
      },
    },
    defaultVariants: {
      variant: 'default',
      size: 'default',
    },
  },
);

export interface ButtonProps
  extends React.ComponentProps<'button'>,
    VariantProps<typeof buttonVariants> {
  asChild?: boolean;
}

export function Button({ className, variant, size, asChild, ...props }: ButtonProps) {
  const Comp = asChild ? Slot : 'button';
  return <Comp className={cn(buttonVariants({ variant, size }), className)} {...props} />;
}

export { buttonVariants };
