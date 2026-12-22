import { describe, expect, it } from 'vitest';
import { OperationGate } from './operationFlight';

describe('桌面操作防重入', () => {
  it('同一时刻只允许一个操作在飞，并发调用被拒绝而非排队', () => {
    const gate = new OperationGate();
    expect(gate.busy).toBe(false);
    expect(gate.tryBegin()).toBe(true);
    expect(gate.busy).toBe(true);
    // 连点审批、或审批与停止/归档并发时，第二次调用不得进入通道。
    expect(gate.tryBegin()).toBe(false);
    expect(gate.tryBegin()).toBe(false);
    gate.end();
    expect(gate.busy).toBe(false);
    expect(gate.tryBegin()).toBe(true);
    gate.end();
  });

  it('空闲时重复释放不破坏后续占用', () => {
    const gate = new OperationGate();
    gate.end();
    gate.end();
    expect(gate.tryBegin()).toBe(true);
    expect(gate.tryBegin()).toBe(false);
    gate.end();
    expect(gate.busy).toBe(false);
  });

  it('审批决定发出即锁定该 request，先允许再拒绝只生效一次', () => {
    const gate = new OperationGate();
    expect(gate.tryLockApproval('req-1')).toBe(true);
    expect(gate.isApprovalLocked('req-1')).toBe(true);
    expect(gate.tryLockApproval('req-1')).toBe(false);
    expect(gate.lockedApprovalRequests()).toEqual(new Set(['req-1']));
  });

  it('决定失败解锁后可重试，不同 request 互不影响', () => {
    const gate = new OperationGate();
    expect(gate.tryLockApproval('req-1')).toBe(true);
    expect(gate.tryLockApproval('req-2')).toBe(true);
    gate.unlockApproval('req-1');
    expect(gate.isApprovalLocked('req-1')).toBe(false);
    expect(gate.isApprovalLocked('req-2')).toBe(true);
    expect(gate.tryLockApproval('req-1')).toBe(true);
    expect(gate.lockedApprovalRequests()).toEqual(new Set(['req-1', 'req-2']));
  });
});
