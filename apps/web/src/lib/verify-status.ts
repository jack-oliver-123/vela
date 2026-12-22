// 验收步骤状态与 core 对齐（crates/vela-core/src/jobs.rs）：
// running / passed / failed / skipped / timeout / cancelled。
// 只有 passed 才是成功；timeout/cancelled/skipped/未知状态不得显示为绿（issue #110）。
export type VerifyStatusTone = 'running' | 'danger' | 'success' | 'muted';

export function verifyStatusLabel(status: string): string {
  switch (status) {
    case 'running': return '进行中';
    case 'failed': return '失败';
    case 'timeout': return '超时';
    case 'passed': return '通过';
    case 'skipped': return '已跳过';
    case 'cancelled': return '已取消';
    default: return '状态未知';
  }
}

export function verifyStatusTone(status: string, exit: number | null): VerifyStatusTone {
  if (status === 'running') return 'running';
  if (status === 'failed' || status === 'timeout' || (exit !== null && exit !== 0)) {
    return 'danger';
  }
  if (status === 'passed') return 'success';
  return 'muted';
}
