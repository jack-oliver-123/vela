import { describe, expect, it } from 'vitest';
import {
  TRANSCRIPT_RENDER_WINDOW,
  applyEvents,
  applyMemoryCandidate,
  emptyTranscript,
  parseDiff,
  transcriptRowKey,
  visibleTranscriptRows,
} from './transcript';
import type { Event } from './types';

function event(seq: number, kind: string, data: Record<string, unknown> = {}): Event {
  return { seq, task: 't1', kind, data };
}

describe('applyEvents', () => {
  it('only settlement events advance the urgent diff sequence (issue #146)', () => {
    const afterTool = applyEvents(emptyTranscript(), 't1', [
      event(1, 'tool.result', { callId: 'c1', status: 'completed', durationMs: 1 }),
      event(2, 'verify.result', { runId: 'r', stepIndex: 0, status: 'passed' }),
    ]);
    expect(afterTool.diffSeq).toBe(2);
    expect(afterTool.diffUrgentSeq).toBe(-1);
    const settled = applyEvents(afterTool, 't1', [
      event(3, 'task.state_changed', { nextState: 'NEEDS_YOU' }),
    ]);
    expect(settled.diffSeq).toBe(3);
    expect(settled.diffUrgentSeq).toBe(3);
    const committed = applyEvents(settled, 't1', [
      event(4, 'git.committed', { branch: 'vela/task-t1', commit: 'abcdef012345' }),
    ]);
    expect(committed.diffUrgentSeq).toBe(4);
  });

  it('merges agent deltas and keeps user messages separate', () => {
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'message.delta', { role: 'user', chunk: '你好' }),
      event(2, 'message.delta', { role: 'agent', chunk: '你' }),
      event(3, 'message.delta', { role: 'agent', chunk: '好' }),
    ]);
    expect(state.cursor).toBe(3);
    expect(state.rows).toEqual([
      { kind: 'user', text: '你好' },
      { kind: 'agent', text: '你好' },
    ]);
  });

  it('ignores replayed events at or below the cursor', () => {
    const first = applyEvents(emptyTranscript(), 't1', [
      event(1, 'message.delta', { role: 'user', chunk: '一次' }),
    ]);
    const second = applyEvents(first, 't1', [
      event(1, 'message.delta', { role: 'user', chunk: '一次' }),
      event(2, 'message.delta', { role: 'agent', chunk: '收到' }),
    ]);
    expect(second.cursor).toBe(2);
    expect(second.rows).toHaveLength(2);
  });

  it('tracks approval requests and decisions', () => {
    const pending = applyEvents(emptyTranscript(), 't1', [
      event(1, 'permission.request', {
        reqId: 'req-1',
        ruleName: 'write_file',
        target: 'a.txt',
        reason: '写入需要批准',
        allowSessionOption: true,
      }),
    ]);
    expect(pending.approvals).toHaveLength(1);
    expect(pending.approvals[0]).toMatchObject({
      request: 'req-1',
      rule: 'write_file',
      session: true,
    });
    expect(pending.approvals[0]).not.toHaveProperty('turnId');
    expect(pending.approvals[0]).not.toHaveProperty('callId');
    const decided = applyEvents(pending, 't1', [
      event(2, 'permission.decision', { reqId: 'req-1', decision: 'allow_once' }),
    ]);
    expect(decided.approvals).toEqual([]);
  });

  it('takes nonblank identifiers only from the current approval request', () => {
    const ids = { turnId: 'turn', callId: 'call' };
    const pending = applyEvents(emptyTranscript(), 't1', [
      event(1, 'permission.request', { reqId: 'kernel-call', ...ids }),
      event(2, 'permission.decision', { reqId: 'other', turnId: 'other', callId: 'other' }),
    ]);
    expect(pending.approvals[0]).toMatchObject(ids);
    const next = applyEvents(pending, 't1', [
      event(3, 'permission.request', { reqId: 'legacy', turnId: ' \n', callId: 5 }),
      event(4, 'message.delta', { ...ids, role: 'user', chunk: '允许这一次' }),
    ]);
    // 先到的卡不被后到的覆盖，两条都在队列里（issue #156）。
    expect(next.approvals.map((approval) => approval.request)).toEqual(['kernel-call', 'legacy']);
    expect(next.approvals[1]).not.toHaveProperty('turnId');
    expect(next.approvals[1]).not.toHaveProperty('callId');
  });

  it('replays only the interrupt explanation and never tool output or the decision as a message', () => {
    const reason = '审批拒绝：rule-1010 · 禁止建任务';
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'tool.call', { callId: 'ok', summaryLabel: 'vela_task' }),
      event(2, 'tool.result', { callId: 'ok', status: 'completed', outputPreview: 'secret' }),
      event(3, 'tool.call', { callId: 'no', summaryLabel: 'vela_create' }),
      event(4, 'permission.request', { reqId: 'kernel-no', turnId: 'turn', callId: 'no' }),
      event(5, 'permission.decision', { reqId: 'kernel-no', decision: 'deny', rule: 'rule-1010', reason: '禁止建任务' }),
      event(6, 'tool.result', { callId: 'no', status: 'failed', outputPreview: reason }),
      event(7, 'kernel.interrupt', { kind: 'model_error', reason }),
      event(8, 'message.delta', { role: 'system', chunk: reason }),
    ]);
    expect(state.approvals).toEqual([]);
    expect(state.rows).toEqual([
      { kind: 'tool', call: 'ok', label: 'vela_task', status: 'completed · 0ms' },
      { kind: 'tool', call: 'no', label: 'vela_create', status: 'failed · 0ms' },
      { kind: 'system', text: `Vela：${reason}` },
    ]);
  });

  it('updates tool call status and verify rows in place', () => {
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'tool.call', { callId: 'c1', summaryLabel: 'read_file' }),
      event(2, 'tool.result', { callId: 'c1', status: 'completed', durationMs: 12 }),
      event(3, 'verify.result', {
        runId: 'r1',
        stepIndex: 0,
        stepName: '测试',
        tier: 'fast',
        status: 'running',
        artifactPaths: [],
      }),
      event(4, 'verify.result', {
        runId: 'r1',
        stepIndex: 0,
        stepName: '测试',
        tier: 'fast',
        status: 'passed',
        durationMs: 50,
        artifactPaths: ['report.txt'],
      }),
    ]);
    expect(state.rows[0]).toMatchObject({ kind: 'tool', status: 'completed · 12ms' });
    expect(state.rows[1]).toMatchObject({
      kind: 'verify',
      status: 'passed',
      files: ['report.txt'],
    });
    expect(state.rows).toHaveLength(2);
  });

  it('never settles a tool row on an empty call id', () => {
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'tool.call', { summaryLabel: '无编号一' }),
      event(2, 'tool.call', { callId: '', summaryLabel: '无编号二' }),
      event(3, 'tool.result', { status: 'completed', durationMs: 5 }),
      event(4, 'tool.result', { callId: '', status: 'failed', durationMs: 6 }),
    ]);
    expect(state.rows).toEqual([
      { kind: 'tool', call: '', label: '无编号一', status: '运行中' },
      { kind: 'tool', call: '', label: '无编号二', status: '运行中' },
    ]);
  });

  it('settles reused call ids in arrival order without overwriting finished rows', () => {
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'tool.call', { callId: 'dup', summaryLabel: '先' }),
      event(2, 'tool.call', { callId: 'dup', summaryLabel: '后' }),
      event(3, 'tool.result', { callId: 'dup', status: 'completed', durationMs: 1 }),
      event(4, 'tool.result', { callId: 'dup', status: 'failed', durationMs: 2 }),
      // A third result for the same id has no running row left.
      event(5, 'tool.result', { callId: 'dup', status: 'completed', durationMs: 3 }),
    ]);
    expect(state.rows).toEqual([
      { kind: 'tool', call: 'dup', label: '先', status: 'completed · 1ms' },
      { kind: 'tool', call: 'dup', label: '后', status: 'failed · 2ms' },
    ]);
  });

  it('settles a queued prompt only once through real handoff and queued user receipt', () => {
    const instruction = { queueId: 'q1', text: '稍后继续' };
    const queued = applyEvents(emptyTranscript(), 't1', [event(1, 'prompt.queued', instruction)]);
    expect(queued.rows).toEqual([{ kind: 'pending', id: 'q1', label: '已排队 · 稍后继续' }]);
    const handoff = applyEvents(queued, 't1', [
      { ...event(30, 'prompt.dispatching', instruction), task: 'other' },
      event(2, 'prompt.dispatching', instruction),
    ]);
    expect(handoff.cursor).toBe(2);
    expect(handoff.rows).toEqual([{ kind: 'pending', id: 'q1', label: '交接中 · 稍后继续' }]);
    const receipt = event(3, 'message.delta', {
      role: 'user', chunk: instruction.text, turnId: instruction.queueId,
      queueId: instruction.queueId, queued: true,
    });
    const delivered = applyEvents(handoff, 't1', [receipt, receipt, event(2, 'prompt.dispatching', instruction)]);
    expect(delivered.cursor).toBe(3);
    expect(delivered.rows).toEqual([{ kind: 'user', text: '稍后继续' }]);
  });

  it('settles uncertain handoff and distinguishes cancelled queued messages without a user receipt', () => {
    const unknown = { queueId: 'q1', text: '已交接的追问' };
    const second = { queueId: 'q2', text: '追问第二条' };
    const third = { queueId: 'q3', text: '追问第三条' };
    const reason = '进程中断';
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'prompt.queued', unknown),
      event(2, 'prompt.queued', second),
      event(3, 'prompt.queued', third),
      event(4, 'prompt.dispatching', unknown),
      event(5, 'prompt.delivery_unknown', { ...unknown, reason }),
      event(6, 'prompt.cancelled', { ...second, reason }),
      event(7, 'prompt.cancelled', { ...third, reason }),
      event(8, 'prompt.cancelled', { queueId: 'old', reason }),
    ]);
    expect(state.rows).toEqual([
      { kind: 'system', text: '无法确认追问是否送达，未自动重发：已交接的追问 · 进程中断' },
      { kind: 'system', text: '排队消息未发送：追问第二条 · 进程中断' },
      { kind: 'system', text: '排队消息未发送：追问第三条 · 进程中断' },
      { kind: 'system', text: '排队消息未发送：进程中断' },
    ]);
  });

  it('keeps steering acknowledged separately from the queue protocol', () => {
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'prompt.queued', { queueId: 'q1', text: '稍后继续' }),
      event(2, 'prompt.steer_requested', { steerId: 's1', text: '先看这里' }),
      event(3, 'prompt.steered', { steerId: 's1', text: '先看这里' }),
    ]);
    expect(state.rows).toEqual([
      { kind: 'pending', id: 'q1', label: '已排队 · 稍后继续' },
      { kind: 'user', text: '本轮插话 · 先看这里' },
    ]);
  });
});

