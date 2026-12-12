<script setup lang="ts">
import { FolderOpen, Minus, PanelLeftOpen, Plus, RotateCw, Square, X } from 'lucide-vue-next';
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import ChatPanel from './components/ChatPanel.vue';
import Onboarding from './components/Onboarding.vue';
import ReviewPanel from './components/ReviewPanel.vue';
import Sidebar from './components/Sidebar.vue';
import TaskDialog from './components/TaskDialog.vue';
import Button from './components/ui/Button.vue';
import Modal from './components/ui/Modal.vue';
import { bootstrapAuth } from './lib/auth';
import { createCommandRegistry } from './lib/commands';
import { useRuntimeStore } from './stores/runtime';
import { useWorkspaceStore } from './stores/workspace';

const workspace = useWorkspaceStore();
const runtime = useRuntimeStore();
const desktop = window.velaDesktop;
const sidebarCollapsed = ref(false);
const reviewOpen = ref(localStorage.getItem('vela:review-open') !== 'false');
const taskDialogOpen = ref(false);
const repoDialogOpen = ref(false);
const paletteOpen = ref(false);
const paletteQuery = ref('');
const paletteIndex = ref(0);
const authState = ref<'pending' | 'ready' | 'failed'>('pending');
const authError = ref('');

const activeTask = computed(() => workspace.activeTask);
const activeRepo = computed(() =>
  workspace.repos.find((repo) => repo.id === activeTask.value?.repoId),
);

function toggleSidebar() {
  sidebarCollapsed.value = !sidebarCollapsed.value;
}

function toggleReview() {
  reviewOpen.value = !reviewOpen.value;
  localStorage.setItem('vela:review-open', String(reviewOpen.value));
}

const commands = createCommandRegistry({
  'layout.toggleSidebar': toggleSidebar,
  'layout.toggleReview': toggleReview,
  'palette.open': () => { paletteQuery.value = ''; paletteIndex.value = 0; paletteOpen.value = true; },
  'task.new': () => { taskDialogOpen.value = true; },
  'repository.add': () => { repoDialogOpen.value = true; },
  'notifications.toggle': () => { void runtime.toggleNotifications().catch((error: Error) => { runtime.error = error.message; }); },
});

function desktopShortcut(event: Event) {
  const action = (event as CustomEvent).detail;
  if (action === 'palette.open' || action === 'layout.toggleSidebar' || action === 'layout.toggleReview') {
    commands.execute(action);
  }
}

function windowAction(action: Parameters<NonNullable<Window['velaDesktop']>>[0]) {
  void desktop?.(action).catch((error) => { runtime.error = `桌面操作失败：${error}`; });
}

if (desktop) watch(() => workspace.needsYou.length > 0, (active) => windowAction(active ? 'attention' : 'clear'), { immediate: true });

const paletteChoices = computed(() => ([
  { id: 'task.new', label: '新建任务' },
  { id: 'repository.add', label: '添加或配置仓库' },
  { id: 'layout.toggleSidebar', label: '切换侧栏 · Ctrl+B' },
  { id: 'layout.toggleReview', label: '切换审查抽屉 · Ctrl+\\' },
  { id: 'notifications.toggle', label: `${runtime.notifications ? '关闭' : '开启'}${desktop ? '桌面' : '浏览器'}通知` },
] as const).filter((entry) => entry.label.toLowerCase().includes(paletteQuery.value.trim().toLowerCase())));

function executePalette(id: typeof paletteChoices.value[number]['id']) {
  paletteOpen.value = false;
  commands.execute(id);
}

function paletteKey(event: KeyboardEvent) {
  const length = paletteChoices.value.length;
  if (!length || event.isComposing) return;
  if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
    event.preventDefault();
    paletteIndex.value = (paletteIndex.value + (event.key === 'ArrowDown' ? 1 : -1) + length) % length;
  } else if (event.key === 'Enter') {
    event.preventDefault();
    executePalette(paletteChoices.value[paletteIndex.value]!.id);
  }
}

