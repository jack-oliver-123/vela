import { describe, expect, it } from 'vitest';
import {
  TERMINAL_RESIZE_RETRY_DELAYS_MS,
  TerminalResizeSync,
  TerminalResizeTracker,
  terminalResizeRetryDelayMs,
} from './terminalResize';
import type { TerminalSize } from './terminalSize';

const opened = { rows: 30, cols: 120 };
const narrow = { rows: 20, cols: 51 };

describe('终端 resize 记账', () => {
  it('已生效尺寸不重复发送，在飞的同尺寸尝试去重', () => {
    const tracker = new TerminalResizeTracker();
    tracker.markApplied(opened);
    expect(tracker.tryBegin(opened)).toBeUndefined();
    const attempt = tracker.tryBegin(narrow);
    expect(attempt).toBeDefined();
    expect(tracker.tryBegin(narrow)).toBeUndefined();
  });

  it('resize 成功后才记为已发送', () => {
    const tracker = new TerminalResizeTracker();
    tracker.markApplied(opened);
    const attempt = tracker.tryBegin(narrow)!;
    tracker.succeed(attempt);
    expect(tracker.tryBegin(narrow)).toBeUndefined();
  });

  it('resize 失败不记为已发送，同尺寸可重试', () => {
    const tracker = new TerminalResizeTracker();
    tracker.markApplied(opened);
    tracker.fail(tracker.tryBegin(narrow)!);
    const retry = tracker.tryBegin(narrow);
    expect(retry).toBeDefined();
    tracker.succeed(retry!);
    expect(tracker.tryBegin(narrow)).toBeUndefined();
  });

  it('关闭失败作废被跳过的尝试后，当前尺寸可立即重试且已生效尺寸保留', () => {
    const tracker = new TerminalResizeTracker();
    tracker.markApplied(opened);
    const skipped = tracker.tryBegin(narrow)!;
    tracker.invalidatePending();
    // 被跳过的旧尝试晚结算不得清掉新尝试的去重记账。
    const retry = tracker.tryBegin(narrow);
    expect(retry).toBeDefined();
    tracker.fail(skipped);
    expect(tracker.tryBegin(narrow)).toBeUndefined();
    // 已生效尺寸仍是打开尺寸，不因关闭失败被误记为新尺寸。
    tracker.fail(retry!);
    expect(tracker.tryBegin(opened)).toBeUndefined();
    expect(tracker.tryBegin(narrow)).toBeDefined();
  });

  it('在飞 resize 期间面板回到已生效尺寸时排队回退，不停在中间尺寸', () => {
    const tracker = new TerminalResizeTracker();
    tracker.markApplied(opened);
    const intermediate = tracker.tryBegin(narrow)!;
    const revert = tracker.tryBegin(opened);
    expect(revert).toBeDefined();
    expect(tracker.tryBegin(opened)).toBeUndefined();
    tracker.succeed(intermediate);
    tracker.succeed(revert!);
    expect(tracker.tryBegin(opened)).toBeUndefined();
  });

  it('关闭成功 reset 后旧凭据结算不污染新会话', () => {
    const tracker = new TerminalResizeTracker();
    tracker.markApplied(opened);
    const stale = tracker.tryBegin(narrow)!;
    tracker.reset();
    tracker.markApplied(opened);
    tracker.succeed(stale);
    expect(tracker.tryBegin(narrow)).toBeDefined();
  });
});

