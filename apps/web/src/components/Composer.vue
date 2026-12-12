<script setup lang="ts">
import { ArrowUp, Square } from 'lucide-vue-next';
import { computed, nextTick, ref, watch } from 'vue';
import type { PromptAttachment, PromptRequest, TaskState } from '@vela/protocol';
import { api } from '../lib/api';
import Button from './ui/Button.vue';

const props = defineProps<{ taskId: string; state: TaskState; busy?: boolean }>();
const emit = defineEmits<{ send: [prompt: PromptRequest]; cancel: []; command: [name: string] }>();
const text = ref('');
const textarea = ref<HTMLTextAreaElement | null>(null);
const references = ref<string[]>([]);
const attachments = ref<PromptAttachment[]>([]);
const suggestions = ref<string[]>([]);
const error = ref('');
const selected = ref(0);
const commands = ['/diff', '/verify fast', '/verify full', '/help'];
const fileQuery = computed(() => /(?:^|\s)@([^\s@]*)$/.exec(text.value)?.[1]);
const localCommands = computed(() => text.value.startsWith('/') ? commands.filter((command) => command.startsWith(text.value)) : []);
const choices = computed(() => fileQuery.value !== undefined ? suggestions.value : localCommands.value);

watch(choices, () => { selected.value = 0; });
watch(() => [props.taskId, fileQuery.value] as const, ([taskId, query], _, onCleanup) => {
  suggestions.value = [];
  if (query === undefined) return;
  let current = true;
  const timer = window.setTimeout(async () => {
    try {
      const files = await api.findFiles(taskId, query);
      if (current) suggestions.value = files;
    } catch (caught) {
      if (current) error.value = (caught as Error).message;
    }
  }, 120);
  onCleanup(() => { current = false; window.clearTimeout(timer); });
});

function choose(value: string) {
  if (fileQuery.value === undefined) {
    text.value = value;
    send();
    return;
  }
  if (references.value.length >= 6 && !references.value.includes(value)) {
    error.value = '最多引用 6 个文件。';
    return;
  }
  if (!references.value.includes(value)) references.value.push(value);
  text.value = text.value.replace(/(^|\s)@[^\s@]*$/, '$1');
  textarea.value?.focus();
}

async function paste(event: ClipboardEvent) {
  const files = Array.from(event.clipboardData?.files ?? []);
  if (!files.length) return;
  event.preventDefault();
  error.value = '';
  for (const file of files) {
    const mimeType = file.type || (/\.(?:txt|md|log|csv|ya?ml|ts|js|java|vue|css|json)$/i.test(file.name) ? 'text/plain' : '');
    if (attachments.value.length >= 3 || !/^(?:text\/[a-z0-9.+-]+|application\/json|image\/(?:png|jpeg|webp|gif))$/.test(mimeType)
      || file.size > (mimeType.startsWith('image/') ? 384 * 1024 : 64 * 1024)) {
      error.value = '最多粘贴 3 个附件：UTF-8 文本 64 KiB 以内，图片 384 KiB 以内。';
      continue;
    }
    try {
      const data = await new Promise<string>((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(String(reader.result).split(',')[1] ?? '');
        reader.onerror = () => reject(reader.error);
        reader.readAsDataURL(file);
      });
      attachments.value.push({ name: file.name, mimeType, data });
    } catch (caught) {
      error.value = `无法读取附件：${(caught as Error).message}`;
    }
  }
}

function resize() {
  const element = textarea.value;
  if (!element) return;
  element.style.height = 'auto';
  element.style.height = `${Math.min(element.scrollHeight, 160)}px`;
}

function send() {
  const value = text.value.trim();
  if ((!value && !references.value.length && !attachments.value.length) || props.busy) return;
  if (value.startsWith('/')) {
    if (!commands.includes(value)) { error.value = '未知本地命令，输入 / 查看可用命令。'; return; }
    emit('command', value);
  } else {
    emit('send', { prompt: value, references: [...references.value], attachments: [...attachments.value] });
    references.value = [];
    attachments.value = [];
  }
  text.value = '';
  error.value = '';
  void nextTick(resize);
}

function onKeydown(event: KeyboardEvent) {
  if (event.isComposing) return;
  if (choices.value.length && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
    event.preventDefault();
    const direction = event.key === 'ArrowDown' ? 1 : -1;
    selected.value = (selected.value + direction + choices.value.length) % choices.value.length;
    return;
  }
  if (choices.value.length && event.key === 'Enter' && !event.ctrlKey && !event.metaKey && !event.shiftKey) {
    event.preventDefault();
    choose(choices.value[selected.value]!);
    return;
  }
  if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
    event.preventDefault();
    send();
  }
}
</script>

<template>
  <div class="px-6 pb-5 pt-2">
    <div class="mx-auto w-full max-w-[780px]">
      <div v-if="choices.length" class="mb-2 max-h-44 overflow-auto rounded-lg border border-[var(--border-hairline)] bg-white p-1">
        <button v-for="(choice, index) in choices" :key="choice" type="button" class="block w-full truncate rounded px-2 py-1 text-left text-[12px]" :class="{ 'bg-[var(--bg-subtle)]': index === selected }" @click="choose(choice)">{{ choice }}</button>
      </div>
      <div v-if="references.length || attachments.length" class="mb-2 flex flex-wrap gap-2">
        <button v-for="path in references" :key="path" type="button" class="rounded-lg bg-[var(--bg-subtle)] px-2 py-1 text-[11px]" @click="references = references.filter((item) => item !== path)">@{{ path }} ×</button>
        <button v-for="(file, index) in attachments" :key="index" type="button" class="rounded-lg bg-[var(--bg-subtle)] px-2 py-1 text-[11px]" @click="attachments.splice(index, 1)">{{ file.name }} ×</button>
      </div>
      <p v-if="error" class="mb-2 text-[12px] text-[var(--status-failed)]">{{ error }}</p>
      <div class="rounded-[14px] border border-[var(--border-hairline)] bg-white shadow-[0_4px_16px_rgba(31,30,28,0.06)] focus-within:border-[#D5D1C9]">
        <textarea
          ref="textarea"
          v-model="text"
          rows="1"
          class="block max-h-[160px] min-h-[48px] w-full resize-none bg-transparent px-3.5 py-3 text-[14px] leading-6 outline-none placeholder:text-[var(--text-muted)]"
          placeholder="描述要完成的任务，支持 @ 引用文件与 / 本地命令"
          @input="resize"
          @keydown="onKeydown"
          @paste="paste"
        />
        <div class="flex items-center justify-between px-2.5 pb-2">
          <div class="text-[10px] text-[var(--text-muted)]">Ctrl/⌘ + Enter 发送 · Enter 换行</div>
          <div class="flex items-center gap-1.5">
            <Button
              v-if="state === 'WORKING' || state === 'NEEDS_YOU'"
              variant="outline"
              size="sm"
              title="中断 Agent"
              @click="emit('cancel')"
            >
              <Square :size="11" :stroke-width="1.5" />
              停止
            </Button>
            <Button variant="primary" size="icon" :disabled="(!text.trim() && !references.length && !attachments.length) || busy" title="发送" @click="send">
              <ArrowUp :size="14" :stroke-width="1.8" />
            </Button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
