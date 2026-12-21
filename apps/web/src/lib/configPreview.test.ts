import { describe, expect, it, vi } from 'vitest';
import {
  configPreviewForRepository,
  readConfigPreview,
  trustConfigPreview,
} from './configPreview';

describe('配置预览重读与信任确认', () => {
  it('读取失败后修正配置可原地重读，确认前不自动信任', async () => {
    const read = vi.fn()
      .mockRejectedValueOnce(new Error('.vela.yaml 解析失败'))
      .mockResolvedValueOnce(['hash-fixed', 'verify: []'] as [string, string]);
    const trust = vi.fn(async () => {});
    const reload = vi.fn();

    const failed = await readConfigPreview('repo-a', read);
    expect(failed).toEqual({ repoId: 'repo-a', status: 'failed', error: 'Error: .vela.yaml 解析失败' });
    await expect(trustConfigPreview(failed, trust, reload)).rejects.toThrow('重新读取配置');
    expect(trust).not.toHaveBeenCalled();

    const ready = await readConfigPreview('repo-a', read);
    expect(ready).toEqual({ repoId: 'repo-a', status: 'ready', hash: 'hash-fixed', config: 'verify: []' });
    expect(trust).not.toHaveBeenCalled();

    await trustConfigPreview(ready, trust, reload);
    expect(trust).toHaveBeenCalledTimes(1);
    expect(trust).toHaveBeenCalledWith('repo-a', 'hash-fixed');
    expect(reload).not.toHaveBeenCalled();
  });

  it('摘要变化后旧摘要被拒绝，只重读预览不自动重试，手动确认用新摘要', async () => {
    const read = vi.fn()
      .mockResolvedValueOnce(['hash-old', 'verify: []'] as [string, string])
      .mockResolvedValueOnce(['hash-new', 'verify: [cargo test]'] as [string, string]);
    const trust = vi.fn()
      .mockRejectedValueOnce(new Error('配置已变化'))
      .mockResolvedValueOnce(undefined);
    const reload = vi.fn();

    const stale = await readConfigPreview('repo-a', read);
    await expect(trustConfigPreview(stale, trust, reload)).rejects.toThrow('配置已变化');
    expect(trust).toHaveBeenCalledTimes(1);
    expect(trust).toHaveBeenCalledWith('repo-a', 'hash-old');
    expect(reload).toHaveBeenCalledTimes(1);

    const fresh = await readConfigPreview('repo-a', read);
    expect(fresh).toMatchObject({ status: 'ready', hash: 'hash-new' });
    expect(trust).toHaveBeenCalledTimes(1);

    await trustConfigPreview(fresh, trust, reload);
    expect(trust).toHaveBeenCalledTimes(2);
    expect(trust).toHaveBeenLastCalledWith('repo-a', 'hash-new');
  });

  it('切换项目后不沿用上一个项目的预览或读取失败状态', async () => {
    const ready = await readConfigPreview('repo-a', async () => ['h', 'c']);
    expect(configPreviewForRepository(ready, 'repo-a')).toBe(ready);
    expect(configPreviewForRepository(ready, 'repo-b')).toBeNull();
    expect(configPreviewForRepository(ready, null)).toBeNull();
    expect(configPreviewForRepository(null, 'repo-a')).toBeNull();
  });
});
