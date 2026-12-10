<script setup lang="ts">
import {
  ArrowLeft,
  Check,
  Code2,
  CornerDownLeft,
  FileDiff,
  FolderGit2,
  Play,
  RotateCcw,
  X,
} from 'lucide-vue-next';
import { computed, ref, watch } from 'vue';
import type { Task } from '@vela/protocol';
import { api } from '../lib/api';
import { useReviewStore } from '../stores/review';
import { useRuntimeStore } from '../stores/runtime';
import { useWorkspaceStore } from '../stores/workspace';
import Button from './ui/Button.vue';

const props = defineProps<{ task: Task }>();
const emit = defineEmits<{ close: [] }>();
const review = useReviewStore();
const runtime = useRuntimeStore();
const workspace = useWorkspaceStore();
const tab = ref<'diff' | 'verify' | 'history'>('diff');
const selectedPath = ref('');
const commitMessage = ref('');
const sending = ref(false);
const error = ref('');

const files = computed(() => review.diff?.files ?? []);
const selectedFile = computed(() =>
  files.value.find((file) => file.path === selectedPath.value) ?? files.value[0],
);
const verifyEvents = computed(() =>
  runtime
    .eventsFor(props.task.id)
    .filter((event) => event.kind === 'verify.result')
    .slice(-12),
);

watch(
  () => props.task.id,
  async (taskId) => {
    selectedPath.value = '';
    await review.load(taskId);
  },
  { immediate: true },
);

function patchLines(patch: string) {
  return patch.split(/\r?\n/);
}

async function sendComments() {
  sending.value = true;
  error.value = '';
  try {
    await review.sendComments();
  } catch (caught) {
    error.value = (caught as Error).message;
  } finally {
    sending.value = false;
  }
}

async function verify(tier: 'fast' | 'full') {
  await review.verify(tier);
  const task = workspace.tasks.find((item) => item.id === props.task.id);
  if (task) workspace.updateTask(task);
}

async function rollback(id: string) {
  if (!confirm('回滚到该 Checkpoint？当前未提交改动会被覆盖。')) return;
  await review.rollback(id);
}

async function commit() {
  await review.commit(commitMessage.value.trim() || undefined);
  commitMessage.value = '';
}

async function openIde(ide: 'idea' | 'code') {
  try {
    await api.openIde(props.task.id, ide);
  } catch (caught) {
    error.value = (caught as Error).message;
  }
}
</script>

