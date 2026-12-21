/**
 * revision 轮询的断连判定（issue #94）。
 *
 * 单次轮询失败可能只是环境切换瞬间的抖动，不打扰用户；连续失败达到
 * 阈值才判定断连并提示一次，避免界面长期保持旧 ready 状态与旧数据。
 * 失败后首次轮询成功视为恢复，调用方应立即刷新快照确认数据，
 * 而不是等 revision 恰好变化。
 */
export const REVISION_FAILURE_THRESHOLD = 3;

export function connectionLostMessage(cause: unknown): string {
  return `与核心的连接已中断，界面数据可能已过期：${String(cause)}。正在自动重试，恢复后会自动刷新。`;
}

export class RevisionPollWatch {
  private consecutiveFailures = 0;
  private unavailable = false;

  /**
   * 记录一次轮询失败。仅在首次跨过阈值判定断连时返回提示文案，
   * 持续失败期间不重复提示；未达阈值返回 null。
   */
  recordFailure(cause: unknown): string | null {
    this.consecutiveFailures += 1;
    if (this.unavailable || this.consecutiveFailures < REVISION_FAILURE_THRESHOLD) {
      return null;
    }
    this.unavailable = true;
    return connectionLostMessage(cause);
  }

  /**
   * 记录一次轮询成功。只要此前有过失败就返回 true，表示需要立即
   * 刷新快照确认恢复（revision 未变化也一样）；一直正常时返回 false。
   */
  recordSuccess(): boolean {
    const recovering = this.consecutiveFailures > 0;
    this.consecutiveFailures = 0;
    this.unavailable = false;
    return recovering;
  }

  get isUnavailable(): boolean {
    return this.unavailable;
  }
}
