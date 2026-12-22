/**
 * 设置页操作执行（issue #127）。
 *
 * 操作可能部分成功后才失败（如 MCP「添加并探测」添加成功、探测抛错），
 * 因此无论成败都必须刷新列表，让界面与后端一致，避免用户看不到已添加
 * 的条目而重试重复添加。失败只设置错误提示，不掩盖已生效的变更。
 */
export interface SettingsActionHooks {
  /** 刷新设置页背后的快照（引擎/MCP/策略等列表）。 */
  onChanged: () => void;
  setError: (message: string) => void;
  setBusy: (busy: boolean) => void;
}

export async function runSettingsAction(
  action: () => Promise<void>,
  hooks: SettingsActionHooks,
): Promise<void> {
  hooks.setError('');
  hooks.setBusy(true);
  try {
    await action();
  } catch (error) {
    hooks.setError(String(error));
  } finally {
    try {
      hooks.onChanged();
    } finally {
      hooks.setBusy(false);
    }
  }
}