describe('skills and memory projection', () => {
  const activation = {
    turnId: 'turn-1',
    name: 'review',
    digest: 'abc',
    version: '1.2.0',
    source: 'local',
    trigger: 'explicit',
  };

  it('projects warnings, activations and candidates in event order', () => {
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'memory.warning', {
        turnId: 'turn-1',
        location: 'projects/r1/memory/INDEX.md',
        bytes: 16385,
      }),
      event(2, 'skill.activated', activation),
      event(3, 'memory.suggested', { turnId: 'turn-1' }),
      event(4, 'message.delta', { role: 'agent', chunk: '完成' }),
      event(5, 'skill.activated', { ...activation, turnId: 'turn-2', trigger: 'implicit' }),
    ]);
    expect(state.rows).toEqual([
      {
        kind: 'system',
        text: 'projects/r1/memory/INDEX.md · 记忆超过 16 KiB，请在文件中整理后重新加载',
      },
      {
        kind: 'skill',
        activation: 2,
        turnId: 'turn-1',
        name: 'review',
        digest: 'abc',
        version: '1.2.0',
        source: 'local',
        trigger: 'explicit',
        feedback: null,
      },
      { kind: 'memory', turnId: 'turn-1', text: null },
      { kind: 'agent', text: '完成' },
      {
        kind: 'skill',
        activation: 5,
        turnId: 'turn-2',
        name: 'review',
        digest: 'abc',
        version: '1.2.0',
        source: 'local',
        trigger: 'implicit',
        feedback: null,
      },
    ]);
  });

  it('projects worktree prepare skips as a system row (issue #168)', () => {
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'worktree.prepare_skipped', {
        skipped: [
          { kind: 'copyFiles', path: '.env.local', reason: 'source_missing' },
          { kind: 'copyFiles', path: 'local-settings.json', reason: 'target_exists' },
          { kind: 'sharedDirectories', path: 'node_modules', reason: 'source_not_directory' },
          { kind: 'sharedDirectories', path: 'cache', reason: 'source_missing' },
        ],
      }),
    ]);
    expect(state.rows).toEqual([
      {
        kind: 'system',
        text: '工作树准备跳过：.env.local 未复制（源文件不存在）；local-settings.json 未复制（目标已存在，保留现有内容，未覆盖）；node_modules 未共享（源不是目录）；cache 未共享（源目录不存在）',
      },
    ]);
  });

  it('deduplicates repeated events and keeps the first feedback', () => {
    const first = applyEvents(emptyTranscript(), 't1', [
      event(1, 'skill.activated', activation),
      event(2, 'memory.suggested', { turnId: 'turn-1' }),
      event(3, 'memory.warning', { turnId: 'turn-1', location: 'memory/INDEX.md', bytes: 16385 }),
      event(4, 'memory.warning', { turnId: 'turn-1', location: 'memory/INDEX.md', bytes: 16385 }),
      event(5, 'memory.suggested', { turnId: 'turn-1' }),
    ]);
    expect(first.rows.map((row) => row.kind)).toEqual(['skill', 'memory', 'system']);
    const replay = applyEvents(first, 't1', [
      event(1, 'skill.activated', activation),
      event(2, 'memory.suggested', { turnId: 'turn-1' }),
      event(5, 'memory.suggested', { turnId: 'turn-1' }),
    ]);
    expect(replay.rows).toEqual(first.rows);
    const rated = applyEvents(first, 't1', [
      event(6, 'skill.feedback', { activation: 1, useful: true }),
      event(7, 'skill.feedback', { activation: 1, useful: false }),
    ]);
    expect(rated.rows.find((row) => row.kind === 'skill')).toMatchObject({ feedback: 'useful' });
    expect(
      applyEvents(rated, 't1', [event(6, 'skill.feedback', { activation: 1, useful: false })]).rows,
    ).toEqual(rated.rows);
    const nextTurn = applyEvents(rated, 't1', [
      event(8, 'memory.warning', { turnId: 'turn-2', location: 'memory/INDEX.md', bytes: 16385 }),
    ]);
    expect(nextTurn.rows.filter((row) => row.kind === 'system')).toHaveLength(2);
  });

  it('loads and expires memory candidates by turn', () => {
    const pending = applyEvents(emptyTranscript(), 't1', [
      event(1, 'memory.suggested', { turnId: 'turn-1' }),
      event(2, 'memory.suggested', { turnId: 'turn-2' }),
    ]);
    const loaded = applyMemoryCandidate(pending, 't1', 'turn-1', '偏好：先跑单测');
    expect(loaded.rows).toEqual([
      { kind: 'memory', turnId: 'turn-1', text: '偏好：先跑单测' },
      { kind: 'memory', turnId: 'turn-2', text: null },
    ]);
    expect(applyMemoryCandidate(loaded, 't1', 'turn-1', '偏好：先跑单测')).toBe(loaded);
    expect(applyMemoryCandidate(loaded, 't2', 'turn-1', '别的任务')).toBe(loaded);
    expect(applyMemoryCandidate(loaded, 't1', 'turn-1', null).rows).toEqual([
      { kind: 'memory', turnId: 'turn-2', text: null },
    ]);
    expect(applyMemoryCandidate(loaded, 't1', 'turn-1', '   ').rows).toEqual([
      { kind: 'memory', turnId: 'turn-2', text: null },
    ]);
    const ignored = applyEvents(loaded, 't1', [
      event(3, 'memory.resolved', { turnId: 'turn-1', saved: false }),
    ]);
    expect(ignored.rows).toEqual([
      { kind: 'memory', turnId: 'turn-2', text: null },
      { kind: 'system', text: '已忽略记忆建议' },
    ]);
    const saved = applyEvents(loaded, 't1', [
      event(3, 'memory.resolved', { turnId: 'turn-2', saved: true }),
    ]);
    expect(saved.rows).toEqual([
      { kind: 'memory', turnId: 'turn-1', text: '偏好：先跑单测' },
      { kind: 'system', text: '已保存记忆建议' },
    ]);
    const closed = applyEvents(loaded, 't1', [event(3, 'memory.switch', { enabled: false })]);
    expect(closed.rows).toEqual([]);
  });

  it('shows skill invalidation interrupts with the skill reason', () => {
    const reason = '技能 review 已失效：授权清单内的文件已变化，请重新信任';
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'kernel.interrupt', { turnId: 'turn-1', kind: 'skill_invalidated', reason }),
      event(2, 'message.delta', { role: 'system', chunk: `${reason}。`, turnId: 'turn-2' }),
    ]);
    expect(state.rows).toEqual([{ kind: 'system', text: reason }]);
  });

  it('applies feedback only to the matching task activation', () => {
    const t1 = applyEvents(emptyTranscript(), 't1', [event(10, 'skill.activated', activation)]);
    const foreign = applyEvents(t1, 't1', [
      { seq: 11, task: 't2', kind: 'skill.feedback', data: { activation: 10, useful: true } },
    ]);
    expect(foreign.rows.find((row) => row.kind === 'skill')).toMatchObject({ feedback: null });
    const unknown = applyEvents(t1, 't1', [
      event(12, 'skill.feedback', { activation: 99, useful: true }),
    ]);
    expect(unknown.rows.find((row) => row.kind === 'skill')).toMatchObject({ feedback: null });
    const t2 = applyEvents(emptyTranscript(), 't2', [
      {
        seq: 10,
        task: 't2',
        kind: 'skill.activated',
        data: { ...activation, name: 'other', trigger: 'implicit' },
      },
    ]);
    expect(t2.rows.find((row) => row.kind === 'skill')).toMatchObject({
      name: 'other',
      feedback: null,
    });
    const otherTaskFeedback = applyEvents(t1, 't1', [
      { seq: 13, task: 't2', kind: 'skill.feedback', data: { activation: 10, useful: true } },
    ]);
    expect(otherTaskFeedback.rows.find((row) => row.kind === 'skill')).toMatchObject({
      feedback: null,
    });
  });
});