<template>
  <aside class="flex w-[44%] min-w-[420px] max-w-[720px] shrink-0 flex-col border-l border-[var(--border-hairline)] bg-[var(--bg-drawer)]">
    <header class="flex h-11 items-center gap-1 border-b border-[var(--border-hairline)] px-3">
      <button
        v-for="item in [
          { id: 'diff', label: 'Diff', icon: FileDiff },
          { id: 'verify', label: 'Verify', icon: Check },
          { id: 'history', label: 'History', icon: RotateCcw },
        ]"
        :key="item.id"
        class="flex h-7 items-center gap-1 rounded-md px-2 text-[12px] transition-colors duration-150"
        :class="tab === item.id ? 'bg-white text-[var(--text-primary)] shadow-[0_1px_0_rgba(31,30,28,0.04)]' : 'text-[var(--text-muted)] hover:text-[var(--text-secondary)]'"
        @click="tab = item.id as 'diff' | 'verify' | 'history'"
      >
        <component :is="item.icon" :size="12" :stroke-width="1.5" />
        {{ item.label }}
      </button>
      <div class="ml-auto flex items-center gap-1">
        <span class="tabular mr-1 text-[10px] text-[var(--text-muted)]">
          +{{ review.diff?.additions ?? 0 }} −{{ review.diff?.deletions ?? 0 }}
        </span>
        <Button variant="ghost" size="icon" title="收起" @click="emit('close')">
          <X :size="14" :stroke-width="1.5" />
        </Button>
      </div>
    </header>
    <div v-if="error" class="border-b border-[#F5C2CC] bg-[#FFF7F8] px-3 py-2 text-[11px] text-[#A61B3B]">{{ error }}</div>

    <template v-if="tab === 'diff'">
      <div class="flex min-h-0 flex-1">
        <div class="w-[190px] shrink-0 overflow-y-auto border-r border-[var(--border-hairline)] p-2 scrollbar-thin">
          <div v-if="!files.length" class="px-2 py-4 text-[11px] text-[var(--text-muted)]">暂无改动</div>
          <button
            v-for="file in files"
            :key="file.path"
            class="mb-0.5 flex w-full items-center gap-1.5 rounded-md px-2 py-1.5 text-left text-[11px]"
            :class="(selectedFile?.path === file.path) ? 'bg-white text-[var(--text-primary)]' : 'text-[var(--text-secondary)] hover:bg-white/60'"
            @click="selectedPath = file.path"
          >
            <span class="w-2 shrink-0 text-[10px] font-medium" :class="file.status === 'added' ? 'text-[var(--status-ready)]' : file.status === 'deleted' ? 'text-[var(--status-failed)]' : 'text-[var(--text-muted)]'">
              {{ file.status === 'added' ? 'A' : file.status === 'deleted' ? 'D' : file.status === 'renamed' ? 'R' : 'M' }}
            </span>
            <span class="min-w-0 flex-1 truncate">{{ file.path }}</span>
            <span class="tabular text-[9px] text-[var(--text-muted)]">+{{ file.additions }}</span>
          </button>
        </div>
        <div class="min-w-0 flex-1 overflow-auto scrollbar-thin">
          <div v-if="!selectedFile" class="p-5 text-[12px] text-[var(--text-muted)]">选择文件查看 Diff。</div>
          <div v-else>
            <div class="sticky top-0 z-10 flex items-center gap-2 border-b border-[var(--border-hairline)] bg-[var(--bg-drawer)] px-3 py-2 font-mono text-[11px]">
              <Code2 :size="12" :stroke-width="1.5" class="text-[var(--text-muted)]" />
              <span class="truncate">{{ selectedFile.path }}</span>
              <span v-if="selectedFile.truncated" class="ml-auto text-[10px] text-[var(--status-needs-you)]">已截断至 2000 行</span>
            </div>
            <div class="min-w-max pb-4 font-mono text-[12px] leading-[1.55]">
              <button
                v-for="(line, index) in patchLines(selectedFile.patch)"
                :key="index"
                class="group flex w-full min-w-full items-stretch text-left hover:bg-[#F5F4F1]"
                @click="review.addComment(selectedFile.path, index + 1, line)"
              >
                <span class="tabular w-10 shrink-0 select-none border-r border-[var(--border-hairline)] px-1.5 text-right text-[10px] text-[var(--text-muted)]">{{ index + 1 }}</span>
                <span
                  class="min-w-0 flex-1 whitespace-pre px-2"
                  :class="line.startsWith('+') && !line.startsWith('+++') ? 'bg-[#F0FAF4] text-[#17603A]' : line.startsWith('-') && !line.startsWith('---') ? 'bg-[#FFF4F5] text-[#9F1239]' : line.startsWith('@@') ? 'text-[var(--status-verifying)]' : 'text-[var(--text-primary)]'"
                >{{ line || ' ' }}</span>
                <span class="hidden w-6 items-center justify-center text-[var(--text-muted)] group-hover:flex">
                  <CornerDownLeft :size="10" />
                </span>
              </button>
            </div>
          </div>
        </div>
      </div>
      <div v-if="review.comments.length" class="border-t border-[var(--border-hairline)] bg-white/70 p-3">
        <div class="mb-2 flex items-center justify-between">
          <span class="text-[11px] font-medium">行级批注 · {{ review.commentCount }}</span>
          <button class="text-[10px] text-[var(--text-muted)] hover:text-[var(--text-primary)]" @click="review.comments = []">清空</button>
        </div>
        <div class="max-h-[170px] space-y-2 overflow-y-auto scrollbar-thin">
          <div v-for="comment in review.comments" :key="comment.id" class="rounded-lg border border-[var(--border-hairline)] bg-white p-2">
            <div class="flex items-center justify-between font-mono text-[10px] text-[var(--text-muted)]">
              <span>{{ comment.path }}:{{ comment.line }}</span>
              <button @click="review.removeComment(comment.id)"><X :size="10" /></button>
            </div>
            <pre class="mt-1 max-h-14 overflow-hidden whitespace-pre-wrap break-all text-[10px] leading-4 text-[var(--text-secondary)]">{{ comment.code }}</pre>
            <input
              v-model="comment.comment"
              class="mt-1.5 h-7 w-full rounded-md border border-[var(--border-hairline)] px-2 text-[11px] outline-none focus:border-[#CFCBC3]"
              placeholder="希望 Agent 怎么改？"
            />
          </div>
        </div>
        <Button
          variant="primary"
          size="sm"
          class="mt-2 w-full"
          :disabled="sending || review.commentCount === 0"
          @click="sendComments"
        >
          {{ sending ? '发送中…' : `${review.commentCount} 条意见 · 发送给 Agent` }}
        </Button>
      </div>
    </template>

    <template v-else-if="tab === 'verify'">
      <div class="min-h-0 flex-1 overflow-y-auto p-4 scrollbar-thin">
        <div class="flex gap-2">
          <Button size="sm" :disabled="task.state === 'VERIFYING'" @click="verify('fast')">
            <Play :size="11" :stroke-width="1.5" /> Fast
          </Button>
          <Button size="sm" :disabled="task.state === 'VERIFYING'" @click="verify('full')">
            <Play :size="11" :stroke-width="1.5" /> Full
          </Button>
        </div>
        <div v-if="!verifyEvents.length" class="mt-6 text-center text-[12px] text-[var(--text-muted)]">
          尚未运行验收命令。
        </div>
        <div v-for="event in verifyEvents" :key="event.seq" class="mt-3 rounded-lg border border-[var(--border-hairline)] bg-white p-3">
          <div class="flex items-center gap-2 text-[12px]">
            <Check v-if="event.kind === 'verify.result' && event.payload.status === 'passed'" :size="12" class="text-[var(--status-ready)]" />
            <X v-else-if="event.kind === 'verify.result'" :size="12" class="text-[var(--status-failed)]" />
            <span v-if="event.kind === 'verify.result'" class="font-medium">{{ event.payload.stepName }}</span>
            <span v-if="event.kind === 'verify.result'" class="tabular ml-auto text-[10px] text-[var(--text-muted)]">{{ event.payload.durationMs }}ms</span>
          </div>
          <pre v-if="event.kind === 'verify.result' && event.payload.logTail" class="mt-2 max-h-[260px] overflow-auto whitespace-pre-wrap rounded bg-[var(--bg-sidebar)] p-2 font-mono text-[10px] leading-5 text-[var(--text-secondary)]">{{ event.payload.logTail }}</pre>
        </div>
      </div>
    </template>

    <template v-else>
      <div class="min-h-0 flex-1 overflow-y-auto p-4 scrollbar-thin">
        <div class="text-[11px] font-medium text-[var(--text-secondary)]">Checkpoints</div>
        <div v-if="!review.checkpoints.length" class="mt-3 text-[12px] text-[var(--text-muted)]">每次发送 prompt 前会创建隐藏 Checkpoint。</div>
        <div v-for="checkpoint in review.checkpoints" :key="checkpoint.id" class="mt-2 flex items-center gap-2 rounded-lg border border-[var(--border-hairline)] bg-white px-3 py-2">
          <FolderGit2 :size="12" :stroke-width="1.5" class="text-[var(--text-muted)]" />
          <span class="text-[12px]">Turn {{ checkpoint.turnIndex }}</span>
          <span class="truncate text-[10px] text-[var(--text-muted)]">{{ checkpoint.summary }}</span>
          <Button class="ml-auto" variant="ghost" size="sm" @click="rollback(checkpoint.id)">
            <ArrowLeft :size="11" :stroke-width="1.5" /> 回滚
          </Button>
        </div>
        <div class="mt-6 border-t border-[var(--border-hairline)] pt-4">
          <div class="text-[11px] font-medium text-[var(--text-secondary)]">交付</div>
          <div class="mt-2 flex gap-2">
            <Button size="sm" @click="openIde('idea')">Open in IDEA</Button>
            <Button size="sm" @click="openIde('code')">Open in VS Code</Button>
          </div>
          <div class="mt-3 flex gap-2">
            <input
              v-model="commitMessage"
              class="h-8 min-w-0 flex-1 rounded-lg border border-[var(--border-hairline)] bg-white px-2.5 text-[12px] outline-none"
              placeholder="Commit message（可选）"
            />
            <Button size="sm" variant="primary" @click="commit">Commit</Button>
          </div>
        </div>
      </div>
    </template>
  </aside>
</template>
