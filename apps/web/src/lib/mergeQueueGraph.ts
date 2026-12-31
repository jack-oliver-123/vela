import type { MergeQueueEntry, MergeQueueSnapshot } from './types';

export const MERGE_QUEUE_COLORS = [
  'var(--color-info)',
  'var(--color-success)',
  'var(--color-amber)',
  'var(--color-cyan)',
  'var(--color-danger)',
] as const;

export const MERGE_QUEUE_TARGET_COLOR = 'var(--color-muted-foreground)';

const STEP_X = 34;
const ORIGIN_X = 36;
const START_X = 12;
const TARGET_Y = 28;
const LANE_TOP_Y = 58;
const LANE_STEP_Y = 28;
const PADDING_RIGHT = 48;

export type MergeQueueNodeKind = 'target' | 'fork' | 'branch' | 'merge';

export interface MergeQueueGraphNode {
  x: number;
  y: number;
  sha: string;
  subject: string;
  color: string;
  kind: MergeQueueNodeKind;
  branch?: string;
}

export interface MergeQueueGraphLabel {
  x: number;
  y: number;
  text: string;
  anchor: 'start' | 'middle' | 'end';
  kind: 'branch' | 'sha';
  branch: string;
  color: string;
}

export interface MergeQueueGraphBranch {
  task: string | null;
  branch: string;
  status: MergeQueueEntry['status'];
  lane: number;
  laneY: number;
  forkX: number;
  mergeX: number;
  color: string;
  path: string;
  forkPath: string;
  branchPath: string;
  mergePath: string;
  mergeDashed: boolean;
  nodes: MergeQueueGraphNode[];
  forkLabel: MergeQueueGraphLabel;
  mergeLabel: MergeQueueGraphLabel;
}

export interface MergeQueueGraph {
  width: number;
  height: number;
  targetY: number;
  targetPath: string;
  targetNodes: MergeQueueGraphNode[];
  branches: MergeQueueGraphBranch[];
  nodes: MergeQueueGraphNode[];
  labels: MergeQueueGraphLabel[];
}

export interface MergeQueueSummary {
  merging: number;
  conflicts: number;
  missing: number;
  merged: number;
  queued: number;
  headline: string;
}

function shortSha(sha: string): string {
  return sha.slice(0, 7);
}

function branchColor(entry: MergeQueueEntry, laneIdx: number): string {
  if (entry.status === 'conflicts' || entry.status === 'missing') return 'var(--color-danger)';
  return MERGE_QUEUE_COLORS[laneIdx % MERGE_QUEUE_COLORS.length];
}

