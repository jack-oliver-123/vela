<script setup lang="ts">
import type { TaskState } from '@vela/protocol';
import { computed } from 'vue';

const props = defineProps<{ state: TaskState }>();
const color = computed(() => ({
  NEEDS_YOU: 'var(--status-needs-you)',
  WORKING: 'var(--status-working)',
  VERIFYING: 'var(--status-verifying)',
  READY_FOR_REVIEW: 'var(--status-ready)',
  SLEEPING_DONE: 'var(--status-sleeping)',
})[props.state]);
</script>

<template>
  <span
    class="inline-block size-1.5 shrink-0 rounded-full"
    :class="{ breathing: state === 'WORKING' }"
    :style="{ backgroundColor: color }"
  />
</template>

<style scoped>
.breathing {
  animation: breathe 1.8s ease-in-out infinite;
}

@keyframes breathe {
  0%,
  100% {
    opacity: 0.45;
    transform: scale(0.9);
  }
  50% {
    opacity: 1;
    transform: scale(1.15);
  }
}
</style>
