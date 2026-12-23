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
