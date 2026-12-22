import type { Task, TranscriptRow } from './types';

type VerifyRow = Extract<TranscriptRow, { kind: 'verify' }>;

export interface RemoteChecks {
  number: number;
  state: 'merged' | 'closed' | 'draft' | 'open';
  checks: readonly { name: string; state: string }[];
  truncated: boolean;
}

const remoteStates = { merged: '已合并', closed: '已关闭', draft: '草稿', open: '开放' };

function remoteLine(remote: RemoteChecks | null | undefined): string {
  if (!remote) return '- 远端 PR / CI：未查询';
  const passed = remote.checks.filter((check) => check.state === 'success').length;
  const failed = remote.checks.filter((check) =>
    ['failure', 'timed_out', 'action_required', 'error'].includes(check.state)).length;
  const other = remote.checks.length - passed - failed;
  const checks = remote.checks.length
    ? `CI 通过 ${passed} 项、失败 ${failed} 项、其他 ${other} 项${remote.truncated ? '（仅统计每类前 100 项）' : ''}`
    : '暂无 CI 检查';
  return `- 远端 PR / CI：#${remote.number} ${remoteStates[remote.state]}，${checks}`;
}

export function deliverySummary(
  task: Pick<Task, 'id' | 'branch' | 'managed'>,
  diff: string,
  verification: readonly VerifyRow[],
  remote?: RemoteChecks | null,
): string {
  const files = diff.split(/\r?\n/).filter((line) => line.startsWith('diff --git ')).length;
  const lastRun = verification.at(-1)?.run;
  const rows = lastRun ? verification.filter((row) => row.run === lastRun) : [];
  const count = (status: string) => rows.filter((row) => row.status === status).length;
  const passed = count('passed');
  const failed = count('failed');
  const running = count('running');
  const skipped = count('skipped');
  const timeout = count('timeout');
  const cancelled = count('cancelled');
  const other = rows.length - passed - failed - running - skipped - timeout - cancelled;
  const identifier = /^(?:[0-9a-f]{8}|[0-9a-f]{32})$/.test(task.id) ? `\`${task.id}\`` : '未显示';
  const branch = task.managed && /^vela\/task-(?:[0-9a-f]{8}|[0-9a-f]{32})$/.test(task.branch)
    ? `\`${task.branch}\``
    : '请手动填写';
  return [
    '## Vela 交付摘要',
    `- 任务：${identifier}`,
    `- 分支：${branch}`,
    `- 本地改动：${files} 个文件（相对任务基线，含未提交改动）`,
    rows.length
      ? `- 最近一次本地验收，已记录步骤：通过 ${passed} 项、失败 ${failed} 项、进行中 ${running} 项、跳过 ${skipped} 项、超时 ${timeout} 项、已取消 ${cancelled} 项、其他 ${other} 项（未核对是否对应当前改动）`
      : '- 本地验收：暂无步骤记录',
    remoteLine(remote),
  ].join('\n');
}