describe('parseDiff', () => {
  it('tracks added and removed line numbers', () => {
    const lines = parseDiff(
      ['diff --git a/a.txt b/a.txt', '@@ -1,2 +1,2 @@', '-old', '+new', ' same'].join('\n'),
    );
    expect(lines[2]).toMatchObject({ kind: '-', old: 1, new: null });
    expect(lines[3]).toMatchObject({ kind: '+', old: null, new: 1 });
    expect(lines[4]).toMatchObject({ kind: ' ', old: 2, new: 2 });
  });

  it('treats +++/--- inside a hunk as content, not file headers', () => {
    const lines = parseDiff([
      'diff --git a/a.txt b/a.txt',
      '--- a/a.txt',
      '+++ b/a.txt',
      '@@ -10,3 +20,3 @@',
      '--- a/fake',
      '+++ b/fake',
      ' same',
      'diff --git a/b.txt b/b.txt',
      '--- a/b.txt',
      '+++ b/b.txt',
      '@@ -1 +1 @@',
      '-old',
      '+new',
    ].join('\n'));
    // The real ---/+++ headers carry no line numbers.
    expect(lines[1]).toMatchObject({ kind: ' ', old: null, new: null, path: 'a.txt' });
    expect(lines[2]).toMatchObject({ kind: ' ', old: null, new: null, path: 'a.txt' });
    // Content lines whose text starts with -- / ++ keep their kind and numbers,
    // and the following context line is not shifted.
    expect(lines[4]).toMatchObject({ kind: '-', old: 10, new: null, path: 'a.txt' });
    expect(lines[5]).toMatchObject({ kind: '+', old: null, new: 20, path: 'a.txt' });
    expect(lines[6]).toMatchObject({ kind: ' ', old: 11, new: 21 });
    // After the hunk counts are exhausted, the next file's headers are headers again.
    expect(lines[8]).toMatchObject({ kind: ' ', old: null, new: null, path: 'b.txt' });
    expect(lines[9]).toMatchObject({ kind: ' ', old: null, new: null, path: 'b.txt' });
    expect(lines[11]).toMatchObject({ kind: '-', old: 1, new: null });
    expect(lines[12]).toMatchObject({ kind: '+', old: null, new: 1 });
  });

  it('does not let the no-newline sentinel consume a line number', () => {
    const lines = parseDiff([
      'diff --git a/a.txt b/a.txt',
      '@@ -1,2 +1,2 @@',
      '-old',
      '\\ No newline at end of file',
      '+new',
      ' same',
    ].join('\n'));
    expect(lines[3]).toMatchObject({ kind: ' ', old: null, new: null });
    expect(lines[4]).toMatchObject({ kind: '+', old: null, new: 1 });
    expect(lines[5]).toMatchObject({ kind: ' ', old: 2, new: 2 });
  });

  it('decodes Git-quoted paths instead of only stripping the quotes', () => {
    const lines = parseDiff([
      'diff --git "a/tab\\tfile" "b/tab\\tfile"',
      '--- "a/tab\\tfile"',
      '+++ "b/tab\\tfile"',
      '@@ -1 +1 @@',
      '-old',
      '+new',
      'diff --git "a/\\344\\270\\255\\346\\226\\207.txt" "b/\\344\\270\\255\\346\\226\\207.txt"',
      '@@ -1 +1 @@',
      '+new',
    ].join('\n'));
    expect(lines[0]).toMatchObject({ kind: 'file', path: 'tab\tfile' });
    expect(lines[4]).toMatchObject({ kind: '-', path: 'tab\tfile' });
    expect(lines[5]).toMatchObject({ kind: '+', path: 'tab\tfile' });
    expect(lines[6]).toMatchObject({ kind: 'file', path: '中文.txt' });
    expect(lines[8]).toMatchObject({ kind: '+', path: '中文.txt' });
  });
});

