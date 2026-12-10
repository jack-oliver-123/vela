<script setup lang="ts">
import { ArrowUp, Square } from 'lucide-vue-next';
import { nextTick, ref } from 'vue';
import type { TaskState } from '@vela/protocol';
import Button from './ui/Button.vue';

const props = defineProps<{ state: TaskState; busy?: boolean }>();
const emit = defineEmits<{ send: [prompt: string]; cancel: [] }>();
const text = ref('');
const textarea = ref<HTMLTextAreaElement | null>(null);

function resize() {
  const element = textarea.value;
  if (!element) return;
  element.style.height = 'auto';
  element.style.height = `${Math.min(element.scrollHeight, 160)}px`;
}

function send() {
  const value = text.value.trim();
  if (!value || props.busy) return;
  emit('send', value);
  text.value = '';
  void nextTick(resize);
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
    event.preventDefault();
    send();
  }
}
</script>

<template>
  <div class="px-6 pb-5 pt-2">
    <div class="mx-auto w-full max-w-[780px]">
      <div class="rounded-[14px] border border-[var(--border-hairline)] bg-white shadow-[0_4px_16px_rgba(31,30,28,0.06)] focus-within:border-[#D5D1C9]">
        <textarea
          ref="textarea"
          v-model="text"
          rows="1"
          class="block max-h-[160px] min-h-[48px] w-full resize-none bg-transparent px-3.5 py-3 text-[14px] leading-6 outline-none placeholder:text-[var(--text-muted)]"
          placeholder="描述要完成的任务，支持 @ 引用文件与 / 本地命令"
          @input="resize"
          @keydown="onKeydown"
        />
        <div class="flex items-center justify-between px-2.5 pb-2">
          <div class="text-[10px] text-[var(--text-muted)]">Ctrl/⌘ + Enter 发送 · Enter 换行</div>
          <div class="flex items-center gap-1.5">
            <Button
              v-if="state === 'WORKING'"
              variant="outline"
              size="sm"
              title="中断 Agent"
              @click="emit('cancel')"
            >
              <Square :size="11" :stroke-width="1.5" />
              停止
            </Button>
            <Button variant="primary" size="icon" :disabled="!text.trim() || busy" title="发送" @click="send">
              <ArrowUp :size="14" :stroke-width="1.8" />
            </Button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
