/**
 * revision 轮询的断连判定（issue #94）与单飞守卫（issue #149）。
 *
 * 单次轮询失败可能只是环境切换瞬间的抖动，不打扰用户；连续失败达到
 * 阈值才判定断连并提示一次，避免界面长期保持旧 ready 状态与旧数据。
 * 失败后首次轮询成功视为恢复，调用方应立即刷新快照确认数据，
 * 而不是等 revision 恰好变化。
 *
 * 轮询本身单飞：上一次请求未返回时跳过本轮，不再发出新请求。WSL
 * 慢操作或读超时期间若每 1.2 秒无条件发请求，请求会在后端堆积，
 * 恢复后逐个串行执行、把用户命令排在其后；跳过重叠轮询后，至多
 * 一个 revision 请求在途，断连判定也只按实际发出的请求计数。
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

/**
 * 单飞 revision 轮询器：tick() 在上一次请求未结算时直接跳过
 * （返回 false、不发出请求），结算后下一轮才恢复发出。成功与
 * 失败都释放守卫，失败不会把轮询永久卡住。
 */
export class RevisionPoller {
  private inFlight = false;

  constructor(
    private readonly fetchRevision: () => Promise<number>,
    private readonly onRevision: (revision: number) => void,
    private readonly onFailure: (cause: unknown) => void,
  ) {}

  get isInFlight(): boolean {
    return this.inFlight;
  }

  /** 发起一轮轮询；已有请求在途时跳过并返回 false。 */
  async tick(): Promise<boolean> {
    if (this.inFlight) return false;
    this.inFlight = true;
    try {
      let revision: number;
      try {
        revision = await this.fetchRevision();
      } catch (cause) {
        // 只有请求本身失败才算轮询失败；成功回调抛错不误判为断连。
        this.onFailure(cause);
        return true;
      }
      this.onRevision(revision);
      return true;
    } finally {
      this.inFlight = false;
    }
  }
}