it('keeps approval content metadata from the request event', () => {
  const state = applyEvents(emptyTranscript(), 't1', [
    event(1, 'permission.request', {
      reqId: 'r1',
      target: 'kernel:write_file:AGENTS.md',
      allowSessionOption: false,
      detail: { kind: 'write_file', bytes: 8, sha256: 'abc', sensitive: true, previewTruncated: false },
    }),
  ]);
  expect(state.approvals[0]?.session).toBe(false);
  expect(state.approvals[0]?.detail).toEqual({
    kind: 'write_file', bytes: 8, sha256: 'abc', sensitive: true, previewTruncated: false,
    previewUnavailable: false,
    unknownSemantics: false,
  });
});

describe('task and approval isolation', () => {
  const pending = applyEvents(emptyTranscript(), 't1', [
    event(80, 'message.delta', { role: 'user', chunk: '旧消息' }),
    event(81, 'permission.request', { reqId: 'r1', target: 'mcp:prompt_send:t1' }),
  ]);

  it('starts a fresh cursor even when a refresh interrupts the first fetch', () => {
    const next = applyEvents(pending, 't2', [
      { ...event(1, 'message.delta', { role: 'agent', chunk: '新回复' }), task: 't2' },
      event(82, 'permission.request', { reqId: 'late' }),
    ]);
    expect(next.cursor).toBe(1);
    expect(next.approvals).toEqual([]);
    expect(next.rows).toEqual([{ kind: 'agent', text: '新回复' }]);
    expect(applyEvents(pending, 't2', []).cursor).toBe(0);
  });

  it('queues multiple pending approvals and clears only the decided one (issue #156)', () => {
    const queued = applyEvents(emptyTranscript(), 't1', [
      event(1, 'permission.request', { reqId: 'first', target: 'a.txt' }),
      event(2, 'permission.request', { reqId: 'second', target: 'b.txt' }),
      event(3, 'permission.request', { reqId: 'third', target: 'c.txt' }),
    ]);
    expect(queued.approvals.map((approval) => approval.request)).toEqual([
      'first', 'second', 'third',
    ]);
    // 先决定后到者，先到者仍可见可处理。
    const afterSecond = applyEvents(queued, 't1', [
      event(4, 'permission.decision', { reqId: 'second', decision: 'allow_once' }),
    ]);
    expect(afterSecond.approvals.map((approval) => approval.request)).toEqual(['first', 'third']);
    const afterFirst = applyEvents(afterSecond, 't1', [
      event(5, 'permission.decision', { reqId: 'first', decision: 'deny' }),
    ]);
    expect(afterFirst.approvals.map((approval) => approval.request)).toEqual(['third']);
    // 未知 reqId 的 decision 不清任何一条。
    expect(applyEvents(afterFirst, 't1', [
      event(6, 'permission.decision', { reqId: 'unknown', decision: 'deny' }),
    ]).approvals.map((approval) => approval.request)).toEqual(['third']);
  });

  it('does not duplicate a repeated reqId and keeps queue order stable (issue #156)', () => {
    const state = applyEvents(emptyTranscript(), 't1', [
      event(1, 'permission.request', { reqId: 'first', target: 'a.txt' }),
      event(2, 'permission.request', { reqId: 'second', target: 'b.txt' }),
      event(3, 'permission.request', { reqId: 'first', target: 'a2.txt' }),
    ]);
    expect(state.approvals.map((approval) => approval.request)).toEqual(['first', 'second']);
    expect(state.approvals[0].target).toBe('a2.txt');
  });

  it('dismisses only the matching request on denial', () => {
    const stale = applyEvents(pending, 't1', [
      event(82, 'permission.decision', { reqId: 'old', decision: 'deny' }),
    ]);
    expect(stale.approvals[0]?.request).toBe('r1');
    expect(applyEvents(stale, 't1', [
      event(83, 'permission.decision', { reqId: 'r1', decision: 'deny' }),
    ]).approvals).toEqual([]);
  });
});

