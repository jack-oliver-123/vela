import { sameTerminalSize, type TerminalSize } from './terminalSize';

/** 一次已排队/在飞 resize 的凭据；只有它能结算自己那次尝试。 */
export interface TerminalResizeAttempt {
  readonly size: TerminalSize;
  readonly epoch: number;
  readonly seq: number;
}

/**
 * ConPTY 尺寸同步记账（PR #306 审核）。
 *
 * `applied` 只在 resize 真正成功（或终端以该尺寸打开）后才更新：
 * 调用失败或被跳过时尺寸不算已发送，后续同行列的观察必须能重试，
 * 否则 ConPTY 会停在旧尺寸。`pending` 记录最新一次排队/在飞的尝试，
 * 用于去重，避免同尺寸在等待期间被重复排队。
 */
export class TerminalResizeTracker {
  private applied: TerminalSize | undefined;
  private appliedSeq = 0;
  private pending: TerminalResizeAttempt | undefined;
  private epoch = 0;
  private seq = 0;

  /** 终端以该尺寸打开成功：该尺寸即 ConPTY 当前尺寸。 */
  markApplied(size: TerminalSize): void {
    this.applied = size;
    this.appliedSeq = ++this.seq;
  }

  /**
   * 尝试排队一次 resize。尺寸已生效或已有同尺寸尝试在飞时返回
   * undefined（无需发送）；否则返回凭据，调用方须以 succeed/fail 结算。
   */
  tryBegin(size: TerminalSize): TerminalResizeAttempt | undefined {
    if (this.pending && sameTerminalSize(this.pending.size, size)) return undefined;
    // Returning to the applied size while a different resize is still
    // pending must queue a revert, or that resize landing would leave
    // ConPTY at the intermediate size with nothing rechecking the pane.
    if (!this.pending && sameTerminalSize(this.applied, size)) return undefined;
    const attempt: TerminalResizeAttempt = { size, epoch: this.epoch, seq: ++this.seq };
    this.pending = attempt;
    return attempt;
  }

  /** resize 调用成功：该尺寸成为已生效尺寸。过期凭据（reset 后）忽略。 */
  succeed(attempt: TerminalResizeAttempt): void {
    if (attempt.epoch !== this.epoch) return;
    if (attempt.seq > this.appliedSeq) {
      this.applied = attempt.size;
      this.appliedSeq = attempt.seq;
    }
    if (this.pending === attempt) this.pending = undefined;
  }

  /** resize 调用失败或被跳过：不记为已发送，同尺寸之后可重试。 */
  fail(attempt: TerminalResizeAttempt): void {
    if (this.pending === attempt) this.pending = undefined;
  }

  /** 该尺寸是否已是 ConPTY 当前生效尺寸（无需再发送）。 */
  isApplied(size: TerminalSize): boolean {
    return sameTerminalSize(this.applied, size);
  }

  /** 是否有排队/在飞的尝试尚未结算。 */
  hasPending(): boolean {
    return this.pending !== undefined;
  }

  /**
   * 关闭失败、终端仍开着时调用：作废关闭期间排队但被跳过的尝试
   * （其凭据结算不再影响记账），保留已生效尺寸，使观察者重启后
   * 能立即以当前容器尺寸重试。
   */
  invalidatePending(): void {
    this.epoch += 1;
    this.pending = undefined;
  }

  /** 终端关闭成功：清空记账，下次打开重新开始。 */
  reset(): void {
    this.epoch += 1;
    this.applied = undefined;
    this.appliedSeq = 0;
    this.pending = undefined;
  }
}

/**
 * resize 失败后的自动重试退避（毫秒）。有界：用尽后不再自动重试，
 * 错误保持可见，等下一次面板尺寸变化或重开终端再同步——终端已死
 * （helper 退出）时无限重试只会刷错误。
 */
export const TERMINAL_RESIZE_RETRY_DELAYS_MS: readonly number[] = [600, 1800, 5000, 12000];

/**
 * 第 `consecutiveFailures` 次连续失败后下一次重试的等待；预算用尽
 * 返回 undefined。失败计数从 1 起。
 */
export function terminalResizeRetryDelayMs(consecutiveFailures: number): number | undefined {
  if (consecutiveFailures < 1) return undefined;
  return TERMINAL_RESIZE_RETRY_DELAYS_MS[consecutiveFailures - 1];
}

