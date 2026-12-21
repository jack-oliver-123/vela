import type { Policy } from './types';

/**
 * 设置页审批策略列表状态机（issue #89）。
 *
 * 列表绑定环境（本地为 ''，WSL 为发行版名）：环境切换后旧环境
 * 的迟到响应不得覆盖新环境列表；删除成功后先本地移除再重新
 * 读取校验；加载失败时保留上次已知列表并标记失败，绝不把
 * 「没读到」显示成「还没有全局策略」。
 */
export interface PolicyListState {
  environment: string;
  status: 'loading' | 'ready' | 'failed';
  policies: Policy[];
  error: string;
}

/**
 * 开始一次加载。同环境刷新（如删除/添加后重读）保留当前列表，
 * 避免闪烁成空列表；切换环境或 reset（重新打开设置）时清空，
 * 不让旧环境/旧会话的策略冒充当前边界。
 */
export function beginPolicyLoad(
  prev: PolicyListState | null,
  environment: string,
  reset = false,
): PolicyListState {
  const keep = !reset && prev !== null && prev.environment === environment;
  return {
    environment,
    status: 'loading',
    policies: keep ? prev.policies : [],
    error: '',
  };
}

/** 加载成功落盘；环境已切换时丢弃迟到响应。 */
export function applyPolicyLoad(
  prev: PolicyListState | null,
  environment: string,
  policies: Policy[],
): PolicyListState | null {
  if (!prev || prev.environment !== environment) return prev;
  return { environment, status: 'ready', policies, error: '' };
}

/** 加载失败：保留上次已知列表（同环境时），并记录失败原因。 */
export function applyPolicyLoadFailure(
  prev: PolicyListState | null,
  environment: string,
  error: string,
): PolicyListState | null {
  if (!prev || prev.environment !== environment) return prev;
  return { environment, status: 'failed', policies: prev.policies, error };
}

/**
 * 后端已确认删除后本地移除该条，随后再重读校验；
 * 环境已切换时不改动新环境列表。
 */
export function removePolicyFromList(
  prev: PolicyListState | null,
  environment: string,
  id: string,
): PolicyListState | null {
  if (!prev || prev.environment !== environment) return prev;
  return { ...prev, policies: prev.policies.filter((policy) => policy.id !== id) };
}

/** 当前环境可显示的列表；状态属于其他环境时返回 null（显示加载中）。 */
export function visiblePolicies(
  state: PolicyListState | null,
  environment: string,
): Policy[] | null {
  if (!state || state.environment !== environment) return null;
  return state.policies;
}

/** 只有成功读到且确实为空时才显示「还没有全局策略」。 */
export function showEmptyPolicies(
  state: PolicyListState | null,
  environment: string,
): boolean {
  return (
    state !== null &&
    state.environment === environment &&
    state.status === 'ready' &&
    state.policies.length === 0
  );
}
