<script setup lang="ts">
import { ShieldAlert } from 'lucide-vue-next';
import { computed, onBeforeUnmount, onMounted } from 'vue';
import type { EventPayloadMap, PermissionChoice } from '@vela/protocol';
import Button from './ui/Button.vue';

const props = defineProps<{ payload: EventPayloadMap['permission.request'] }>();
const emit = defineEmits<{ decide: [choice: PermissionChoice] }>();
const canAllow = computed(() => props.payload.options.includes('allow_once'));

function decide(choice: PermissionChoice) {
  if (canAllow.value && props.payload.options.includes(choice)) emit('decide', choice);
}

function onKey(event: KeyboardEvent) {
  const target = event.target as HTMLElement | null;
  if (!canAllow.value || target?.closest('input, textarea, select')) return;
  if (event.key === 'Enter') {
    event.preventDefault();
    decide('allow_once');
  } else if (event.key === 'Escape') {
    event.preventDefault();
    decide('deny');
  }
}

onMounted(() => window.addEventListener('keydown', onKey));
onBeforeUnmount(() => window.removeEventListener('keydown', onKey));
</script>

<template>
  <div class="my-4 rounded-xl border border-[var(--border-approval)] bg-[var(--bg-approval)] p-4">
    <div class="flex items-start gap-3">
      <ShieldAlert class="mt-0.5 shrink-0 text-[var(--status-needs-you)]" :size="18" :stroke-width="1.5" />
      <div class="min-w-0 flex-1">
        <div class="flex items-center gap-2">
          <span class="text-[13px] font-semibold">{{ canAllow ? '需要你的批准' : '规则禁止此操作' }}</span>
          <span class="rounded-full bg-white/70 px-2 py-0.5 text-[10px] font-medium text-[var(--status-needs-you)]">
            {{ payload.riskLevel }}
          </span>
        </div>
        <p class="mt-1 text-[12px] leading-5 text-[var(--text-secondary)]">
          {{ payload.reason }}
        </p>
        <code class="mt-2 block break-all rounded-md bg-white/70 px-2.5 py-2 text-[11px] leading-5 text-[var(--text-primary)]">
          {{ payload.target }}
        </code>
        <div class="mt-1 text-[10px] text-[var(--text-muted)]">规则：{{ payload.ruleName }}</div>
        <div v-if="canAllow" class="mt-3 flex flex-wrap items-center gap-2">
          <Button variant="approval" size="sm" @click="decide('allow_once')">允许一次</Button>
          <Button
            v-if="payload.allowSessionOption && payload.options.includes('allow_session')"
            variant="outline"
            size="sm"
            @click="decide('allow_session')"
          >
            本会话放行同类
          </Button>
          <Button variant="outline" size="sm" @click="decide('deny')">拒绝</Button>
          <span class="ml-auto text-[10px] text-[var(--text-muted)]">Enter 允许 · Esc 拒绝</span>
        </div>
      </div>
    </div>
  </div>
</template>
