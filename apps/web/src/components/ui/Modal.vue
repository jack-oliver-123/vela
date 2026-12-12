<script setup lang="ts">
import {
  DialogContent,
  DialogDescription,
  DialogOverlay,
  DialogPortal,
  DialogRoot,
  DialogTitle,
} from 'reka-ui';

defineProps<{
  open: boolean;
  title: string;
  description?: string;
}>();
const emit = defineEmits<{ 'update:open': [value: boolean] }>();
</script>

<template>
  <DialogRoot :open="open" @update:open="emit('update:open', $event)">
    <DialogPortal>
      <DialogOverlay class="fixed inset-0 z-40 bg-[#1F1E1C]/10" />
      <DialogContent
        class="fixed left-1/2 top-[14vh] z-50 max-h-[calc(86vh-16px)] w-[min(520px,calc(100vw-32px))] -translate-x-1/2 overflow-y-auto rounded-xl border border-[var(--border-hairline)] bg-white p-5 shadow-[0_18px_50px_rgba(31,30,28,0.12)] focus:outline-none"
      >
        <DialogTitle class="text-[16px] font-semibold leading-snug">
          {{ title }}
        </DialogTitle>
        <DialogDescription v-if="description" class="mt-1 text-[13px] leading-5 text-[var(--text-secondary)]">
          {{ description }}
        </DialogDescription>
        <div class="mt-4">
          <slot />
        </div>
      </DialogContent>
    </DialogPortal>
  </DialogRoot>
</template>
