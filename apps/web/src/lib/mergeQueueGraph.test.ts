import { describe, expect, it } from 'vitest';
import { buildMergeQueueGraph, summarizeMergeQueue } from './mergeQueueGraph';
import type { MergeQueueEntry, MergeQueueSnapshot } from './types';

function entry(overrides: Partial<MergeQueueEntry> = {}): MergeQueueEntry {
  return {
    task: 't1',
    title: '任务一',
    active: true,
    branch: 'feat/a',
    head: 'a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b0',
    base: '1234567',
    baseIndex: 1,
    commits: [
      { sha: 'aaaaaaa', subject: 'first' },
      { sha: 'bbbbbbb', subject: 'second' },
    ],
    commitCount: 2,
    additions: 12,
    deletions: 3,
    status: 'queued',
    conflictFiles: [],
    position: 1,
    lane: 1,
    ...overrides,
  };
}

function snapshot(overrides: Partial<MergeQueueSnapshot> = {}): MergeQueueSnapshot {
  return {
    repo: 'repo-a',
    target: 'main',
    targetHead: '1234567',
    merging: null,
    targetCommits: [
      { sha: '1111111', subject: 'init' },
      { sha: '1234567', subject: 'base' },
      { sha: '3333333', subject: 'latest' },
    ],
    entries: [],
    message: null,
    ...overrides,
  };
}

describe('merge queue graph layout', () => {
  it('is deterministic and places target commits and branch lanes on the fixed grid', () => {
    const input = snapshot({
      entries: [
        entry({ branch: 'feat/a', lane: 1, baseIndex: 1 }),
        entry({ branch: 'feat/b', lane: 2, baseIndex: 2, position: 2, head: 'deadbeef'.repeat(5) }),
      ],
    });
    const first = buildMergeQueueGraph(input);
    const second = buildMergeQueueGraph(input);
    expect(second).toEqual(first);

    expect(first.targetY).toBe(28);
    expect(first.height).toBe(44 + 2 * 28);
    expect(first.targetNodes.map((node) => [node.x, node.y])).toEqual([
      [36, 28],
      [70, 28],
      [104, 28],
    ]);
    expect(first.branches.map((branch) => branch.laneY)).toEqual([58, 86]);
    expect(first.branches[0].forkX).toBe(70);
    expect(first.branches[0].mergeX).toBe(70 + 4 * 34);
    expect(first.branches[0].nodes.filter((node) => node.kind === 'branch').map((node) => node.x)).toEqual([104, 138]);
    expect(first.branches[1].forkX).toBe(104);
    expect(first.branches[1].mergeX).toBe(104 + 4 * 34);
    expect(first.width).toBe(Math.max(36 + 3 * 34, 104 + 4 * 34) + 48);
  });

  it('generates smooth cubic fork and merge curves with a straight target path', () => {
    const graph = buildMergeQueueGraph(snapshot({ entries: [entry()] }));
    const branch = graph.branches[0];

    expect(graph.targetPath).toMatch(/^M 12 28 L \d+ 28$/);
    expect(branch.forkPath).toMatch(/^M 70 28 C \d+ 28 \d+ 58 104 58$/);
    expect(branch.branchPath).toBe('M 104 58 L 172 58');
    expect(branch.mergePath).toMatch(/^M 172 58 C \d+ 58 \d+ 28 206 28$/);
    expect(branch.path).toBe(`${branch.forkPath} L 172 58 C ${branch.mergePath.split(' C ')[1]}`);
    expect(branch.forkLabel.text).toBe('feat/a');
    expect(branch.mergeLabel.text).toBe('a1b2c3d');
  });

  it('uses semantic colors, forces danger on conflicts, and dashes unmerged tails', () => {
    const graph = buildMergeQueueGraph(snapshot({
      entries: [
        entry({ branch: 'feat/a', lane: 1, status: 'queued' }),
        entry({ branch: 'feat/b', lane: 2, status: 'conflicts', conflictFiles: ['a.rs'] }),
        entry({ branch: 'feat/c', lane: 3, status: 'merged', position: null }),
        entry({ branch: 'feat/d', lane: 4, status: 'merging' }),
      ],
    }));

    expect(graph.branches[0].color).toBe('var(--color-info)');
    expect(graph.branches[1].color).toBe('var(--color-danger)');
    expect(graph.branches[1].nodes.every((node) => node.color === 'var(--color-danger)')).toBe(true);
    expect(graph.branches[2].color).toBe('var(--color-amber)');
    expect(graph.branches[3].color).toBe('var(--color-cyan)');
    expect(graph.branches.map((branch) => branch.mergeDashed)).toEqual([true, true, false, false]);
  });

  it('keeps lanes distinct for eight branches without overlapping lane coordinates', () => {
    const entries = Array.from({ length: 8 }, (_, index) =>
      entry({ branch: `feat/${index}`, lane: index + 1, position: index + 1, baseIndex: index % 3 }));
    const graph = buildMergeQueueGraph(snapshot({ entries }));
    expect(new Set(graph.branches.map((branch) => branch.laneY)).size).toBe(8);
    expect(graph.height).toBe(44 + 8 * 28);
    expect(graph.labels).toHaveLength(16);
  });
});

describe('merge queue headline', () => {
  it('reports merging progress with queue size', () => {
    const summary = summarizeMergeQueue(snapshot({
      merging: 'feat/a',
      entries: [
        entry({ branch: 'feat/a', status: 'merging', position: 1 }),
        entry({ branch: 'feat/b', status: 'queued', position: 2 }),
        entry({ branch: 'feat/c', status: 'queued', position: 3 }),
      ],
    }));
    expect(summary).toMatchObject({ merging: 1, queued: 2, headline: '合并中 1/3' });
  });

  it('prioritizes conflicts, then queue length, then merged count', () => {
    expect(summarizeMergeQueue(snapshot({
      entries: [entry({ status: 'conflicts' }), entry({ status: 'conflicts', lane: 2 })],
    })).headline).toBe('2 处冲突');
    expect(summarizeMergeQueue(snapshot({
      entries: [entry({ status: 'queued' }), entry({ status: 'queued', lane: 2 }), entry({ status: 'queued', lane: 3 })],
    })).headline).toBe('排队 3');
    expect(summarizeMergeQueue(snapshot({
      entries: [entry({ status: 'merged', position: null }), entry({ status: 'merged', position: null, lane: 2 }), entry({ status: 'merged', position: null, lane: 3 })],
    })).headline).toBe('已合并 3');
    expect(summarizeMergeQueue(snapshot({
      entries: [entry({ status: 'missing', position: 1 })],
    })).headline).toBe('1 个分支缺失');
    expect(summarizeMergeQueue(snapshot())).toEqual({
      merging: 0, conflicts: 0, missing: 0, merged: 0, queued: 0, headline: '暂无队列',
    });
  });
});
