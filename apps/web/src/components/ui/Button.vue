<script setup lang="ts">
import { cva, type VariantProps } from 'class-variance-authority';
import { cn } from '../../lib/utils';

const buttonVariants = cva(
  'inline-flex items-center justify-center gap-1.5 whitespace-nowrap rounded-lg text-[13px] font-medium transition-colors duration-150 ease-out focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--border-approval)] disabled:pointer-events-none disabled:opacity-45',
  {
    variants: {
      variant: {
        primary:
          'bg-[var(--action-primary)] text-white hover:bg-[#33312E]',
        outline:
          'border border-[var(--border-hairline)] bg-white text-[var(--text-primary)] hover:bg-[var(--bg-subtle)]',
        ghost:
          'text-[var(--text-secondary)] hover:bg-[var(--bg-subtle)] hover:text-[var(--text-primary)]',
        approval:
          'bg-[var(--action-primary)] text-white hover:bg-[#33312E]',
        danger:
          'border border-[#F5C2CC] bg-[#FFF7F8] text-[#C81E45] hover:bg-[#FFF1F2]',
      },
      size: {
        sm: 'h-7 px-2.5',
        md: 'h-8 px-3',
        lg: 'h-9 px-4',
        icon: 'h-7 w-7',
      },
    },
    defaultVariants: {
      variant: 'outline',
      size: 'md',
    },
  },
);

type ButtonVariants = VariantProps<typeof buttonVariants>;
const props = withDefaults(
  defineProps<{
    variant?: ButtonVariants['variant'];
    size?: ButtonVariants['size'];
    class?: string;
    type?: 'button' | 'submit' | 'reset';
  }>(),
  { type: 'button' },
);
</script>

<template>
  <button
    :type="props.type"
    :class="cn(buttonVariants({ variant: props.variant, size: props.size }), props.class)"
  >
    <slot />
  </button>
</template>
