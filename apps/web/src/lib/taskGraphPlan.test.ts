import { expect, test } from 'vitest';
import {
  addTaskGraphNode,
  emptyGraphNode,
  formatTaskGraphPlan,
  normalizeTaskGraph,
  readTaskGraphDraft,
  removeTaskGraphNode,
  taskGraphStorageKey,
  validateTaskGraphPreview,
  type TaskGraphNode,
} from './taskGraphPlan';

const plan: TaskGraphNode[] = [
  { ...emptyGraphNode('task-1'), title: ' 界面 ', role: ' 前端 ' },
  { ...emptyGraphNode('task-2'), title: '数据', role: '后端' },
  { ...emptyGraphNode('task-3'), title: '验收', dependsOn:['task-1', 'task-2'] },
];

test('loads an unfinished draft independently per project and removes all incident references', () => {
  expect(taskGraphStorageKey('local', 'workspace/a')).not.toBe(taskGraphStorageKey('local', 'workspace:b'));
  expect(taskGraphStorageKey('wsl', 'same-repo')).not.toBe(taskGraphStorageKey('local', 'same-repo'));
  expect(readTaskGraphDraft(null)).toEqual([emptyGraphNode('task-1')]);
  expect(readTaskGraphDraft(JSON.stringify(plan))).toEqual(plan);
  expect(() => readTaskGraphDraft('[{"id": "broken"}]')).toThrow();
  expect(() => readTaskGraphDraft(JSON.stringify([{...plan[0], dependsOn:['missing']}]))).toThrow();
  const rest = removeTaskGraphNode(plan, 'task-1');
  expect(rest[1].dependsOn).toEqual(['task-2']);
  expect(addTaskGraphNode(rest)).toEqual([...rest, emptyGraphNode('task-1')]);
});

test('accepts only complete response layers that contain unique known IDs and honor dependencies', () => {
  const nodes = normalizeTaskGraph(plan);
  expect(nodes[0]).toMatchObject({title:'界面',role:'前端'});
  expect(validateTaskGraphPreview({ layers:[['task-1','task-2'], ['task-3']] }, nodes).layers).toHaveLength(2);
  for (const layers of [
    [['task-1', 'task-2', 'task-3']], // conflicting dependency in the same layer
    [['task-3'], ['task-1', 'task-2']], // dependent appears first
    [['task-1', 'task-1', 'task-2'], ['task-3']], // duplicate ID
    [['task-1', 'unknown'], ['task-3']], // unknown ID
    [['task-1', 'task-2']], // incomplete
  ]) expect(() => validateTaskGraphPreview({layers},nodes)).toThrow();
});

test('formats a human plan without internal IDs and marks that nothing started', () => {
  const result = formatTaskGraphPlan(normalizeTaskGraph(plan), {layers:[['task-1', 'task-2'],['task-3']]});
  expect(result).toContain('仅预览，未启动');
  expect(result).toContain('界面（前端）');
  expect(result).toContain('等待：界面、数据');
  expect(result).not.toContain('task-1');
});
