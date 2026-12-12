<script setup lang="ts">
import { Check, ChevronRight, LoaderCircle, UserRound, Wrench, X } from 'lucide-vue-next';
import { computed, nextTick, onMounted, ref, watch } from 'vue';
import { useVirtualizer } from '@tanstack/vue-virtual';
import type { PermissionChoice } from '@vela/protocol';
import type { RenderItem } from '../stores/session';
import ApprovalCard from './ApprovalCard.vue';
import ElicitationCard from './ElicitationCard.vue';

const props = defineProps<{ items: RenderItem[]; taskId: string }>();
const emit = defineEmits<{ decide: [reqId: string, choice: PermissionChoice] }>();
const scroller = ref<HTMLElement | null>(null);
const expanded = ref(new Set<string>());
const pinned = ref(true);
const virtual = computed(() => props.items.length > 40);
const virtualizer = useVirtualizer(computed(() => ({
  enabled: virtual.value,
  count: props.items.length,
  getScrollElement: () => scroller.value,
  estimateSize: () => 72,
  getItemKey: (index: number) => props.items[index]?.id ?? index,
  overscan: 8,
})));
const virtualItems = computed(() => virtualizer.value.getVirtualItems());
const rendered = computed(() => virtual.value
  ? virtualItems.value.map((row) => ({ item: props.items[row.index]!, index: row.index, offset: row.start }))
  : props.items.map((item, index) => ({ item, index, offset: 0 })));

function measure(element: unknown) {
  if (element instanceof HTMLElement && virtual.value) virtualizer.value.measureElement(element);
}

function toggle(id: string) {
  const next = new Set(expanded.value);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  expanded.value = next;
}

function onScroll() {
  const element = scroller.value;
  if (!element) return;
  pinned.value = element.scrollHeight - element.scrollTop - element.clientHeight < 48;
}

function scrollToBottom() {
  const element = scroller.value;
  if (element) element.scrollTop = element.scrollHeight;
}

watch(
  () => props.items,
  () => {
    if (pinned.value) void nextTick(scrollToBottom);
  },
);
onMounted(scrollToBottom);
watch(() => props.taskId, () => {
  expanded.value = new Set();
  pinned.value = true;
  virtualizer.value.measure();
  void nextTick(scrollToBottom);
});
</script>

<template>
  <div ref="scroller" class="min-h-0 flex-1 overflow-y-auto px-6 scrollbar-thin" @scroll="onScroll">
    <div class="mx-auto w-full max-w-[780px] py-5">
      <div v-if="!items.length" class="py-20 text-center text-[13px] leading-6 text-[var(--text-muted)]">
        任务已建立。给 Agent 一个明确目标，或输入 <code class="rounded bg-[var(--bg-subtle)] px-1">/</code> 查看本地命令。
      </div>
      <div :class="{ relative: virtual }" :style="virtual ? { height: `${virtualizer.getTotalSize()}px` } : undefined">
      <div v-for="{ item, index, offset } in rendered" :key="item.id" :ref="measure" :data-index="index"
        class="flow-root" :class="{ 'absolute inset-x-0 top-0': virtual }" :style="virtual ? { transform: `translateY(${offset}px)` } : undefined">
        <div v-if="item.type === 'message'" class="my-3" :class="item.role === 'user' ? 'flex justify-end' : ''">
          <div v-if="item.role === 'user'" class="max-w-[82%] rounded-xl bg-[var(--bg-subtle)] px-3.5 py-2.5 text-[14px] leading-[1.65] whitespace-pre-wrap">
            {{ item.text }}
          </div>
          <div v-else-if="item.role === 'system'" class="rounded-lg border border-[#F5C2CC] bg-[#FFF7F8] px-3 py-2 text-[12px] leading-5 text-[#A61B3B] whitespace-pre-wrap">
            {{ item.text }}
          </div>
          <div v-else class="flex gap-2.5">
            <div class="mt-0.5 flex size-6 shrink-0 items-center justify-center rounded-md bg-[var(--bg-subtle)] text-[var(--text-secondary)]">
              <span class="text-[11px] font-semibold">V</span>
            </div>
            <div class="min-w-0 flex-1 whitespace-pre-wrap text-[14px] leading-[1.65]">
              {{ item.text }}
            </div>
          </div>
        </div>

        <div v-else-if="item.type === 'tool'" class="my-1">
          <button class="group flex w-full items-center gap-1.5 py-1 text-left text-[12px] text-[var(--text-muted)] hover:text-[var(--text-secondary)]" @click="toggle(item.id)">
            <ChevronRight :size="12" :stroke-width="1.5" class="transition-transform duration-150" :class="{ 'rotate-90': expanded.has(item.id) }" />
            <Wrench :size="12" :stroke-width="1.5" />
            <span class="truncate">{{ item.summary }}</span>
            <span class="tabular">· {{ item.durationMs == null ? '运行中' : `${item.durationMs}ms` }}</span>
            <LoaderCircle v-if="item.status === 'running'" :size="11" class="animate-spin" />
            <Check v-else-if="item.status === 'completed'" :size="11" />
            <X v-else :size="11" class="text-[var(--status-failed)]" />
          </button>
          <div v-if="expanded.has(item.id)" class="ml-[18px] border-l border-[var(--border-hairline)] pl-3 pb-2">
            <pre v-if="item.argsPreview" class="mt-1 whitespace-pre-wrap break-words font-mono text-[11px] leading-5 text-[var(--text-muted)]">{{ item.argsPreview }}</pre>
            <pre v-if="item.outputPreview" class="mt-2 max-h-[240px] overflow-auto whitespace-pre-wrap break-words rounded-md bg-[var(--bg-sidebar)] p-2 font-mono text-[11px] leading-5 text-[var(--text-secondary)]">{{ item.outputPreview }}</pre>
          </div>
        </div>

        <ApprovalCard
          v-else-if="item.type === 'approval' && !item.decision"
          :payload="item.payload"
          @decide="emit('decide', item.id, $event)"
        />
        <div v-else-if="item.type === 'approval' && item.decision" class="my-2 text-[11px] text-[var(--text-muted)]">
          审批结果：{{ item.decision.decision }} · {{ item.decision.decidedBy }} · 规则：{{ item.payload.ruleName }} · {{ item.payload.reason }}
        </div>

        <ElicitationCard v-else-if="item.type === 'elicitation'" :payload="item.payload" />

        <div v-else-if="item.type === 'verify'" class="my-1 flex items-center gap-2 text-[12px]" :class="item.payload.status === 'failed' ? 'text-[var(--status-failed)]' : 'text-[var(--text-muted)]'">
          <LoaderCircle v-if="item.payload.status === 'running'" :size="12" class="animate-spin" />
          <Check v-else-if="item.payload.status !== 'failed'" :size="12" />
          <X v-else :size="12" />
          <span>{{ item.payload.stepName }}</span>
          <span class="tabular">· {{ item.payload.durationMs }}ms · {{ item.payload.status }}</span>
        </div>
      </div>
      </div>
    </div>
  </div>
</template>
