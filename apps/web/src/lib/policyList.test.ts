import { describe, expect, it } from 'vitest';
import {
  applyPolicyLoad,
  applyPolicyLoadFailure,
  beginPolicyLoad,
  removePolicyFromList,
  showEmptyPolicies,
  visiblePolicies,
  type PolicyListState,
} from './policyList';
import type { Policy } from './types';

const deny: Policy = {
  id: 'p1',
  scope: 'global',
  pattern: 'mcp:prompt_send:*',
  decision: 'Deny',
  reason: '禁止外发',
};
const allow: Policy = {
  id: 'p2',
  scope: 'global',
  pattern: 'file:read:*',
  decision: 'Allow',
  reason: '只读放行',
};

const ready = (environment: string, policies: Policy[]): PolicyListState => ({
  environment,
  status: 'ready',
  policies,
  error: '',
});

describe('设置页审批策略列表', () => {
  it('删除成功后本地立即移除，重读校验以最新列表为准', () => {
    const before = ready('', [deny, allow]);
    const removed = removePolicyFromList(before, '', deny.id);
    expect(removed?.policies).toEqual([allow]);
    // 重读期间保留已移除后的列表，不闪回已删除策略
    const reloading = beginPolicyLoad(removed, '');
    expect(reloading.policies).toEqual([allow]);
    expect(showEmptyPolicies(reloading, '')).toBe(false);
    const verified = applyPolicyLoad(reloading, '', [allow]);
    expect(verified?.status).toBe('ready');
    expect(verified?.policies).toEqual([allow]);
  });

  it('环境切换后旧环境迟到响应不得覆盖新环境列表', () => {
    const local = ready('', [deny]);
    const switched = beginPolicyLoad(local, 'Ubuntu');
    expect(switched.policies).toEqual([]);
    expect(visiblePolicies(switched, 'Ubuntu')).toEqual([]);
    expect(visiblePolicies(local, 'Ubuntu')).toBeNull();
    // 旧环境的加载成功/失败/删除回执都不得落进新环境
    expect(applyPolicyLoad(switched, '', [deny])).toBe(switched);
    expect(applyPolicyLoadFailure(switched, '', 'boom')).toBe(switched);
    expect(removePolicyFromList(switched, '', deny.id)).toBe(switched);
    const loaded = applyPolicyLoad(switched, 'Ubuntu', [allow]);
    expect(loaded?.policies).toEqual([allow]);
  });

  it('加载失败不显示「还没有全局策略」，并保留上次已知列表', () => {
    const initial = applyPolicyLoadFailure(beginPolicyLoad(null, ''), '', '连接失败');
    expect(initial?.status).toBe('failed');
    expect(initial?.error).toBe('连接失败');
    expect(showEmptyPolicies(initial, '')).toBe(false);

    const reloadFailed = applyPolicyLoadFailure(
      beginPolicyLoad(ready('', [deny]), ''),
      '',
      '刷新失败',
    );
    expect(reloadFailed?.status).toBe('failed');
    expect(reloadFailed?.policies).toEqual([deny]);
    expect(showEmptyPolicies(reloadFailed, '')).toBe(false);
  });

  it('只有成功读到且确实为空时才显示空列表提示', () => {
    expect(showEmptyPolicies(beginPolicyLoad(null, ''), '')).toBe(false);
    expect(showEmptyPolicies(ready('', []), '')).toBe(true);
    expect(showEmptyPolicies(ready('', [deny]), '')).toBe(false);
    expect(showEmptyPolicies(ready('Ubuntu', []), '')).toBe(false);
    expect(showEmptyPolicies(null, '')).toBe(false);
  });

  it('重新打开设置时清空旧列表重读，不冒充当前边界', () => {
    const reopened = beginPolicyLoad(ready('', [deny]), '', true);
    expect(reopened.status).toBe('loading');
    expect(reopened.policies).toEqual([]);
    expect(showEmptyPolicies(reopened, '')).toBe(false);
  });
});