/** 目标提交按时间从旧到新排列，x 间距固定为 34px。 */
export function buildMergeQueueGraph(snapshot: MergeQueueSnapshot): MergeQueueGraph {
  const targetNodes: MergeQueueGraphNode[] = snapshot.targetCommits.map((commit, index) => ({
    x: ORIGIN_X + index * STEP_X,
    y: TARGET_Y,
    sha: commit.sha,
    subject: commit.subject,
    color: MERGE_QUEUE_TARGET_COLOR,
    kind: 'target',
  }));
  const targetExtent = ORIGIN_X + snapshot.targetCommits.length * STEP_X;

  const ordered = [...snapshot.entries].sort((a, b) => a.lane - b.lane);
  const lanes = ordered.length;

  const branches: MergeQueueGraphBranch[] = ordered.map((entry, laneIdx) => {
    const lane = Math.max(1, entry.lane || laneIdx + 1);
    const laneY = LANE_TOP_Y + laneIdx * LANE_STEP_Y;
    const baseIdx = Math.max(0, entry.baseIndex);
    const forkX = ORIGIN_X + baseIdx * STEP_X;
    const mergeX = forkX + (entry.commits.length + 2) * STEP_X;
    const branchStartX = forkX + STEP_X;
    const branchEndX = mergeX - STEP_X;
    const color = branchColor(entry, laneIdx);
    // 同一起点的分叉曲线按泳道微调曲率，保证多条分支不重叠。
    const curve = 12 + Math.min(laneIdx, 3);

    const forkPath = `M ${forkX} ${TARGET_Y} C ${forkX + curve} ${TARGET_Y} ${branchStartX - curve} ${laneY} ${branchStartX} ${laneY}`;
    const branchPath = `M ${branchStartX} ${laneY} L ${branchEndX} ${laneY}`;
    const mergePath = `M ${branchEndX} ${laneY} C ${branchEndX + curve} ${laneY} ${mergeX - curve} ${TARGET_Y} ${mergeX} ${TARGET_Y}`;
    const path = `${forkPath} L ${branchEndX} ${laneY} C ${branchEndX + curve} ${laneY} ${mergeX - curve} ${TARGET_Y} ${mergeX} ${TARGET_Y}`;

    const nodes: MergeQueueGraphNode[] = [
      {
        x: forkX,
        y: TARGET_Y,
        sha: snapshot.targetCommits[baseIdx]?.sha ?? '',
        subject: entry.branch,
        color,
        kind: 'fork',
        branch: entry.branch,
      },
      ...entry.commits.map((commit, index) => ({
        x: branchStartX + index * STEP_X,
        y: laneY,
        sha: commit.sha,
        subject: commit.subject,
        color,
        kind: 'branch' as const,
        branch: entry.branch,
      })),
      {
        x: mergeX,
        y: TARGET_Y,
        sha: shortSha(entry.head),
        subject: entry.title ?? entry.branch,
        color,
        kind: 'merge',
        branch: entry.branch,
      },
    ];

    const forkLabel: MergeQueueGraphLabel = {
      x: branchStartX,
      y: laneY - 7,
      text: entry.branch,
      anchor: 'start',
      kind: 'branch',
      branch: entry.branch,
      color,
    };
    const mergeLabel: MergeQueueGraphLabel = {
      x: mergeX,
      y: TARGET_Y - 8,
      text: shortSha(entry.head),
      anchor: 'middle',
      kind: 'sha',
      branch: entry.branch,
      color,
    };

    return {
      task: entry.task,
      branch: entry.branch,
      status: entry.status,
      lane,
      laneY,
      forkX,
      mergeX,
      color,
      path,
      forkPath,
      branchPath,
      mergePath,
      mergeDashed: entry.status !== 'merged' && entry.status !== 'merging',
      nodes,
      forkLabel,
      mergeLabel,
    };
  });

  const rightExtent = branches.reduce((max, branch) => Math.max(max, branch.mergeX), targetExtent);
  const width = rightExtent + PADDING_RIGHT;
  const height = TARGET_Y + 16 + lanes * LANE_STEP_Y;
  const targetPath = `M ${START_X} ${TARGET_Y} L ${Math.min(width - 12, rightExtent + STEP_X)} ${TARGET_Y}`;

  return {
    width,
    height,
    targetY: TARGET_Y,
    targetPath,
    targetNodes,
    branches,
    nodes: [...targetNodes, ...branches.flatMap((branch) => branch.nodes)],
    labels: branches.flatMap((branch) => [branch.forkLabel, branch.mergeLabel]),
  };
}

export function summarizeMergeQueue(snapshot: MergeQueueSnapshot): MergeQueueSummary {
  let merging = 0;
  let conflicts = 0;
  let missing = 0;
  let merged = 0;
  let queued = 0;
  let mergingPosition = 0;
  let inQueue = 0;

  for (const entry of snapshot.entries) {
    if (entry.position !== null) inQueue++;
    if (entry.status === 'merging') {
      merging++;
      mergingPosition = entry.position ?? merging;
    } else if (entry.status === 'conflicts') {
      conflicts++;
    } else if (entry.status === 'missing') {
      missing++;
    } else if (entry.status === 'merged') {
      merged++;
    } else if (entry.status === 'queued') {
      queued++;
    }
  }

  const total = Math.max(inQueue, merging + queued, 1);
  let headline = '暂无队列';
  if (merging > 0 || snapshot.merging) {
    headline = `合并中 ${Math.min(Math.max(mergingPosition, 1), total)}/${total}`;
  } else if (missing > 0) {
    headline = `${missing} 个分支缺失`;
  } else if (conflicts > 0) {
    headline = `${conflicts} 处冲突`;
  } else if (queued > 0) {
    headline = `排队 ${queued}`;
  } else if (merged > 0) {
    headline = `已合并 ${merged}`;
  }

  return { merging, conflicts, missing, merged, queued, headline };
}
