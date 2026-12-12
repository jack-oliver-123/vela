<script setup lang="ts">
import type { RepositoryConfigPreview } from '@vela/protocol';
import Button from './ui/Button.vue';

defineProps<{ preview: RepositoryConfigPreview }>();
const emit = defineEmits<{ trust: [] }>();
</script>

<template>
  <section class="space-y-2 rounded-xl border border-[var(--border-approval)] bg-[var(--bg-approval)] p-3 text-[12px]">
    <h3 class="text-[13px] font-medium">检查仓库配置</h3>
    <p class="break-all text-[var(--text-secondary)]">
      {{ preview.configPaths.join(' · ') || '配置文件已移除，请确认此变更。' }}
    </p>
    <div v-for="tier in (['fast', 'full'] as const)" :key="tier">
      <div class="font-medium">Verify {{ tier }}</div>
      <div v-for="step in preview.config.verify[tier]" :key="step.name" class="break-all">
        {{ step.name }} · {{ step.cwd || '.' }} · <code>{{ step.run }}</code>
        <span v-if="step.when?.length"> · {{ step.when.join(', ') }}</span>
      </div>
      <div v-if="!preview.config.verify[tier].length" class="text-[var(--text-secondary)]">无命令</div>
    </div>
    <p v-if="preview.ignoredKeys.length">本版不执行：{{ preview.ignoredKeys.join('、') }}</p>
    <details>
      <summary>隔离、共享与复制配置</summary>
      <pre class="max-h-40 overflow-auto whitespace-pre-wrap break-all">{{ JSON.stringify({ worktree: preview.config.worktree, ports: preview.config.isolation.ports, env: Object.keys(preview.config.isolation.env) }, null, 2) }}</pre>
    </details>
    <code class="block break-all text-[11px] text-[var(--text-secondary)]">{{ preview.configHash }}</code>
    <Button v-if="preview.needsTrust" type="button" variant="approval" @click="emit('trust')">已检查，信任此配置</Button>
  </section>
</template>
