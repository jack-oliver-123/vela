import { describe, expect, it } from 'vitest';
import {
  buildObservability,
  formatCost,
  formatDuration,
  formatTokens,
} from './observability';
import type { Event, Task } from './types';

function task(overrides: Partial<Task> = {}): Task {
  return {
    id: 't1',
    repo: 'r1',
    title: '任务一',
    state: 'WORKING',
    path: '',
    branch: 'main',
    base: 'main',
    slot: 0,
    ports: {},
    managed: true,
    engine: 'vela-builtin',
    updated: 1,
    accepting_prompts: true,
    terminal_open: false,
    ...overrides,
  };
}

function event(seq: number, taskId: string, kind: string, data: Record<string, unknown> = {}): Event {
  return { seq, task: taskId, kind, data };
}

describe('buildObservability', () => {
  it('空事件时不编造任何指标', () => {
    const report = buildObservability([task()], 't1', {});
    expect(report.attention).toEqual([]);
    expect(report.progress?.total).toBe(0);
    expect(report.tools.p50Ms).toBeNull();
    expect(report.usage.cost).toBeNull();
    expect(report.health.rate).toBeNull();
    expect(report.totals.events).toBe(0);
  });

  it('NEEDS_YOU 按归一化原因分类，未知原因归为需要你处理', () => {
    const tasks = [
      task({ id: 't1', state: 'NEEDS_YOU', title: '验收挂了' }),
      task({ id: 't2', state: 'NEEDS_YOU', title: '等待批准' }),
    ];
    const events = {
      t1: [event(1, 't1', 'task.state_changed', { reason: '验收失败' })],
      t2: [event(2, 't2', 'task.state_changed', { reason: '等待批准' })],
    };
    const report = buildObservability(tasks, 't1', events);
    expect(report.attention).toEqual([
      { taskId: 't1', title: '验收挂了', label: '验收失败', tone: 'danger' },
      { taskId: 't2', title: '等待批准', label: '需要你处理', tone: 'warning' },
    ]);
  });

  it('只有全部样本都有费用时才汇总费用', () => {
    const tasks = [task()];
    const withCost = {
      t1: [
        event(1, 't1', 'kernel.usage', { input: 1000, cached: 400, output: 200, estimatedCostUsd: 0.01 }),
        event(2, 't1', 'kernel.usage', { input: 500, cached: 100, output: 100, estimatedCostUsd: 0.02 }),
      ],
    };
    const report = buildObservability(tasks, 't1', withCost);
    expect(report.usage.cost).toBeCloseTo(0.03);
    expect(report.usage.input).toBe(1500);
    expect(report.usage.cached).toBe(500);
    expect(report.usage.output).toBe(300);
    expect(report.usage.recent.map((sample) => sample.seq)).toEqual([1, 2]);

    withCost.t1[1] = event(2, 't1', 'kernel.usage', { input: 500, cached: 100, output: 100 });
    expect(buildObservability(tasks, 't1', withCost).usage.cost).toBeNull();
  });

  it('没有用量和费用的空记录不影响已知费用', () => {
    const empty = event(1, 't1', 'kernel.usage', { input: 0, output: 0, estimatedCostUsd: null });
    const paid = event(2, 't1', 'kernel.usage', { input: 100, estimatedCostUsd: 0.01 });
    expect(buildObservability([task()], null, { t1: [empty] }).usage.cost).toBeNull();
    expect(buildObservability([task()], null, { t1: [empty, paid] }).usage.cost).toBe(0.01);
  });

  it('跨会话按发生顺序展示耗时，未记录耗时的失败只计入健康度', () => {
    const report = buildObservability([task(), task({ id: 't2' }), task({ id: 't3' })], null, {
      t1: [event(5, 't1', 'tool.result', { status: 'failed', durationMs: 20 })],
      t2: [event(2, 't2', 'tool.result', { durationMs: 50 }), event(6, 't2', 'tool.result', { status: 'failed' })],
    });
    expect(report.totals.tasks).toBe(2);
    expect(report.tools.recent).toEqual([50, 20]);
    expect(report.tools.failed).toBe(1);
    expect(report.health.failed).toBe(2);
  });

  it('工具耗时用最近邻百分位并排除零与缺失', () => {
    const events = [
      event(1, 't1', 'tool.result', { status: 'completed' }),
      event(2, 't1', 'tool.result', { status: 'completed', durationMs: 0 }),
      ...([10, 20, 30, 40] as const).map((durationMs, index) =>
        event(3 + index, 't1', 'tool.result', { status: index === 3 ? 'failed' : 'completed', durationMs }),
      ),
    ];
    const report = buildObservability([task()], 't1', { t1: events });
    expect(report.tools.count).toBe(4);
    expect(report.tools.p50Ms).toBe(20);
    expect(report.tools.p95Ms).toBe(40);
    expect(report.tools.maxMs).toBe(40);
    expect(report.tools.recent).toEqual([10, 20, 30, 40]);
    expect(report.health.completed).toBe(5);
    expect(report.health.rate).toBeCloseTo((5 / 6) * 100);
    expect(report.health.failed).toBe(1);
  });

  it('验收按终态计数，进行中不进入成功或失败', () => {
    const events = [
      event(1, 't1', 'verify.result', { status: 'running' }),
      event(2, 't1', 'verify.result', { status: 'passed' }),
      event(3, 't1', 'verify.result', { status: 'timeout' }),
    ];
    const report = buildObservability([task()], 't1', { t1: events });
    expect(report.health.verifyPassed).toBe(1);
    expect(report.health.verifyFailed).toBe(1);
  });

  it('当前会话进度只统计归一化事件', () => {
    const events = [
      event(1, 't1', 'message.delta', { role: 'user', chunk: 'hi' }),
      event(2, 't1', 'message.delta', { role: 'agent', chunk: 'ok' }),
      event(3, 't1', 'tool.call', { callId: 'c1' }),
      event(4, 't1', 'tool.result', { callId: 'c1', status: 'completed' }),
      event(5, 't1', 'skill.activated', { name: 'review' }),
      event(6, 't1', 'verify.result', { status: 'passed' }),
    ];
    const report = buildObservability([task()], 't1', { t1: events });
    expect(report.progress?.stateLabel).toBe('运行中');
    expect(report.progress?.stages).toEqual([
      { label: '提问', count: 1 },
      { label: '工具', count: 1 },
      { label: '验收', count: 1 },
      { label: '技能', count: 1 },
    ]);
    expect(report.progress?.total).toBe(4);
  });

  it('截断最近样本窗口但不改变累计值', () => {
    const events = Array.from({ length: 40 }, (_, index) =>
      event(index + 1, 't1', 'kernel.usage', {
        input: 100,
        cached: 0,
        output: 10,
        estimatedCostUsd: 0.001,
      }),
    );
    const report = buildObservability([task()], 't1', { t1: events });
    expect(report.usage.recent).toHaveLength(14);
    expect(report.usage.samples).toBe(40);
    expect(report.usage.input).toBe(4000);
  });
});

describe('formatters', () => {
  it('tokens、耗时与费用有稳定显示', () => {
    expect(formatTokens(999)).toBe('999');
    expect(formatTokens(12_400)).toBe('12K');
    expect(formatTokens(2_600_000)).toBe('2.6M');
    expect(formatDuration(45)).toBe('45 ms');
    expect(formatDuration(1500)).toBe('1.5 秒');
    expect(formatDuration(90_000)).toBe('1.5 分');
    expect(formatCost(0.0032)).toBe('$0.0032');
    expect(formatCost(12.5)).toBe('$12.50');
  });
});
