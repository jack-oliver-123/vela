import { describe, expect, it } from 'vitest';
import { TerminalResizeTracker } from './terminalResize';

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
