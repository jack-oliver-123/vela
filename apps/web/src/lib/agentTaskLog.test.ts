import { describe, expect, it } from 'vitest';
import { buildAgentTaskLog, engineAvatars, formatElapsed, pauseLogTasks } from './agentTaskLog';
import type { Engine, Task, TaskActivity } from './types';

const task = (id: string, state: string, engine = 'vela-builtin', updated = 0) =>
  ({ id, state, engine, title: `任务 ${id}`, updated }) as Task;
const activity = (id: string, label: string, seq: number, elapsed_ms: number) =>
  ({ task: id, label, seq, elapsed_ms, kind: 'tool.call' }) as TaskActivity;
const engines = [
  { id: 'vela-builtin', name: 'Vela' },
  { id: 'claude', name: 'Claude Code' },
  { id: 'codex', name: 'Codex' },
] as Engine[];

describe('任务日志投影', () => {
  it('只列活跃任务，待你处理排前，其余按活动 seq 倒序', () => {
    const items = buildAgentTaskLog(
      [
        task('aaaa11', 'WORKING', 'vela-builtin'),
        task('bbbb22', 'NEEDS_YOU', 'claude'),
        task('cccc33', 'VERIFYING', 'codex'),
        task('dddd44', 'SLEEPING_DONE'),
        task('eeee55', 'READY_FOR_REVIEW'),
      ],
      [
        activity('aaaa11', '读取 payment-form.tsx', 10, 4 * 60_000),
        activity('bbbb22', '等待批准', 8, 18 * 60_000),
        activity('cccc33', '运行验收', 30, 2 * 60_000),
      ],
      engines,
    );
    expect(items.map(({ id }) => id)).toEqual(['bbbb22', 'cccc33', 'aaaa11']);
    expect(items[0]).toMatchObject({
      code: 'BBBB22',
      tone: 'high',
      attention: true,
      activity: '等待批准',
      elapsed: '18 分钟',
      engineLabel: 'Claude Code',
    });
    expect(items[1]).toMatchObject({ tone: 'cyan', running: true, elapsed: '2 分钟' });
    expect(items[2]).toMatchObject({ tone: 'normal', running: true, elapsed: '4 分钟' });
  });

  it('全部暂停包括待审批任务，跳过已结束的任务，并汇总其余失败', async () => {
    const items = buildAgentTaskLog([
      task('approval', 'NEEDS_YOU'), task('done', 'WORKING'), task('broken', 'VERIFYING'),
      task('last', 'WORKING'), task('asleep', 'SLEEPING_DONE'),
    ], [], engines);
    const attempted: string[] = [];
    const result = await pauseLogTasks(items, async (id) => {
      attempted.push(id);
      if (id === 'done') throw '任务未运行';
      if (id === 'broken') throw new Error('连接中断');
    });
    expect(attempted).toEqual(['approval', 'done', 'broken', 'last']);
    expect(result).toEqual({ paused: 2, ended: 1, failures: ['任务 broken：连接中断'] });
  });

  it('只有待审批任务时也能全部暂停', async () => {
    const items = buildAgentTaskLog([task('approval', 'NEEDS_YOU')], [], engines);
    const result = await pauseLogTasks(items, async () => { throw new Error('任务未运行'); });
    expect(result).toEqual({ paused: 0, ended: 1, failures: [] });
  });

  it('无活动事件时按状态给出真实兜底，不编造进展文案', () => {
    const items = buildAgentTaskLog([task('aaaa11', 'WORKING')], [], engines);
    expect(items).toHaveLength(1);
    expect(items[0].activity).toBe('正在工作');
    expect(items[0].elapsed).toBe('刚刚');
  });

  it('折叠胶囊把重复引擎合并，超过 3 个显示 +N', () => {
    const items = buildAgentTaskLog(
      [
        task('aaaa11', 'WORKING', 'vela-builtin'),
        task('bbbb22', 'WORKING', 'vela-builtin'),
        task('cccc33', 'WORKING', 'claude'),
        task('dddd44', 'WORKING', 'codex'),
        task('eeee55', 'WORKING', 'extra'),
      ],
      [],
      engines,
    );
    const { shown, extra } = engineAvatars(items);
    expect(shown.map(({ key }) => key)).toEqual(['vela-builtin', 'claude', 'codex']);
    expect(extra).toBe(1);
  });

  it('耗时按分钟、小时、天显示', () => {
    expect(formatElapsed(0)).toBe('刚刚');
    expect(formatElapsed(4 * 60_000)).toBe('4 分钟');
    expect(formatElapsed(2 * 60 * 60_000)).toBe('2 小时');
    expect(formatElapsed(48 * 60 * 60_000)).toBe('2 天');
  });
});
