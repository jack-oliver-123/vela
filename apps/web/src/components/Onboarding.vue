<script setup lang="ts">
import { FolderPlus, ShieldCheck } from 'lucide-vue-next';
import { ref } from 'vue';
import { useWorkspaceStore } from '../stores/workspace';
import Button from './ui/Button.vue';

const workspace = useWorkspaceStore();
const path = ref('');
const busy = ref(false);

async function addRepo() {
  if (!path.value.trim()) return;
  busy.value = true;
  try {
    await workspace.addRepo(path.value.trim());
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <div class="mx-auto mt-[12vh] w-full max-w-[620px] px-6">
    <div class="mb-8">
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
      <Button type="submit" variant="primary" size="lg" :disabled="busy || !path.trim()">
        {{ busy ? '检查中…' : '添加仓库' }}
      </Button>
    </form>
    <div v-if="workspace.error" class="mt-3 text-[13px] text-[var(--status-failed)]">
      {{ workspace.error }}
    </div>
    <div
      v-if="workspace.pendingRepo?.needsTrust"
      class="mt-6 rounded-xl border border-[var(--border-approval)] bg-[var(--bg-approval)] p-4"
    >
      <div class="flex items-start gap-3">
        <ShieldCheck class="mt-0.5 text-[var(--status-needs-you)]" :size="18" :stroke-width="1.5" />
        <div class="min-w-0 flex-1">
          <div class="text-[13px] font-medium">仓库配置需要首次信任</div>
          <p class="mt-1 text-[12px] leading-5 text-[var(--text-secondary)]">
            检测到 {{ workspace.pendingRepo.configPaths.join('、') }}。信任后配置哈希会锁定；后续配置变化将重新触发确认。
          </p>
          <code class="mt-2 block truncate text-[11px] text-[var(--text-muted)]">
            {{ workspace.pendingRepo.configHash }}
          </code>
          <Button class="mt-3" variant="approval" @click="workspace.trustPendingRepo()">
            已检查，信任此配置
          </Button>
        </div>
      </div>
    </div>
  </div>
</template>
