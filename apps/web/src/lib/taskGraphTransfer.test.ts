import { expect, test } from 'vitest';
import { exportTaskGraphDraft, importTaskGraphDraft, MAX_TRANSFER_BYTES } from './taskGraphTransfer';

const nodes = [
  { id: 'first', title: '审查😀', role: '工程师', dependsOn: [] },
  { id: 'second', title: '验收', role: '', dependsOn: ['first'] },
];
const pack = (items: unknown[]) => JSON.stringify({ version: 1, nodes: items });

test('round-trips drafts without bringing local or experimental fields along', () => {
  const exported = exportTaskGraphDraft([{ ...nodes[0], ...{ cwd: 'LOCAL_PRIVATE' } }, nodes[1]]);
  expect(JSON.parse(exported).version).toBe(1);
  expect(importTaskGraphDraft(exported)).toEqual(nodes);
  expect(exported).not.toContain('LOCAL_PRIVATE');
  expect(importTaskGraphDraft(exportTaskGraphDraft([]))).toEqual([]);
});

test('rejects bad JSON, unknown versions, extra fields, unsafe values, and oversized drafts', () => {
  for (const invalid of [
    '{', JSON.stringify({ version: 2, nodes }),
    JSON.stringify({ version: 1, nodes, run: 'exec' }),
    pack([{ ...nodes[0], command: 'script' }]),
    pack([{ ...nodes[0], id: 'bad\n' }]),
    pack([{ ...nodes[0], title: '\ud800' }]),
    pack([{ ...nodes[0], role: ['admin'] }]),
    pack([{ ...nodes[0], dependsOn: { first: true } }]),
    pack([{ ...nodes[0], title: '中'.repeat(161) }]),
    pack(Array.from({ length: 51 }, (_, index) => ({ ...nodes[0], id: String(index) }))),
    ' '.repeat(MAX_TRANSFER_BYTES + 1),
    '"'+ '中'.repeat(Math.ceil(MAX_TRANSFER_BYTES / 3))+'"',
  ]) {
    expect(() => importTaskGraphDraft(invalid)).toThrow();
  }
});

test('rejects duplicate IDs, duplicate dependencies, dangling links, and self-dependencies', () => {
  for (const invalid of [
    [...nodes, nodes[0]],
    [nodes[0], { ...nodes[1], dependsOn: ['first', 'first'] }],
    [nodes[1]],
    [{ ...nodes[0], dependsOn: ['first'] }],
  ]) {
    expect(() => importTaskGraphDraft(pack(invalid))).toThrow();
  }
});

test('allows an unfinished draft without claiming its graph is executable', () => {
  const unfinished = [
    { ...nodes[0], title: '', dependsOn: ['second'] },
    nodes[1],
  ];
  expect(importTaskGraphDraft(pack(unfinished))).toEqual(unfinished);
});