let mounted = false;
onMounted(async () => {
  mounted = true;
  window.addEventListener('keydown', commands.onKeydown);
  if (desktop) window.addEventListener('vela:shortcut', desktopShortcut);
  window.addEventListener('offline', runtime.pauseOffline);
  window.addEventListener('online', runtime.resumeOnline);
  await startSession();
});
onBeforeUnmount(() => {
  mounted = false;
  window.removeEventListener('keydown', commands.onKeydown);
  window.removeEventListener('vela:shortcut', desktopShortcut);
  window.removeEventListener('offline', runtime.pauseOffline);
  window.removeEventListener('online', runtime.resumeOnline);
  runtime.disconnect();
});

async function startSession() {
  authState.value = 'pending';
  authError.value = '';
  try {
    await bootstrapAuth();
  } catch (error) {
    authError.value = (error as Error).message;
    authState.value = 'failed';
    return;
  }
  authState.value = 'ready';
  await workspace.refresh();
  if (mounted) void runtime.connect();
}
</script>

<template>
  <div
    v-if="authState === 'ready'"
    class="flex h-full min-h-0 overflow-hidden bg-[var(--bg-canvas)] text-[var(--text-primary)]"
  >
    <Sidebar
      v-if="!sidebarCollapsed"
      @collapse="commands.execute('layout.toggleSidebar')"
      @create="taskDialogOpen = true"
    />
    <main class="flex min-w-0 flex-1 flex-col">
      <header class="flex h-11 shrink-0 items-center gap-2 border-b border-[var(--border-hairline)] px-3" :class="{ 'pr-36': desktop }">
        <Button
          v-if="sidebarCollapsed"
          variant="ghost"
          size="icon"
          title="展开侧栏 (Ctrl+B)"
          @click="commands.execute('layout.toggleSidebar')"
        >
          <PanelLeftOpen :size="15" :stroke-width="1.5" />
        </Button>
        <div
          class="flex h-full min-w-0 flex-1 select-none items-center gap-1.5 text-[12px] text-[var(--text-secondary)]"
          @mousedown.left="desktop && windowAction($event.detail === 2 ? 'maximize' : 'drag')"
        >
          <FolderOpen :size="13" :stroke-width="1.5" class="text-[var(--text-muted)]" />
          <span class="max-w-[240px] truncate">{{ activeRepo?.name || 'Vela' }}</span>
          <span v-if="activeTask" class="text-[var(--text-muted)]">/</span>
          <span v-if="activeTask" class="max-w-[280px] truncate">{{ activeTask.title }}</span>
        </div>
        <div class="ml-auto flex items-center gap-2">
          <Button variant="ghost" size="sm" title="命令面板 (Ctrl+K)" @click="commands.execute('palette.open')">命令</Button>
          <Button v-if="workspace.repos.length" variant="ghost" size="sm" @click="repoDialogOpen = true">添加或配置仓库</Button>
          <button
            class="flex h-7 items-center gap-1.5 rounded-md px-2 text-[11px] text-[var(--text-muted)] hover:bg-[var(--bg-subtle)]"
            :title="runtime.health ? `pid ${runtime.health.pid} · port ${runtime.health.port}` : 'velad 未连接'"
            @click="runtime.refreshHealth()"
          >
            <span
              class="size-1.5 rounded-full"
              :style="{ backgroundColor: runtime.connected ? 'var(--status-ready)' : 'var(--status-needs-you)' }"
            />
            {{ runtime.connected ? 'velad connected' : runtime.reconnecting ? '正在重连…' : 'offline' }}
            <RotateCw :size="10" :stroke-width="1.5" />
          </button>
        </div>
      </header>

      <div
        v-if="runtime.error || workspace.error"
        class="shrink-0 border-b border-[#F5C2CC] bg-[#FFF7F8] px-4 py-2 text-[12px] text-[#A61B3B]"
      >
        {{ runtime.error || workspace.error }}
      </div>

      <Onboarding v-if="!workspace.repos.length && !workspace.loading" />
      <div v-else-if="workspace.loading && !workspace.tasks.length" class="flex flex-1 items-center justify-center text-[12px] text-[var(--text-muted)]">
        正在读取本地工作区…
      </div>
      <div v-else-if="!activeTask" class="flex flex-1 flex-col items-center justify-center px-6 text-center">
        <img src="/icons/icon-64.png" alt="" class="mb-4 size-10 rounded-xl opacity-80" />
        <h2 class="text-[17px] font-semibold">准备开始一个任务</h2>
        <p class="mt-2 max-w-[440px] text-[13px] leading-6 text-[var(--text-secondary)]">
          Vela 会创建隔离 Worktree，把全部 ACP 输出归一化为可续传事件；你只需审查 Diff、审批风险操作并交付。
        </p>
        <Button variant="primary" size="lg" class="mt-4" @click="taskDialogOpen = true">
          <Plus :size="14" :stroke-width="1.5" /> 新建任务
        </Button>
      </div>
      <div v-else class="flex min-h-0 flex-1">
        <ChatPanel
          :task="activeTask"
          :review-open="reviewOpen"
          @toggle-review="commands.execute('layout.toggleReview')"
        />
        <ReviewPanel
          v-if="reviewOpen"
          :task="activeTask"
          @close="commands.execute('layout.toggleReview')"
        />
      </div>
    </main>
    <TaskDialog v-model:open="taskDialogOpen" />
    <Modal v-model:open="repoDialogOpen" title="添加或配置仓库" description="输入本机 Git 路径。已有仓库可以在这里更新默认基线或重新信任配置。">
      <Onboarding embedded />
    </Modal>
    <Modal v-model:open="paletteOpen" title="命令面板" description="用方向键选择，Enter 执行，Esc 关闭。">
      <input v-model="paletteQuery" autofocus aria-label="搜索命令" placeholder="搜索命令" class="h-8 w-full rounded-lg border border-[var(--border-hairline)] px-2 text-[13px]" @input="paletteIndex = 0" @keydown="paletteKey" />
      <button v-for="(entry, index) in paletteChoices" :key="entry.id" type="button" class="mt-1 block w-full rounded-lg px-2 py-1.5 text-left text-[13px]" :class="{ 'bg-[var(--bg-subtle)]': paletteIndex === index }" @click="executePalette(entry.id)">{{ entry.label }}</button>
      <p v-if="!paletteChoices.length" class="mt-2 text-[12px] text-[var(--text-secondary)]">没有匹配的命令。</p>
    </Modal>
  </div>
  <div
    v-else
    class="flex h-full flex-col items-center justify-center gap-3 px-6 text-center bg-[var(--bg-canvas)] text-[var(--text-primary)]"
  >
    <template v-if="authState === 'failed'">
      <h2 class="text-[15px] font-semibold">无法获取本地授权</h2>
      <p class="max-w-[460px] text-[12px] leading-5 text-[var(--text-secondary)]">
        {{ authError }}
      </p>
      <Button variant="primary" size="md" @click="startSession">重试</Button>
      <p class="text-[11px] text-[var(--text-muted)]">
        请先在终端运行 vela start，然后重试或刷新页面。
      </p>
    </template>
    <p v-else class="text-[12px] text-[var(--text-muted)]">正在获取本地授权…</p>
  </div>
  <div v-if="desktop" class="fixed right-0 top-0 flex h-11 items-center" aria-label="窗口控制">
    <Button variant="ghost" class="h-full w-11 rounded-none" title="最小化" aria-label="最小化" @click="windowAction('minimize')"><Minus :size="15" :stroke-width="1.5" /></Button>
    <Button variant="ghost" class="h-full w-11 rounded-none" title="最大化或还原" aria-label="最大化或还原" @click="windowAction('maximize')"><Square :size="12" :stroke-width="1.5" /></Button>
    <Button variant="ghost" class="h-full w-11 rounded-none hover:bg-[var(--status-failed)] hover:text-[var(--bg-canvas)]" title="隐藏到托盘" aria-label="隐藏到托盘" @click="windowAction('hide')"><X :size="16" :stroke-width="1.5" /></Button>
  </div>
</template>
