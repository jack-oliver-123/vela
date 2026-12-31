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
