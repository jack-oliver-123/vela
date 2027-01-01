import { describe, expect, it, vi } from 'vitest';
import {
  canLaunchSession,
  branchListStatus,
  canOfferSessionLaunch,
  effectiveManagedMode,
  isolationAvailable,
  composerBlockReason,
  homepageShowsAddRepoCard,
  launchSession,
  NEED_REPO_TO_START,
  reusablePendingSessionWorkspace,
  rollbackSessionWorkspace,
  previewForRepository,
} from './sessionLaunch';

describe('会话启动', () => {
  it('切换项目后不沿用上一个项目的配置预览或信任哈希', () => {
    const preview = { repoId: 'a', hash: 'same-content-hash', config: 'verify: []' };
    expect(previewForRepository(preview, 'a')).toBe(preview);
    expect(previewForRepository(preview, 'b')).toBeNull();
    expect(previewForRepository(preview, null)).toBeNull();
  });

  it('仅允许空闲状态下用已信任仓库和已验证 Agent 启动非空任务', () => {
    expect(canLaunchSession(' 修复回归 ', true, 'verified', false)).toBe(true);
    expect(canLaunchSession('   ', true, 'verified', false)).toBe(false);
    expect(canLaunchSession('修复回归', false, 'verified', false)).toBe(false);
    expect(canLaunchSession('修复回归', true, 'failed', false)).toBe(false);
    expect(canLaunchSession('修复回归', true, undefined, false)).toBe(false);
    expect(canLaunchSession('修复回归', true, 'verified', true)).toBe(false);
  });

  it('未绑定仓库或普通文件夹时隔离不可用，开关不显示为选中（#462）', () => {
    expect(isolationAvailable(null)).toBe(false);
    expect(isolationAvailable({ isGit: false })).toBe(false);
    expect(isolationAvailable({ isGit: true })).toBe(true);
    expect(effectiveManagedMode(true, null)).toBe(false);
    expect(effectiveManagedMode(true, { isGit: false })).toBe(false);
    expect(effectiveManagedMode(true, { isGit: true })).toBe(true);
    expect(effectiveManagedMode(false, { isGit: true })).toBe(false);
  });

  it('普通文件夹残留 managed=true 时分支状态为 unavailable，不永久 loading（#462）', () => {
    const effectiveManaged = effectiveManagedMode(true, { isGit: false });
    expect(branchListStatus({ effectiveManaged, trusted: true, loaded: null }))
      .toBe('unavailable');
    expect(branchListStatus({ effectiveManaged: true, trusted: true, loaded: null }))
      .toBe('loading');
    expect(branchListStatus({ effectiveManaged: true, trusted: false, loaded: null }))
      .toBe('unavailable');
    expect(branchListStatus({ effectiveManaged: true, trusted: true, loaded: { error: true } }))
      .toBe('error');
    expect(branchListStatus({ effectiveManaged: true, trusted: true, loaded: { error: false } }))
      .toBe('ready');
  });

  it('没有仓库时首页仍显示任务输入，添加仓库卡只在主动打开时出现', () => {
    expect(homepageShowsAddRepoCard(false)).toBe(false);
    expect(homepageShowsAddRepoCard(true)).toBe(true);
  });

  it('未绑定仓库时允许提交非空任务，以便说明需要先添加仓库', () => {
    expect(NEED_REPO_TO_START).toBe('开始这个任务需要先添加仓库。');
    expect(canOfferSessionLaunch('先看一下现状', null, false, 'verified', false)).toBe(true);
    expect(canOfferSessionLaunch('   ', null, false, 'verified', false)).toBe(false);
    expect(canOfferSessionLaunch('先看一下现状', null, false, 'verified', true)).toBe(false);
    expect(canOfferSessionLaunch('先看一下现状', 'repo-1', false, 'verified', false)).toBe(false);
    expect(canOfferSessionLaunch('先看一下现状', 'repo-1', true, 'verified', false)).toBe(true);
  });

  it('已选仓库未信任时 composer 明示阻塞原因，信任后解除', () => {
    expect(composerBlockReason(true, false, 'ready')).toBe('请先信任该仓库，才能开始任务。');
    expect(composerBlockReason(true, false, 'failed')).toBe('无法读取该仓库的配置，请先重新读取。');
    expect(composerBlockReason(true, false, 'loading')).toBe('正在读取该仓库的配置…');
    expect(composerBlockReason(true, false, 'missing')).toBe('正在读取该仓库的配置…');
    expect(composerBlockReason(true, true, 'ready')).toBeNull();
    expect(composerBlockReason(false, false, 'missing')).toBeNull();
  });

  it('创建失败时不发送消息，调用者保留原草稿', async () => {
    const send = vi.fn();
    await expect(launchSession(() => Promise.reject(new Error('创建失败')), send))
      .rejects.toThrow('创建失败');
    expect(send).not.toHaveBeenCalled();
  });

  it('回滚失败留下的会话工作区只在同一环境复用（#461）', () => {
    const pending = { scope: 'windows\0C:\\home', repoId: 'repo-1' };
    expect(reusablePendingSessionWorkspace(pending, 'windows\0C:\\home')).toBe('repo-1');
    expect(reusablePendingSessionWorkspace(pending, 'wsl\0/home')).toBeNull();
    expect(reusablePendingSessionWorkspace(pending, null)).toBeNull();
    expect(reusablePendingSessionWorkspace(null, 'windows\0C:\\home')).toBeNull();
  });

  it('建任务失败回滚会话工作区，回滚失败才留待复用（#461）', async () => {
    const discard = vi.fn(async () => undefined);
    await expect(rollbackSessionWorkspace('repo-1', 'scope', discard)).resolves.toBeNull();
    expect(discard).toHaveBeenCalledWith('repo-1');
    const failing = vi.fn(async () => { throw new Error('删除失败'); });
    await expect(rollbackSessionWorkspace('repo-1', 'scope', failing))
      .resolves.toEqual({ scope: 'scope', repoId: 'repo-1' });
    await expect(rollbackSessionWorkspace('repo-1', null, failing)).resolves.toBeNull();
  });

  it('首条消息失败时保留既有会话 ID，重试不创建新会话', async () => {
    const cause = new Error('发送失败');
    const create = vi.fn(async () => 'task-1');
    const send = vi.fn().mockRejectedValueOnce(cause).mockResolvedValueOnce(undefined);
    const result = await launchSession(create, send);
    expect(result).toEqual({ id: 'task-1', failure: { cause } });
    await send(result.id);
    expect(create).toHaveBeenCalledTimes(1);
    expect(send.mock.calls).toEqual([['task-1'], ['task-1']]);
  });
});
