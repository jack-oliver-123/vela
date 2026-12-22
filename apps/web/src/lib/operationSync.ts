export type RefreshOutcome =
  | { status: 'refreshed' }
  | { status: 'superseded' }
  | { status: 'failed'; cause?: unknown };

export type OperationSyncOutcome =
  | { status: 'action-failed'; cause: unknown }
  | { status: 'refreshed' }
  | { status: 'refresh-unconfirmed'; cause?: unknown };

/**
 * 操作结果与同步结果分离：操作已成功时，刷新失败或被更新的刷新取代
 * 都不算操作失败，调用方应保留提示并只重试刷新，不得重发操作。
 */
export async function runOperationThenRefresh(
  action: () => Promise<void>,
  after: (() => void) | undefined,
  refresh: () => Promise<RefreshOutcome>,
): Promise<OperationSyncOutcome> {
  try {
    await action();
    after?.();
  } catch (cause) {
    return { status: 'action-failed', cause };
  }
  const outcome = await refresh();
  if (outcome.status === 'refreshed') return { status: 'refreshed' };
  return {
    status: 'refresh-unconfirmed',
    cause: outcome.status === 'failed' ? outcome.cause : undefined,
  };
}

/** 仅重新读取快照，不重发原操作。 */
export async function retryRefreshOnly(
  refresh: () => Promise<RefreshOutcome>,
): Promise<RefreshOutcome> {
  return refresh();
}

export function refreshUnconfirmedMessage(cause?: unknown): string {
  const detail = cause === undefined ? '' : `：${String(cause)}`;
  return `操作已完成，但状态刷新失败${detail}。请仅重新刷新，不要重复操作。`;
}
