<script setup lang="ts">
import { computed, reactive, ref } from 'vue';
import { elicitationFields, type EventPayloadMap, type JsonValue } from '@vela/protocol';
import { api } from '../lib/api';
import Button from './ui/Button.vue';

const props = defineProps<{ payload: EventPayloadMap['elicitation.request'] }>();
const fields = computed(() => elicitationFields(props.payload.schema));
const values = reactive<Record<string, string | string[]>>({});
const busy = ref(false);
const error = ref('');
const statusLabels = { answered: '已回答', cancelled: '已取消', timeout: '已超时', interrupted: '已中断' };

async function answer(cancelled = false) {
  busy.value = true;
  error.value = '';
  try {
    const answers: Record<string, JsonValue> = Object.create(null);
    for (const field of fields.value) {
      const value = Object.hasOwn(values, field.name) ? values[field.name] : undefined;
      if (value === undefined || value === '') {
        if (field.type === 'array' && field.required) answers[field.name] = [];
        continue;
      }
      answers[field.name] = field.type === 'boolean' ? value === 'true'
        : field.type === 'number' || field.type === 'integer' ? Number(value) : value;
    }
    await api.respond(props.payload.reqId, cancelled ? null : answers);
  } catch (caught) {
    error.value = (caught as Error).message;
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <div class="my-3 space-y-2 rounded-xl border border-[var(--border-approval)] bg-[var(--bg-approval)] p-3 text-[13px]">
    <div class="font-medium">Agent 需要补充信息</div>
    <p class="whitespace-pre-wrap text-[12px] text-[var(--text-secondary)]">{{ payload.prompt }}</p>
    <p v-if="payload.status" class="text-[12px] text-[var(--text-secondary)]">{{ statusLabels[payload.status] }}</p>
    <form v-else class="space-y-2" @submit.prevent="answer()">
      <label v-for="field in fields" :key="field.name" class="block text-[12px]">
        {{ field.label }}{{ field.required ? ' *' : '' }}
        <select v-if="field.options || field.type === 'boolean'" v-model="values[field.name]" :multiple="field.type === 'array'" :required="field.required" class="block w-full rounded-lg border border-[var(--border-hairline)] bg-white px-2 py-1">
          <option v-if="field.type !== 'array'" value="">请选择</option>
          <option v-for="option in (field.type === 'boolean' ? ['true', 'false'] : field.options)" :key="option" :value="option">{{ option }}</option>
        </select>
        <input v-else v-model="values[field.name]" :type="field.type === 'number' || field.type === 'integer' ? 'number' : 'text'" :step="field.type === 'number' ? 'any' : undefined" :required="field.required" class="block w-full rounded-lg border border-[var(--border-hairline)] bg-white px-2 py-1" />
      </label>
      <p v-if="error" class="text-[12px] text-[var(--status-failed)]">{{ error }}</p>
      <div class="flex gap-2">
        <Button type="submit" size="sm" variant="primary" :disabled="busy">回答</Button>
        <Button type="button" size="sm" :disabled="busy" @click="answer(true)">取消追问</Button>
      </div>
    </form>
  </div>
</template>
