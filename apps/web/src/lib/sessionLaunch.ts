export function previewForRepository<T extends { repoId: string }>(preview: T | null, repoId: string | null): T | null {
  return preview?.repoId === repoId ? preview : null;
}

export function canLaunchSession(text: string, trusted: boolean, engineStatus: string | undefined, busy: boolean) {
  return text.trim().length > 0 && trusted && engineStatus === 'verified' && !busy;
}

/** 首页主路径始终是任务输入；添加仓库只在用户主动打开时出现。 */
export function homepageShowsAddRepoCard(addingRepo: boolean) {
  return addingRepo;
}

export const NEED_REPO_TO_START = '开始这个任务需要先添加仓库。';

export type RepoPreviewState = 'ready' | 'loading' | 'failed' | 'missing';

/**
 * 已选仓库但尚不能开始任务时，composer 必须明示原因而不是静默禁用发送。
 * 未选仓库走 NEED_REPO_TO_START 的提交提示，已信任则不阻塞输入。
 */
export function composerBlockReason(
  hasSelectedRepo: boolean,
  trusted: boolean,
  previewState: RepoPreviewState,
): string | null {
  if (!hasSelectedRepo || trusted) return null;
  switch (previewState) {
    case 'ready':
      return '请先信任该仓库，才能开始任务。';
    case 'failed':
      return '无法读取该仓库的配置，请先重新读取。';
    case 'loading':
    case 'missing':
      return '正在读取该仓库的配置…';
  }
}

/** 未绑定仓库时仍允许点发送，以便给出需要仓库的原因；已绑定仓库时沿用信任与引擎门禁。 */
export function canOfferSessionLaunch(
  text: string,
  repoId: string | null,
  trusted: boolean,
  engineStatus: string | undefined,
  busy: boolean,
) {
  if (!repoId) return text.trim().length > 0 && !busy;
  return canLaunchSession(text, trusted, engineStatus, busy);
}

export async function launchSession(
  create: () => Promise<string>,
  send: (id: string) => Promise<void>,
): Promise<{ id: string; failure?: { cause: unknown } }> {
  const id = await create();
  try {
    await send(id);
    return { id };
  } catch (cause) {
    return { id, failure: { cause } };
  }
}

/** 建任务失败后没能回滚掉的会话工作区，绑环境以防跨环境串用（issue #461）。 */
export interface PendingSessionWorkspace {
  scope: string;
  repoId: string;
}

/** 只有同一环境留下的待复用会话工作区才能复用，其余一律新建。 */
export function reusablePendingSessionWorkspace(
  pending: PendingSessionWorkspace | null,
  scope: string | null,
): string | null {
  return pending && scope && pending.scope === scope ? pending.repoId : null;
}

/**
 * 建任务失败后回滚本次会话工作区：回滚成功返回 null（下次新建）；
 * 回滚失败保留待复用记录，下次重试复用同一工作区，不再堆孤儿。
 */
export async function rollbackSessionWorkspace(
  repoId: string,
  scope: string | null,
  discard: (repoId: string) => Promise<void>,
): Promise<PendingSessionWorkspace | null> {
  try {
    await discard(repoId);
    return null;
  } catch {
    return scope ? { scope, repoId } : null;
  }
}

/**
 * 隔离工作树只对已选中的 Git 仓库可用：未绑定仓库或普通文件夹时
 * 开关不得显示为可用/选中（issue #462 第 1 条）。
 */
export function isolationAvailable(
  selectedRepo: { isGit?: boolean } | null,
): boolean {
  return !!selectedRepo && selectedRepo.isGit !== false;
}

export function effectiveManagedMode(
  managed: boolean,
  selectedRepo: { isGit?: boolean } | null,
): boolean {
  return managed && isolationAvailable(selectedRepo);
}

export type BranchListStatus = 'loading' | 'error' | 'ready' | 'unavailable';

/**
 * 分支弹层状态必须按生效的隔离模式判断：普通文件夹即使开关状态
 * 残留 managed=true，也不会去读分支，状态只能是 unavailable，
 * 不能永久停在 loading（issue #462 第 2 条）。
 */
export function branchListStatus(input: {
  effectiveManaged: boolean;
  trusted: boolean;
  loaded: { error: boolean } | null;
}): BranchListStatus {
  if (!input.effectiveManaged || !input.trusted) return 'unavailable';
  if (!input.loaded) return 'loading';
  return input.loaded.error ? 'error' : 'ready';
}
