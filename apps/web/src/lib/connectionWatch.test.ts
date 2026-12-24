import { describe, expect, it } from 'vitest';
import { REVISION_FAILURE_THRESHOLD, RevisionPoller, RevisionPollWatch } from './connectionWatch';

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

describe('revision 轮询单飞守卫（issue #149）', () => {
  it('上一次请求未返回时跳过重叠轮询，不堆积请求', async () => {
    let resolveFetch: (revision: number) => void = () => {};
    let fetches = 0;
    const seen: number[] = [];
    const poller = new RevisionPoller(
      () => {
        fetches += 1;
        return new Promise<number>((resolve) => { resolveFetch = resolve; });
      },
      (revision) => seen.push(revision),
      () => { throw new Error('不应失败'); },
    );
    const first = poller.tick();
    expect(poller.isInFlight).toBe(true);
    // 慢操作期间 interval 反复触发：全部跳过，只发出一个请求。
    await expect(poller.tick()).resolves.toBe(false);
    await expect(poller.tick()).resolves.toBe(false);
    expect(fetches).toBe(1);
    expect(seen).toEqual([]);
    resolveFetch(7);
    await expect(first).resolves.toBe(true);
    expect(seen).toEqual([7]);
    expect(poller.isInFlight).toBe(false);
    // 结算后下一轮恢复发出。
    const next = poller.tick();
    expect(fetches).toBe(2);
    resolveFetch(8);
    await expect(next).resolves.toBe(true);
    expect(seen).toEqual([7, 8]);
  });

  it('请求失败只报一次且释放守卫，下一轮可重试', async () => {
    let fetches = 0;
    const failures: unknown[] = [];
    const poller = new RevisionPoller(
      () => {
        fetches += 1;
        return Promise.reject(new Error('读超时'));
      },
      () => { throw new Error('不应成功'); },
      (cause) => failures.push(cause),
    );
    await expect(poller.tick()).resolves.toBe(true);
    expect(poller.isInFlight).toBe(false);
    expect(failures).toHaveLength(1);
    // 失败后不卡死：下一轮照常发出，断连计数按实际请求走。
    await expect(poller.tick()).resolves.toBe(true);
    expect(fetches).toBe(2);
    expect(failures).toHaveLength(2);
  });
});
