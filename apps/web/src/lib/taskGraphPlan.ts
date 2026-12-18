export interface TaskGraphNode {
  id: string;
  title: string;
  role: string;
  dependsOn: string[];
}

export interface TaskGraphPreview {
  layers: string[][];
}

export const MAX_GRAPH_NODES = 50;
const NODE_ID = /^[A-Za-z0-9_.-]{1,64}$/;
const characters = (value: string) => [...value].length;
export const emptyGraphNode = (id: string): TaskGraphNode => ({ id, title: '', role: '', dependsOn: [] });

export function taskGraphStorageKey(storageScope: string, repoId: string): string {
  return `vela.ade.task-graph:v1:${JSON.stringify([storageScope, repoId])}`;
}

export function addTaskGraphNode(nodes: readonly TaskGraphNode[]): TaskGraphNode[] {
  const ids = new Set(nodes.map(({ id }) => id));
  if (nodes.length >= MAX_GRAPH_NODES) return [...nodes];
  let index = 1;
  while (ids.has(`task-${index}`)) index++;
  return [...nodes, emptyGraphNode(`task-${index}`)];
}

export function removeTaskGraphNode(nodes: readonly TaskGraphNode[], id: string): TaskGraphNode[] {
  return nodes.filter((node) => node.id !== id).map((node) => ({
    ...node, dependsOn: node.dependsOn.filter((dependency) => dependency !== id),
  }));
}

export function normalizeTaskGraph(nodes: readonly TaskGraphNode[]): TaskGraphNode[] {
  return nodes.map((node) => ({...node, title: node.title.trim(), role: node.role.trim()}));
}

export function readTaskGraphDraft(raw: string | null): TaskGraphNode[] {
  if (raw === null) return [emptyGraphNode('task-1')];
  const data: unknown = JSON.parse(raw);
  if (!Array.isArray(data) || data.length > MAX_GRAPH_NODES) throw new Error('Invalid task graph draft');
  const ids = new Set<string>();
  const nodes = data.map((item): TaskGraphNode => {
    if (item === null || typeof item !== 'object' ||
        typeof item.id !== 'string' || !NODE_ID.test(item.id) || ids.has(item.id) ||
        typeof item.title !== 'string' || characters(item.title) > 160 ||
        typeof item.role !== 'string' || characters(item.role) > 64 ||
        !Array.isArray(item.dependsOn) || item.dependsOn.length > MAX_GRAPH_NODES ||
        !item.dependsOn.every((dependency: unknown) => typeof dependency === 'string' && NODE_ID.test(dependency)) ||
        new Set(item.dependsOn).size !== item.dependsOn.length) {
      throw new Error('Invalid task graph draft');
    }
    ids.add(item.id);
    return {id:item.id, title:item.title, role:item.role, dependsOn:item.dependsOn as string[]};
  });
  if (nodes.some((node) => node.dependsOn.some((id) => id === node.id || !ids.has(id)))) {
    throw new Error('Invalid task graph dependencies');
  }
  return nodes;
}

export function validateTaskGraphPreview(value: unknown, nodes: readonly TaskGraphNode[]): TaskGraphPreview {
  const raw = value && typeof value === 'object' && 'layers' in value ? value.layers : null;
  if (!Array.isArray(raw) || raw.length < 1 || raw.length > nodes.length) throw new Error('校验返回了无效分层。');
  const byId = new Map(nodes.map((node) => [node.id, node]));
  const visited = new Set<string>();
  const layers = raw.map((layer): string[] => {
    if (!Array.isArray(layer) || !layer.length || layer.length > nodes.length ||
        !layer.every((id) => typeof id === 'string' && byId.has(id) && !visited.has(id) &&
          byId.get(id)!.dependsOn.every((dependency) => visited.has(dependency))) ||
        new Set(layer).size !== layer.length) {
      throw new Error('校验返回了无效分层。');
    }
    for (const id of layer as string[]) visited.add(id);
    return layer as string[];
  });
  if (visited.size !== nodes.length) throw new Error('校验返回了不完整的分层。');
  return { layers };
}

export function formatTaskGraphPlan(nodes: readonly TaskGraphNode[], { layers }: TaskGraphPreview): string {
  const byId = new Map(nodes.map((node) => [node.id, node]));
  return ['团队依赖计划（仅预览，未启动）', ...layers.map((layer, index) => [
    `第 ${index + 1} 层`,
    ...layer.flatMap((id) => {
      const node = byId.get(id);
      if (!node) return [];
      return [
        `- ${node.title}${node.role ? `（${node.role}）` : ''}`,
        ...(node.dependsOn.length ? [`  等待：${node.dependsOn.map((dependency) => byId.get(dependency)?.title ?? dependency).join('、')}`] : []),
      ];
    }),
  ].join('\n'))].join('\n\n');
}
