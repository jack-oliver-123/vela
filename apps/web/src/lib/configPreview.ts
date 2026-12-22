export type ConfigPreviewState =
  | { repoId: string; status: 'ready'; hash: string; config: string }
  | { repoId: string; status: 'failed'; error: string };

/** 读取当前项目的 .vela.yaml 预览；失败也保留为可原地重读的状态，不抛出。 */
export async function readConfigPreview(
  repoId: string,
  read: (repoId: string) => Promise<[string, string]>,
): Promise<ConfigPreviewState> {
  try {
    const [hash, config] = await read(repoId);
    return { repoId, status: 'ready', hash, config };
  } catch (cause) {
    return { repoId, status: 'failed', error: String(cause) };
  }
}

export function configPreviewForRepository(
  state: ConfigPreviewState | null,
  repoId: string | null,
): ConfigPreviewState | null {
  return state?.repoId === repoId ? state : null;
}

/**
 * 用当前预览的摘要手动确认信任。读取失败或尚无预览时拒绝确认；
 * 摘要已变化被后端拒绝时触发重新读取预览，但绝不自动用新摘要重试信任，
 * 新配置必须由用户看过后再次手动确认。
 */
export async function trustConfigPreview(
  state: ConfigPreviewState | null,
  trust: (repoId: string, hash: string) => Promise<void>,
  reloadPreview: () => void,
): Promise<void> {
  if (!state || state.status !== 'ready') {
    throw new Error('配置尚未成功读取，请先重新读取配置。');
  }
  try {
    await trust(state.repoId, state.hash);
  } catch (cause) {
    reloadPreview();
    throw cause;
  }
}
