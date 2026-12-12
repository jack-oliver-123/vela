<script setup lang="ts">
import { Columns2, GitBranch, MoreHorizontal } from 'lucide-vue-next';
import { computed, ref, watch } from 'vue';
import type { PermissionChoice, PromptRequest, Task } from '@vela/protocol';
import { api } from '../lib/api';
import { useReviewStore } from '../stores/review';
import { useSessionStore, type RenderItem } from '../stores/session';
import { useWorkspaceStore } from '../stores/workspace';
import Button from './ui/Button.vue';
import Modal from './ui/Modal.vue';
import ApprovalCard from './ApprovalCard.vue';
import Composer from './Composer.vue';
import StatusDot from './StatusDot.vue';
import Transcript from './Transcript.vue';

const props = defineProps<{ task: Task; reviewOpen: boolean }>();
const emit = defineEmits<{ 'toggle-review': [] }>();
const workspace = useWorkspaceStore();
const session = useSessionStore();
const review = useReviewStore();
const error = ref('');
const help = ref(false);
const details = ref(false);
const deleting = ref(false);
const sending = ref(new Set<string>());
const items = computed(() => session.itemsFor(props.task.id));
const pendingApprovals = computed(() => items.value.filter((item): item is Extract<RenderItem, { type: 'approval' }> => item.type === 'approval' && !item.decision &&
  item.payload.options.includes('allow_once')));
const transcript = computed(() => items.value.filter((item) => !(item.type === 'approval' && !item.decision && item.payload.options.includes('allow_once'))));
const repo = computed(() => workspace.repos.find((item) => item.id === props.task.repoId));

watch(() => props.task.id, () => {
  error.value = '';
  details.value = false;
  help.value = false;
});

async function remove() {
  if (deleting.value || !confirm(props.task.ownsWorktree
    ? '停止任务并移除受管 Worktree？保留分支和历史，未提交的改动会阻止删除。'
    : '停止任务并解除绑定？当前本地或外部工作目录将保留。')) return;
  deleting.value = true;
  try {
    await api.remove(props.task.id);
    details.value = false;
    await workspace.refresh();
  } catch (caught) {
    error.value = (caught as Error).message;
    details.value = false;
    await workspace.refresh();
  } finally {
    deleting.value = false;
  }
}

async function send(prompt: PromptRequest) {
  const taskId = props.task.id;
  sending.value.add(taskId);
  error.value = '';
  try {
    const task = await api.prompt(taskId, prompt);
    workspace.updateTask(task);
    if (props.reviewOpen && props.task.id === task.id) await review.load(task.id);
  } catch (caught) {
    if (taskId === props.task.id) error.value = (caught as Error).message;
  } finally {
    sending.value.delete(taskId);
  }
}

async function runCommand(name: string) {
  if (name === '/help') { help.value = !help.value; return; }
  if (!props.reviewOpen) emit('toggle-review');
  if (name === '/diff') { review.activeTab = 'diff'; await review.load(props.task.id); return; }
  if (name === '/verify fast' || name === '/verify full') {
    review.activeTab = 'verify';
    if (review.taskId !== props.task.id) await review.load(props.task.id);
    await review.verify(name === '/verify fast' ? 'fast' : 'full');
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
        <Button variant="ghost" size="icon" title="任务详情" @click="details = true">
          <MoreHorizontal :size="15" :stroke-width="1.5" />
        </Button>
      </div>
    </header>
    <Modal v-model:open="details" title="任务详情" :description="task.title">
      <dl class="grid grid-cols-[5rem_1fr] gap-2 break-all text-[12px]">
        <dt>工作目录</dt><dd>{{ task.worktreePath || repo?.rootPath }}</dd>
        <dt>来源</dt><dd>{{ task.execMode === 'local' ? 'Local' : task.ownsWorktree ? '受管 Worktree' : '外部 Worktree' }}</dd>
        <dt>基线</dt><dd>{{ task.baseRef }}</dd>
        <dt>权限</dt><dd>{{ task.sandboxTier }}</dd>
        <dt>槽位</dt><dd>{{ task.slot ?? '已释放' }}</dd>
        <dt>隔离端口</dt><dd><div v-for="(port, name) in task.ports" :key="name">{{ name }}: {{ port }}</div></dd>
      </dl>
      <div class="mt-4 flex justify-end gap-2">
        <Button size="sm" @click="details = false">关闭</Button>
        <Button size="sm" variant="danger" :disabled="deleting || task.state === 'WORKING' || task.state === 'VERIFYING'" @click="remove">结束并清理任务</Button>
      </div>
    </Modal>
    <div v-if="error" class="border-b border-[#F5C2CC] bg-[#FFF7F8] px-5 py-2 text-[12px] text-[#A61B3B]">
      {{ error }}
    </div>
    <div data-attention class="max-h-[36vh] shrink-0 overflow-y-auto px-6">
      <div v-if="pendingApprovals.length" class="mx-auto max-w-[780px]">
        <ApprovalCard v-for="item in pendingApprovals" :key="item.id" :payload="item.payload" @decide="decide(item.id, $event)" />
      </div>
    </div>
    <Transcript :items="transcript" :task-id="task.id" @decide="decide" />
    <p v-if="help" class="px-6 text-[12px] text-[var(--text-secondary)]">本地命令：/diff 打开变更；/verify fast 或 /verify full 启动仓库验收；/help 显示帮助。</p>
    <Composer :key="task.id" :task-id="task.id" :state="task.state" :busy="sending.has(task.id) || task.state === 'WORKING' || task.state === 'VERIFYING' || task.slot === null" @send="send" @cancel="cancel" @command="runCommand" />
  </section>
</template>
