import { MAX_GRAPH_NODES, readTaskGraphDraft, type TaskGraphNode } from './taskGraphPlan';

export const MAX_TRANSFER_BYTES = 512 * 1024;
const NODE_FIELDS = ['id', 'title', 'role', 'dependsOn'];

function exactFields(value: unknown, expected: string[]): value is Record<string, unknown> {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return false;
  const keys = Object.keys(value);
  return keys.length === expected.length && expected.every((field) => Object.hasOwn(value, field));
}

export function exportTaskGraphDraft(nodes: readonly TaskGraphNode[]): string {
  return JSON.stringify({
    version: 1,
    nodes: nodes.map(({ id, title, role, dependsOn }) => ({ id, title, role, dependsOn })),
  }, null, 2);
}

export function importTaskGraphDraft(raw: string): TaskGraphNode[] {
  if (raw.length > MAX_TRANSFER_BYTES || new TextEncoder().encode(raw).length > MAX_TRANSFER_BYTES) {
    throw new Error('草稿 JSON 不能超过 512 KiB。');
  }
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    throw new Error('不是有效的 JSON，请检查后重试。');
  }
  if (!exactFields(value, ['version', 'nodes'])) {
    throw new Error('草稿只能包含 version 和 nodes。');
  }
  if (value.version !== 1) throw new Error('不支持此草稿版本。');
  if (!Array.isArray(value.nodes) || value.nodes.length > MAX_GRAPH_NODES) {
    throw new Error(`草稿最多包含 ${MAX_GRAPH_NODES} 个任务。`);
  }
  if (!value.nodes.every((node: unknown) => exactFields(node, NODE_FIELDS))) {
    throw new Error('每个任务必须且只能包含 id、title、role、dependsOn。');
  }
  const cleanId = (id: unknown) => typeof id === 'string' && !/[^A-Za-z0-9_.-]/.test(id);
  const scalarText = (text: unknown) => typeof text === 'string' && !/[\ud800-\udfff]/u.test(text);
  if (!value.nodes.every((node) => cleanId(node.id) && scalarText(node.title) && scalarText(node.role)
      && Array.isArray(node.dependsOn) && node.dependsOn.every(cleanId))) {
    throw new Error('任务 ID 或文本格式不合法。');
  }
  try {
    return readTaskGraphDraft(JSON.stringify(value.nodes));
  } catch {
    throw new Error('任务字段或依赖不合法，请检查 ID、字段长度和依赖引用。');
  }
}
