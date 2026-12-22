import { describe, expect, it, vi } from 'vitest';
import { runSettingsAction } from './settingsAction';

function hooks() {
  return {
    onChanged: vi.fn(),
    setError: vi.fn(),
    setBusy: vi.fn(),
  };
}

describe('设置页操作无论成败都刷新', () => {
  it('操作成功时刷新列表并清除 busy，不设错误', async () => {
    const h = hooks();
    await runSettingsAction(async () => {}, h);
    expect(h.onChanged).toHaveBeenCalledTimes(1);
    expect(h.setError).toHaveBeenCalledWith('');
    expect(h.setError).toHaveBeenCalledTimes(1);
    expect(h.setBusy.mock.calls).toEqual([[true], [false]]);
  });

  it('部分成功后失败（添加成功、探测抛错）仍刷新，已添加条目可见不致重复添加', async () => {
    const h = hooks();
    const added: string[] = [];
    await runSettingsAction(async () => {
      added.push('mcp-1');
      throw new Error('探测失败');
    }, h);
    expect(added).toEqual(['mcp-1']);
    expect(h.onChanged).toHaveBeenCalledTimes(1);
    expect(h.setError).toHaveBeenLastCalledWith('Error: 探测失败');
    expect(h.setBusy.mock.calls).toEqual([[true], [false]]);
  });

  it('操作一开始就失败也刷新，界面与后端保持一致', async () => {
    const h = hooks();
    await runSettingsAction(async () => {
      throw new Error('后端拒绝');
    }, h);
    expect(h.onChanged).toHaveBeenCalledTimes(1);
    expect(h.setError).toHaveBeenLastCalledWith('Error: 后端拒绝');
    expect(h.setBusy.mock.calls).toEqual([[true], [false]]);
  });
});
