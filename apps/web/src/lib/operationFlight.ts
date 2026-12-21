/**
 * 桌面操作防重入门（issue #90）。
 *
 * `busy` 是 React state，连点或先允许再拒绝时第二次点击可能赶在
 * 重渲染禁用按钮之前发出；这里用同步标记做唯一裁决：同一时刻只
 * 允许一个桌面操作在飞，并发调用直接被拒绝（不排队、不重发），
 * 因此先结束的操作也不会提前清掉另一个操作的 busy。
 *
 * 审批决定另按 request 锁定：决定发出即锁定该 request，成功后
 * 即使快照刷新未确认、旧审批卡仍在界面上，也不得对同一 request
 * 再发第二次决定；决定失败或调用被拒时由调用方解锁，允许重试。
 */
export class OperationGate {
  private running = false;
  private lockedApprovals = new Set<string>();

  /** 尝试占用操作通道；已有操作在飞时返回 false，调用方应放弃本次操作。 */
  tryBegin(): boolean {
    if (this.running) return false;
    this.running = true;
    return true;
  }

  /** 释放操作通道。只有 tryBegin 成功的调用方才能调用；空闲时重复释放无副作用。 */
  end(): void {
    this.running = false;
  }

  get busy(): boolean {
    return this.running;
  }

  /** 锁定一个审批 request；已被锁定时返回 false，说明决定已发出，不得再发。 */
  tryLockApproval(request: string): boolean {
    if (this.lockedApprovals.has(request)) return false;
    this.lockedApprovals.add(request);
    return true;
  }

  /** 解锁审批 request（决定失败或未真正发出时），允许用户重试。 */
  unlockApproval(request: string): void {
    this.lockedApprovals.delete(request);
  }

  isApprovalLocked(request: string): boolean {
    return this.lockedApprovals.has(request);
  }

  /** 已锁定 request 的快照，供界面渲染禁用态。 */
  lockedApprovalRequests(): ReadonlySet<string> {
    return new Set(this.lockedApprovals);
  }
}