describe('long transcript bounds (issue #143)', () => {
  it('returns the same state when a refresh brings no new events', () => {
    const first = applyEvents(emptyTranscript(), 't1', [
      event(1, 'message.delta', { role: 'user', chunk: '你好' }),
    ]);
    expect(applyEvents(first, 't1', [])).toBe(first);
    expect(
      applyEvents(first, 't1', [event(1, 'message.delta', { role: 'user', chunk: '你好' })]),
    ).toBe(first);
  });

  it('keeps row keys stable across coalescing, tool updates and pending removal', () => {
    const first = applyEvents(emptyTranscript(), 't1', [
      event(1, 'prompt.queued', { queueId: 'q1', text: '稍后' }),
      event(2, 'message.delta', { role: 'agent', chunk: '你' }),
      event(3, 'tool.call', { callId: 'c1', summaryLabel: '读文件' }),
    ]);
    const agentKey = transcriptRowKey(first.rows[1]);
    const toolKey = transcriptRowKey(first.rows[2]);
    const next = applyEvents(first, 't1', [
      event(4, 'message.delta', { role: 'user', chunk: '追问', queueId: 'q1' }),
      event(5, 'tool.result', { callId: 'c1', status: 'completed', durationMs: 1 }),
    ]);
    // Pending row removed (indexes shift), agent/tool rows keep their keys.
    expect(next.rows.map((row) => row.kind)).toEqual(['agent', 'tool', 'user']);
    expect(transcriptRowKey(next.rows[0])).toBe(agentKey);
    expect(transcriptRowKey(next.rows[1])).toBe(toolKey);
    const partial = applyEvents(emptyTranscript(), 't1', [
      event(1, 'message.delta', { role: 'agent', chunk: '你' }),
    ]);
    const partialKey = transcriptRowKey(partial.rows[0]);
    const coalesced = applyEvents(partial, 't1', [
      event(2, 'message.delta', { role: 'agent', chunk: '好' }),
    ]);
    expect(coalesced.rows).toHaveLength(1);
    expect(transcriptRowKey(coalesced.rows[0])).toBe(partialKey);
  });

  it('windows rendered rows to the latest entries and reports the hidden count', () => {
    const rows = Array.from({ length: TRANSCRIPT_RENDER_WINDOW + 50 }, (_, index) => ({
      kind: 'system' as const,
      text: `行 ${index}`,
    }));
    const first = visibleTranscriptRows(rows, TRANSCRIPT_RENDER_WINDOW);
    expect(first.visible).toHaveLength(TRANSCRIPT_RENDER_WINDOW);
    expect(first.hidden).toBe(50);
    expect(first.visible[0]).toBe(rows[50]);
    const expanded = visibleTranscriptRows(rows, TRANSCRIPT_RENDER_WINDOW * 2);
    expect(expanded.hidden).toBe(0);
    expect(expanded.visible).toBe(rows);
    // A limit below the window never shrinks it further.
    expect(visibleTranscriptRows(rows, 10).visible).toHaveLength(TRANSCRIPT_RENDER_WINDOW);
  });
});