describe('终端 resize 失败自动重试（#328）', () => {
  // 手动时钟：schedule 只登记回调，测试逐个触发，断言退避序列。
  function harness(send: (size: TerminalSize) => Promise<void>) {
    const tracker = new TerminalResizeTracker();
    tracker.markApplied(opened);
    let pane: TerminalSize = narrow;
    let current = true;
    const timers: { callback: () => void; delayMs: number }[] = [];
    const errors: { error: unknown; willRetry: boolean }[] = [];
    let successes = 0;
    const sync = new TerminalResizeSync({
      tracker,
      measure: () => pane,
      send,
      isCurrent: () => current,
      onError: (error, willRetry) => errors.push({ error, willRetry }),
      onSuccess: () => { successes += 1; },
      schedule: (callback, delayMs) => {
        const timer = { callback, delayMs };
        timers.push(timer);
        return timer;
      },
      cancel: (handle) => {
        const index = timers.indexOf(handle as { callback: () => void; delayMs: number });
        if (index >= 0) timers.splice(index, 1);
      },
    });
    return {
      sync,
      tracker,
      timers,
      errors,
      successes: () => successes,
      setPane: (size: TerminalSize) => { pane = size; },
      setCurrent: (value: boolean) => { current = value; },
      fireNextTimer: () => {
        const timer = timers.shift();
        expect(timer).toBeDefined();
        timer!.callback();
      },
    };
  }

  it('退避序列有界，用尽后不再重试', () => {
    expect(terminalResizeRetryDelayMs(0)).toBeUndefined();
    TERMINAL_RESIZE_RETRY_DELAYS_MS.forEach((delay, index) => {
      expect(terminalResizeRetryDelayMs(index + 1)).toBe(delay);
    });
    expect(terminalResizeRetryDelayMs(TERMINAL_RESIZE_RETRY_DELAYS_MS.length + 1)).toBeUndefined();
  });

  it('失败后不等 ResizeObserver，按退避主动重试并重新测量，成功后清预算', async () => {
    const sent: TerminalSize[] = [];
    let failFirst = true;
    const h = harness(async (size) => {
      sent.push(size);
      if (failFirst) {
        failFirst = false;
        throw new Error('resize 失败');
      }
    });
    h.sync.syncNow();
    await h.sync.whenIdle();
    expect(sent).toEqual([narrow]);
    expect(h.errors).toEqual([{ error: expect.any(Error), willRetry: true }]);
    expect(h.timers.map((timer) => timer.delayMs)).toEqual([TERMINAL_RESIZE_RETRY_DELAYS_MS[0]]);

    // 等待期间面板又变了：重试发送的是重新测量的尺寸，不是失败时的旧尺寸。
    const wider = { rows: 24, cols: 80 };
    h.setPane(wider);
    h.fireNextTimer();
    await h.sync.whenIdle();
    expect(sent).toEqual([narrow, wider]);
    expect(h.successes()).toBe(1);
    expect(h.timers).toEqual([]);
    expect(h.tracker.isApplied(wider)).toBe(true);
  });

  it('持续失败只重试有界次数，最后一次错误不再安排重试', async () => {
    let sends = 0;
    const h = harness(async () => {
      sends += 1;
      throw new Error('终端已退出');
    });
    h.sync.syncNow();
    await h.sync.whenIdle();
    for (const delay of TERMINAL_RESIZE_RETRY_DELAYS_MS) {
      expect(h.timers.map((timer) => timer.delayMs)).toEqual([delay]);
      h.fireNextTimer();
      await h.sync.whenIdle();
    }
    expect(sends).toBe(1 + TERMINAL_RESIZE_RETRY_DELAYS_MS.length);
    expect(h.timers).toEqual([]);
    expect(h.errors.at(-1)?.willRetry).toBe(false);
    expect(h.errors.slice(0, -1).every((entry) => entry.willRetry)).toBe(true);
  });

  it('目标尺寸变化重置退避预算', async () => {
    const h = harness(async () => { throw new Error('resize 失败'); });
    h.sync.syncNow();
    await h.sync.whenIdle();
    h.fireNextTimer();
    await h.sync.whenIdle();
    expect(h.timers.map((timer) => timer.delayMs)).toEqual([TERMINAL_RESIZE_RETRY_DELAYS_MS[1]]);

    // 用户拖动面板到新尺寸：新目标失败后从第一档退避重新计。
    h.setPane({ rows: 24, cols: 80 });
    h.sync.syncNow();
    await h.sync.whenIdle();
    expect(h.timers.map((timer) => timer.delayMs)).toEqual([TERMINAL_RESIZE_RETRY_DELAYS_MS[0]]);
  });

  it('面板回到已生效尺寸时取消待重试', async () => {
    const h = harness(async () => { throw new Error('resize 失败'); });
    h.sync.syncNow();
    await h.sync.whenIdle();
    expect(h.timers).toHaveLength(1);
    h.setPane(opened);
    h.sync.syncNow();
    await h.sync.whenIdle();
    expect(h.timers).toEqual([]);
  });

  it('dispose 后待重试取消，在飞失败也不再重试或报错', async () => {
    let rejectSend: ((error: Error) => void) | undefined;
    const h = harness(() => new Promise<void>((_resolve, reject) => { rejectSend = reject; }));
    h.sync.syncNow();
    // 让 lane 真正进入 send。
    await Promise.resolve();
    await Promise.resolve();
    h.sync.dispose();
    rejectSend!(new Error('resize 失败'));
    await h.sync.whenIdle();
    expect(h.timers).toEqual([]);
    expect(h.errors).toEqual([]);
    h.sync.syncNow();
    await h.sync.whenIdle();
    expect(h.errors).toEqual([]);
  });

  it('会话过期后排队尝试不发送、不重试', async () => {
    let sends = 0;
    const h = harness(async () => { sends += 1; });
    h.setCurrent(false);
    h.sync.syncNow();
    await h.sync.whenIdle();
    expect(sends).toBe(0);
    expect(h.timers).toEqual([]);
    expect(h.errors).toEqual([]);
  });
});
