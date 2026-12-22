import { describe, expect, it, vi } from 'vitest';
import {
  refreshUnconfirmedMessage,
  retryRefreshOnly,
  runOperationThenRefresh,
  type RefreshOutcome,
} from './operationSync';

describe('操作结果与状态刷新分离', () => {
  it('操作成功、刷新失败时保留未确认结果，仅重试刷新不重发操作', async () => {
    const cause = new Error('快照读取失败');
    const action = vi.fn(async () => {});
    const refresh = vi.fn<() => Promise<RefreshOutcome>>()
      .mockResolvedValueOnce({ status: 'failed', cause })
      .mockResolvedValueOnce({ status: 'refreshed' });

    const outcome = await runOperationThenRefresh(action, undefined, refresh);
    expect(outcome).toEqual({ status: 'refresh-unconfirmed', cause });
    expect(refreshUnconfirmedMessage(cause)).toContain('操作已完成，但状态刷新失败');
    expect(refreshUnconfirmedMessage(cause)).toContain('不要重复操作');

    await expect(retryRefreshOnly(refresh)).resolves.toEqual({ status: 'refreshed' });
    expect(action).toHaveBeenCalledTimes(1);
    expect(refresh).toHaveBeenCalledTimes(2);
  });

  it('操作成功且刷新成功时报告已刷新', async () => {
    const after = vi.fn();
    await expect(runOperationThenRefresh(
      async () => {},
      after,
      async () => ({ status: 'refreshed' }),
    )).resolves.toEqual({ status: 'refreshed' });
    expect(after).toHaveBeenCalledTimes(1);
  });

  it('刷新被更新请求取代时按未确认处理，不冒充已刷新', async () => {
    await expect(runOperationThenRefresh(
      async () => {},
      undefined,
      async () => ({ status: 'superseded' }),
    )).resolves.toEqual({ status: 'refresh-unconfirmed', cause: undefined });
    expect(refreshUnconfirmedMessage()).toBe(
      '操作已完成，但状态刷新失败。请仅重新刷新，不要重复操作。',
    );
  });

  it('操作失败时不刷新，也不执行成功后回调', async () => {
    const cause = new Error('操作失败');
    const after = vi.fn();
    const refresh = vi.fn(async (): Promise<RefreshOutcome> => ({ status: 'refreshed' }));
    await expect(runOperationThenRefresh(
      () => Promise.reject(cause),
      after,
      refresh,
    )).resolves.toEqual({ status: 'action-failed', cause });
    expect(after).not.toHaveBeenCalled();
    expect(refresh).not.toHaveBeenCalled();
  });
});
