<script setup lang="ts">
import { ref } from 'vue';
import type { SandboxTier } from '@vela/protocol';
import { useWorkspaceStore } from '../stores/workspace';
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
    });
    title.value = '';
    emit('update:open', false);
  } catch (caught) {
    error.value = (caught as Error).message;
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
      <div v-if="error" class="text-[12px] text-[var(--status-failed)]">{{ error }}</div>
      <div class="flex justify-end gap-2 pt-1">
        <Button @click="emit('update:open', false)">取消</Button>
        <Button variant="primary" type="submit" :disabled="busy || !title.trim()">
          {{ busy ? '创建中…' : '创建任务' }}
        </Button>
      </div>
    </form>
  </Modal>
</template>
