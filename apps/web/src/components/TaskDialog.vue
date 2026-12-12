<script setup lang="ts">
import { ref, watch } from 'vue';
import type { AgentDiagnostics, RepositoryConfigPreview, SandboxTier, WorkspaceDiscovery } from '@vela/protocol';
import { useWorkspaceStore } from '../stores/workspace';
import { api } from '../lib/api';
import ConfigPreview from './ConfigPreview.vue';
import Button from './ui/Button.vue';
import Modal from './ui/Modal.vue';

const props = defineProps<{ open: boolean }>();
const emit = defineEmits<{ 'update:open': [value: boolean] }>();
const workspace = useWorkspaceStore();
const title = ref('');
const repoId = ref(workspace.repos[0]?.id ?? '');
const execMode = ref<'worktree' | 'local'>('worktree');
const sandboxTier = ref<SandboxTier>('workspaceWrite');
const busy = ref(false);
const error = ref('');
const baseRef = ref('');
const existingPath = ref('');
const worktrees = ref<WorkspaceDiscovery[]>([]);
const preview = ref<RepositoryConfigPreview | null>(null);
const diagnostics = ref<AgentDiagnostics | null>(null);
const inspecting = ref(false);

watch(() => props.open, (open) => {
  if (open) {
    diagnostics.value = null;
    if (!repoId.value) repoId.value = workspace.repos[0]?.id ?? '';
  }
});

watch(() => [props.open, repoId.value] as const, async ([open, id], _, onCleanup) => {
  let current = true;
  onCleanup(() => { current = false; });
  worktrees.value = [];
  preview.value = null;
  existingPath.value = '';
  baseRef.value = '';
  error.value = '';
  if (!open || !id) return;
  try {
    const [config, entries] = await Promise.all([api.config(id), api.worktrees(id)]);
    if (!current) return;
    preview.value = config;
    worktrees.value = entries;
  } catch (caught) {
    if (current) error.value = (caught as Error).message;
  }
});

async function trust() {
  const current = preview.value;
  if (!current) return;
  try {
    await api.trustRepo(current.repoId, current.configHash);
    const updated = await api.config(current.repoId);
    if (repoId.value === current.repoId) preview.value = updated;
  } catch (caught) {
    error.value = (caught as Error).message;
    if (repoId.value === current.repoId) preview.value = await api.config(current.repoId).catch(() => current);
  }
}

async function inspect() {
  inspecting.value = true;
  try {
    diagnostics.value = await api.agent();
  } catch (caught) {
    error.value = (caught as Error).message;
  } finally {
    inspecting.value = false;
  }
}

async function create() {
  if (!title.value.trim() || !repoId.value) return;
  busy.value = true;
  error.value = '';
  try {
    await workspace.createTask({
      repoId: repoId.value,
      title: title.value.trim(),
      execMode: execMode.value,
      sandboxTier: sandboxTier.value,
      baseRef: baseRef.value.trim() || undefined,
      existingWorktreePath: execMode.value === 'worktree' ? existingPath.value || undefined : undefined,
    });
    title.value = '';
    emit('update:open', false);
  } catch (caught) {
    error.value = (caught as Error).message;
    preview.value = await api.config(repoId.value).catch(() => preview.value);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <Modal
    :open="props.open"
    title="新建编码任务"
    description="默认创建短路径 Worktree；Local 模式会直接修改当前仓库。"
    @update:open="emit('update:open', $event)"
  >
    <form class="space-y-4" @submit.prevent="create">
      <label class="block">
        <span class="mb-1.5 block text-[12px] font-medium text-[var(--text-secondary)]">任务标题</span>
        <input
          v-model="title"
          class="h-9 w-full rounded-lg border border-[var(--border-hairline)] px-3 text-[13px] outline-none focus:border-[#CFCBC3]"
          placeholder="例如：实现仓储转出校验"
          autofocus
        />
      </label>
      <label class="block text-[12px]">
        任务基线（留空使用仓库默认值）
        <input v-model="baseRef" class="mt-1 block h-8 w-full rounded-lg border border-[var(--border-hairline)] px-2" :placeholder="workspace.repos.find((repo) => repo.id === repoId)?.defaultBaseRef" />
      </label>
      <label class="block">
        <span class="mb-1.5 block text-[12px] font-medium text-[var(--text-secondary)]">仓库</span>
        <select v-model="repoId" class="h-9 w-full rounded-lg border border-[var(--border-hairline)] bg-white px-2.5 text-[13px]">
          <option v-for="repo in workspace.repos" :key="repo.id" :value="repo.id">{{ repo.name }}</option>
        </select>
      </label>
      <div class="grid grid-cols-2 gap-3">
        <label class="block">
          <span class="mb-1.5 block text-[12px] font-medium text-[var(--text-secondary)]">执行模式</span>
          <select v-model="execMode" class="h-9 w-full rounded-lg border border-[var(--border-hairline)] bg-white px-2.5 text-[13px]">
            <option value="worktree">Worktree</option>
            <option value="local">Local</option>
          </select>
        </label>
        <label class="block">
          <span class="mb-1.5 block text-[12px] font-medium text-[var(--text-secondary)]">权限档位</span>
          <select v-model="sandboxTier" class="h-9 w-full rounded-lg border border-[var(--border-hairline)] bg-white px-2.5 text-[13px]">
            <option value="readOnly">readOnly</option>
            <option value="workspaceWrite">workspaceWrite</option>
            <option value="externalSandbox">externalSandbox</option>
          </select>
        </label>
      </div>
      <label v-if="execMode === 'worktree'" class="block text-[12px]">
        工作目录
        <select v-model="existingPath" class="mt-1 block h-8 w-full rounded-lg border border-[var(--border-hairline)] px-2">
          <option value="">新建受管 Worktree</option>
          <option v-for="entry in worktrees.filter((item) => item.ownership === 'external' && !item.bare && !item.taskId)" :key="entry.path" :value="entry.path">{{ entry.path }}</option>
        </select>
      </label>
      <p v-for="entry in worktrees.filter((item) => item.ownership === 'orphan' || item.ownership === 'missing')" :key="entry.path" class="break-all text-[12px] text-[var(--text-secondary)]">
        {{ entry.ownership === 'orphan' ? '未归属的 Worktree' : '工作区缺失' }}：{{ entry.path }}
      </p>
      <ConfigPreview v-if="preview?.needsTrust" :preview="preview" @trust="trust" />
      <div class="flex items-center gap-2 text-[12px] text-[var(--text-secondary)]">
        <Button type="button" :disabled="inspecting" @click="inspect">ACP 自检</Button>
        <span v-if="diagnostics">{{ diagnostics.protocolVersion ? `ACP v${diagnostics.protocolVersion} · ` : '' }}{{ diagnostics.reason }}
          <template v-if="diagnostics.available">会话恢复：{{ diagnostics.canRestore ? '支持' : '不支持' }}；系统提示：{{ diagnostics.systemPrompt ? '支持' : '不支持' }}。</template>
        </span>
      </div>
      <div v-if="error" class="text-[12px] text-[var(--status-failed)]">{{ error }}</div>
      <div class="flex justify-end gap-2 pt-1">
        <Button @click="emit('update:open', false)">取消</Button>
        <Button variant="primary" type="submit" :disabled="busy || inspecting || !title.trim() || !preview || preview.needsTrust || diagnostics?.writeApproval === 'unverified'">
          {{ busy ? '创建中…' : '创建任务' }}
        </Button>
      </div>
    </form>
  </Modal>
</template>
