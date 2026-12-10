<script setup lang="ts">
import { Columns2, GitBranch, MoreHorizontal } from 'lucide-vue-next';
import { computed, ref, watch } from 'vue';
import type { PermissionChoice, Task } from '@vela/protocol';
import { api } from '../lib/api';
import { useReviewStore } from '../stores/review';
import { useRuntimeStore } from '../stores/runtime';
import { useSessionStore } from '../stores/session';
import { useWorkspaceStore } from '../stores/workspace';
import Button from './ui/Button.vue';
import Composer from './Composer.vue';
import StatusDot from './StatusDot.vue';
import Transcript from './Transcript.vue';

const props = defineProps<{ task: Task; reviewOpen: boolean }>();
const emit = defineEmits<{ 'toggle-review': [] }>();
const workspace = useWorkspaceStore();
const runtime = useRuntimeStore();
const session = useSessionStore();
const review = useReviewStore();
const error = ref('');
const sending = ref(false);
const items = computed(() => session.itemsFor(props.task.id));
const repo = computed(() => workspace.repos.find((item) => item.id === props.task.repoId));

watch(
  () => props.task.id,
  async (taskId) => {
    error.value = '';
    try {
      await runtime.loadTaskEvents(taskId);
      await review.load(taskId);
    } catch (caught) {
      error.value = (caught as Error).message;
    }
  },
  { immediate: true },
);

async function send(prompt: string) {
  sending.value = true;
  error.value = '';
  try {
    const task = await api.prompt(props.task.id, prompt);
    workspace.updateTask(task);
  } catch (caught) {
    error.value = (caught as Error).message;
  } finally {
    sending.value = false;
  }
}

async function cancel() {
  try {
    workspace.updateTask(await api.cancel(props.task.id));
  } catch (caught) {
    error.value = (caught as Error).message;
  }
}

async function decide(reqId: string, choice: PermissionChoice) {
  try {
    await api.decide(reqId, choice);
  } catch (caught) {
    error.value = (caught as Error).message;
  }
}
</script>

<template>
  <section class="flex min-w-0 flex-1 flex-col bg-[var(--bg-canvas)]">
    <header class="flex h-11 shrink-0 items-center gap-2 border-b border-[var(--border-hairline)] px-5">
      <StatusDot :state="task.state" />
      <div class="min-w-0">
        <div class="truncate text-[13px] font-medium">{{ task.title }}</div>
      </div>
      <div class="ml-2 flex min-w-0 items-center gap-1 text-[11px] text-[var(--text-muted)]">
        <span class="truncate">{{ repo?.name }}</span>
        <span>·</span>
        <GitBranch :size="11" :stroke-width="1.5" />
        <span class="max-w-[180px] truncate">{{ task.branchName || task.execMode }}</span>
      </div>
      <div class="ml-auto flex items-center gap-1.5">
        <Button variant="ghost" size="sm" @click="emit('toggle-review')">
          <Columns2 :size="13" :stroke-width="1.5" />
          {{ reviewOpen ? '收起审查' : 'Diff / Verify' }}
        </Button>
        <Button variant="ghost" size="icon" title="更多">
          <MoreHorizontal :size="15" :stroke-width="1.5" />
        </Button>
      </div>
    </header>
    <div v-if="error" class="border-b border-[#F5C2CC] bg-[#FFF7F8] px-5 py-2 text-[12px] text-[#A61B3B]">
      {{ error }}
    </div>
    <Transcript :items="items" :task-id="task.id" @decide="decide" />
    <Composer :state="task.state" :busy="sending" @send="send" @cancel="cancel" />
  </section>
</template>
