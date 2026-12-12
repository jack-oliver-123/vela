<script setup lang="ts">
import { FolderPlus } from 'lucide-vue-next';
import { ref } from 'vue';
import { useWorkspaceStore } from '../stores/workspace';
import Button from './ui/Button.vue';
import ConfigPreview from './ConfigPreview.vue';

defineProps<{ embedded?: boolean }>();

const workspace = useWorkspaceStore();
const path = ref('');
const baseRef = ref('');
const busy = ref(false);

async function addRepo() {
  if (!path.value.trim()) return;
  busy.value = true;
  try {
    await workspace.addRepo(path.value.trim(), baseRef.value.trim() || undefined);
  } catch {
    return;
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <div class="mx-auto w-full max-w-[620px]" :class="embedded ? '' : 'mt-[12vh] px-6'">
    <div v-if="!embedded" class="mb-8">
      <div class="mb-3 flex size-9 items-center justify-center rounded-lg border border-[var(--border-hairline)] bg-[var(--bg-sidebar)]">
        <FolderPlus :size="17" :stroke-width="1.5" />
      </div>
      <h1 class="text-[22px] font-semibold tracking-[-0.02em]">添加一个本地仓库</h1>
      <p class="mt-2 max-w-[480px] text-[14px] leading-6 text-[var(--text-secondary)]">
        Vela 会在受管 Worktree 中运行外部 ACP Agent。首次打开配置会先展示将要执行的段，确认信任后才允许创建任务。
      </p>
    </div>
    <form class="flex gap-2" @submit.prevent="addRepo">
      <input
        v-model="path"
        class="h-9 min-w-0 flex-1 rounded-lg border border-[var(--border-hairline)] bg-white px-3 text-[13px] outline-none placeholder:text-[var(--text-muted)] focus:border-[#CFCBC3]"
        placeholder="C:\Code\your-repository"
        autocomplete="off"
      />
      <input v-model="baseRef" aria-label="默认基线" class="w-28 rounded-lg border border-[var(--border-hairline)] px-2 text-[13px]" placeholder="默认基线" />
      <Button type="submit" variant="primary" size="lg" :disabled="busy || !path.trim()">
        {{ busy ? '检查中…' : '添加仓库' }}
      </Button>
    </form>
    <div v-if="workspace.error" class="mt-3 text-[13px] text-[var(--status-failed)]">
      {{ workspace.error }}
    </div>
    <ConfigPreview
      v-if="workspace.pendingRepo?.needsTrust"
      class="mt-6" :preview="workspace.pendingRepo" @trust="workspace.trustPendingRepo()"
    />
  </div>
</template>
