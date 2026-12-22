import { describe, expect, it } from 'vitest';
import { REVISION_FAILURE_THRESHOLD, RevisionPollWatch } from './connectionWatch';

describe('revision 轮询断连判定', () => {
  it('连续失败达到阈值才提示断连，且只提示一次', () => {
    const watch = new RevisionPollWatch();
    for (let i = 1; i < REVISION_FAILURE_THRESHOLD; i += 1) {
      expect(watch.recordFailure(new Error('连接拒绝'))).toBeNull();
      expect(watch.isUnavailable).toBe(false);
    }
    const message = watch.recordFailure(new Error('连接拒绝'));
    expect(message).toContain('连接已中断');
    expect(message).toContain('连接拒绝');
    expect(watch.isUnavailable).toBe(true);
    // 持续失败不重复提示，避免刷屏。
    expect(watch.recordFailure(new Error('连接拒绝'))).toBeNull();
    expect(watch.isUnavailable).toBe(true);
  });

  it('失败后首次成功视为恢复，需要立即刷新确认', () => {
    const watch = new RevisionPollWatch();
    expect(watch.recordSuccess()).toBe(false);
    watch.recordFailure(new Error('抖动'));
    // 未达断连阈值的失败，恢复后也要刷新一次确认数据未过期。
    expect(watch.recordSuccess()).toBe(true);
    expect(watch.recordSuccess()).toBe(false);
  });

  it('断连恢复后再次连续失败会重新提示', () => {
    const watch = new RevisionPollWatch();
    for (let i = 0; i < REVISION_FAILURE_THRESHOLD; i += 1) {
      watch.recordFailure(new Error('断开'));
    }
    expect(watch.isUnavailable).toBe(true);
    expect(watch.recordSuccess()).toBe(true);
    expect(watch.isUnavailable).toBe(false);
    let message: string | null = null;
    for (let i = 0; i < REVISION_FAILURE_THRESHOLD; i += 1) {
      message = watch.recordFailure(new Error('又断开'));
    }
    expect(message).toContain('又断开');
  });
});