export interface TerminalResizeSyncOptions {
  tracker: TerminalResizeTracker;
  /** 测量当前面板应有的行列；测不出返回 undefined。重试时重新测量，不用失败时的旧尺寸。 */
  measure: () => TerminalSize | undefined;
  /** 真正发送一次 resize；失败抛错。 */
  send: (size: TerminalSize) => Promise<void>;
  /** 本同步器是否仍属于当前终端会话（关闭/切换任务后为 false，排队尝试直接作废不重试）。 */
  isCurrent: () => boolean;
  /** 一次 resize 失败且仍是当前会话时回调；willRetry 表示已安排自动重试。 */
  onError?: (error: unknown, willRetry: boolean) => void;
  /** 一次 resize 成功时回调（组件据此清掉自己那条错误提示）。 */
  onSuccess?: () => void;
  /** 可注入的定时器，测试用；默认全局 setTimeout/clearTimeout。 */
  schedule?: (callback: () => void, delayMs: number) => unknown;
  cancel?: (handle: unknown) => void;
}

/**
 * 终端 resize 同步编排（#328）。
 *
 * 此前 sync() 只由 ResizeObserver 触发：失败后 tracker 允许同尺寸
 * 重试，但面板尺寸不变时观察者不再触发，没有产生「之后」的事件，
 * ConPTY 长期停在旧尺寸。本控制器在失败后按有界退避主动重试，
 * 重试时重新测量当前面板；目标尺寸变化重置退避预算；面板回到已
 * 生效尺寸时取消待重试；dispose 或会话过期后不再重试。发送仍串行
 * 排队，记账仍走 TerminalResizeTracker。
 */
export class TerminalResizeSync {
  private readonly options: TerminalResizeSyncOptions;
  private lane: Promise<void> = Promise.resolve();
  private retryHandle: unknown;
  private failures = 0;
  private lastFailedSize: TerminalSize | undefined;
  private disposed = false;

  constructor(options: TerminalResizeSyncOptions) {
    this.options = options;
  }

  /** 测量当前面板并同步一次（ResizeObserver 回调入口）。 */
  syncNow(): void {
    if (this.disposed) return;
    const size = this.options.measure();
    if (size) this.request(size);
  }

  /** 同步到指定尺寸；已生效/同尺寸在飞时由 tracker 去重。 */
  request(size: TerminalSize): void {
    if (this.disposed) return;
    const { tracker } = this.options;
    const attempt = tracker.tryBegin(size);
    if (!attempt) {
      // 面板已回到生效尺寸：几何已正确，待重试与退避预算一并取消。
      // 同尺寸尝试在飞时 isApplied 为 false，不误取消。
      if (tracker.isApplied(size) && !tracker.hasPending()) this.clearRetryBudget();
      return;
    }
    this.lane = this.lane.then(() => this.run(attempt));
  }

  /** 等已排队/在飞的 resize 全部结算（不含尚未触发的退避重试）。 */
  whenIdle(): Promise<void> {
    return this.lane;
  }

  /** 取消待重试；之后 syncNow/request 不再发送，在飞失败也不再安排重试或报错。 */
  dispose(): void {
    this.disposed = true;
    this.cancelRetry();
  }

  private async run(attempt: TerminalResizeAttempt): Promise<void> {
    const { tracker, send, isCurrent } = this.options;
    if (this.disposed || !isCurrent()) {
      tracker.fail(attempt);
      return;
    }
    try {
      await send(attempt.size);
    } catch (error) {
      tracker.fail(attempt);
      if (this.disposed || !isCurrent()) return;
      // 目标尺寸变了是新一轮同步，退避预算从头计；同尺寸连续失败才累进。
      this.failures = sameTerminalSize(this.lastFailedSize, attempt.size)
        ? this.failures + 1
        : 1;
      this.lastFailedSize = attempt.size;
      const delay = terminalResizeRetryDelayMs(this.failures);
      this.options.onError?.(error, delay !== undefined);
      if (delay !== undefined) this.scheduleRetry(delay);
      return;
    }
    tracker.succeed(attempt);
    this.clearRetryBudget();
    if (!this.disposed && isCurrent()) this.options.onSuccess?.();
  }

  private scheduleRetry(delayMs: number): void {
    this.cancelRetry();
    const schedule = this.options.schedule
      ?? ((callback: () => void, ms: number) => globalThis.setTimeout(callback, ms));
    this.retryHandle = schedule(() => {
      this.retryHandle = undefined;
      // 重新测量：等待期间面板可能已变到别的尺寸，旧失败尺寸不再作数。
      this.syncNow();
    }, delayMs);
  }

  private cancelRetry(): void {
    if (this.retryHandle === undefined) return;
    const cancel = this.options.cancel
      ?? ((handle: unknown) => globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>));
    cancel(this.retryHandle);
    this.retryHandle = undefined;
  }

  private clearRetryBudget(): void {
    this.cancelRetry();
    this.failures = 0;
    this.lastFailedSize = undefined;
  }
}
