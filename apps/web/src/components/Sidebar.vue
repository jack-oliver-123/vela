<script setup lang="ts">
import { ChevronLeft, Plus, Search } from 'lucide-vue-next';
import { computed, ref } from 'vue';
import { useWorkspaceStore } from '../stores/workspace';
import Button from './ui/Button.vue';
import StatusDot from './StatusDot.vue';

const emit = defineEmits<{ collapse: []; create: [] }>();
const workspace = useWorkspaceStore();
const filter = ref('');
const tasks = computed(() => {
  const needle = filter.value.trim().toLowerCase();
  return needle
    ? workspace.tasks.filter((task) => task.title.toLowerCase().includes(needle))
    : workspace.tasks;
});
const labels: Record<string, string> = {
  NEEDS_YOU: '待你处理',
  WORKING: '执行中',
  VERIFYING: '验收中',
  READY_FOR_REVIEW: '待审查',
  SLEEPING_DONE: '已结束',
};
</script>

<template>
  <aside class="flex h-full w-[220px] shrink-0 flex-col border-r border-[var(--border-hairline)] bg-[var(--bg-sidebar)]">
    <div class="flex h-11 items-center gap-2 px-3">
      <img src="/icons/icon-32.png" alt="" class="size-5 rounded-md" />
      <span class="text-[14px] font-semibold tracking-[-0.01em]">Vela</span>
      <span class="rounded bg-white px-1.5 py-0.5 text-[10px] text-[var(--text-muted)]">local</span>
      <button class="ml-auto flex size-6 items-center justify-center rounded-md text-[var(--text-muted)] hover:bg-[var(--bg-subtle)]" title="收起侧栏 (Ctrl+B)" @click="emit('collapse')">
        <ChevronLeft :size="15" :stroke-width="1.5" />
      </button>
    </div>
    <div class="px-3">
      <Button variant="primary" size="md" class="w-full justify-start" @click="emit('create')">
        <Plus :size="14" :stroke-width="1.5" />
        新建任务
      </Button>
    </div>
    <div class="relative mt-3 px-3">
      <Search class="pointer-events-none absolute left-5 top-2 text-[var(--text-muted)]" :size="13" :stroke-width="1.5" />
      <input
        v-model="filter"
        class="h-7 w-full rounded-md border border-transparent bg-white/70 pl-6 pr-2 text-[12px] outline-none placeholder:text-[var(--text-muted)] focus:border-[var(--border-hairline)]"
        placeholder="搜索任务"
      />
    </div>
    <div class="mt-3 min-h-0 flex-1 overflow-y-auto px-2 pb-3 scrollbar-thin">
      <div v-if="!tasks.length" class="px-2 py-8 text-center text-[12px] leading-5 text-[var(--text-muted)]">
        还没有任务。<br />从一个明确的开发目标开始。
      </div>
      <button
        v-for="task in tasks"
        :key="task.id"
        class="mb-0.5 flex w-full items-start gap-2 rounded-lg px-2 py-2 text-left transition-colors duration-150"
        :class="workspace.activeTaskId === task.id ? 'bg-white shadow-[0_1px_0_rgba(31,30,28,0.03)]' : 'hover:bg-white/60'"
        @click="workspace.selectTask(task.id)"
      >
        <StatusDot :state="task.state" class="mt-1.5" />
        <span class="min-w-0 flex-1">
          <span class="block truncate text-[13px] font-medium leading-[1.4]">{{ task.title }}</span>
          <span class="mt-0.5 flex items-center gap-1 text-[11px] text-[var(--text-muted)]">
            {{ labels[task.state] }}
            <span v-if="task.unreadAttention" class="rounded-full bg-[var(--bg-approval)] px-1.5 text-[10px] text-[var(--status-needs-you)]">
              {{ task.unreadAttention }}
            </span>
          </span>
        </span>
      </button>
    </div>
    <div class="border-t border-[var(--border-hairline)] px-3 py-2.5 text-[11px] text-[var(--text-muted)]">
      {{ workspace.repos.length }} 个仓库 · {{ workspace.tasks.length }} 个任务
    </div>
  </aside>
</template>
