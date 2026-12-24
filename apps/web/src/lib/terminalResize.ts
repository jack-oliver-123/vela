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
