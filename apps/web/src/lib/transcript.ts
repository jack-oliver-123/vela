import type { Event, TranscriptRow, TranscriptState } from './types';

export function emptyTranscript(): TranscriptState {
  return {
    task: null,
    cursor: 0,
    diffSeq: -1,
    approval: null,
    rows: [],
    pendingInterruptReason: null,
    pendingManualCompactTurn: null,
    memoryWarnings: [],
  };
}

function str(data: Record<string, unknown>, key: string, fallback = '') {
  return typeof data[key] === 'string' ? (data[key] as string) : fallback;
}

function num(data: Record<string, unknown>, key: string, fallback = 0) {
  return typeof data[key] === 'number' ? (data[key] as number) : fallback;
}

function bool(data: Record<string, unknown>, key: string, fallback = false) {
  return typeof data[key] === 'boolean' ? (data[key] as boolean) : fallback;
}

function formatKernelInterrupt(data: Record<string, unknown>) {
  const kind = str(data, 'kind');
  const reason = str(data, 'reason').trim();
  if (kind === 'skill_invalidated') return reason || '技能已失效';
  const prefix =
    kind === 'user_stop'
      ? '已停止'
      : kind === 'user_cancel'
        ? '已取消'
        : kind === 'model_error'
          ? '模型中断'
          : kind === 'crash_reopen'
            ? '重启恢复'
            : '任务中断';
  if (!reason || reason.replace(/。+$/, '') === prefix) return prefix;
  return `${prefix}：${reason}`;
}

function formatKernelCompacted(data: Record<string, unknown>) {
  const mode = str(data, 'mode', 'truncate');
  const reason = str(data, 'reason');
  const label =
    reason === 'manual'
      ? '上下文已手动压缩（游标截断）'
      : mode === 'summary'
        ? '上下文已自动压缩（交接摘要）'
        : reason === 'summary_failed'
          ? '上下文已自动压缩（降级截断）'
          : '上下文已压缩（游标截断）';
  const parts = [label];
  if (typeof data.removed === 'number') parts.push(`移出 ${data.removed} 条历史`);
  const fallback = str(data, 'fallbackReason').trim();
  if (fallback) {
    const single = fallback.split(/\r?\n/)[0].trim();
    if (single) parts.push(single);
  }
  return parts.join(' · ');
}

function isDuplicateInterruptSystem(reason: string, chunk: string) {
  const left = reason.trim();
  const right = chunk.trim();
  if (!left || !right) return false;
  return (
    right === left ||
    right === `${left}。` ||
    (left.replace(/。+$/, '').length > 0 &&
      right.replace(/。+$/, '') === left.replace(/。+$/, ''))
  );
}

export function applyEvents(
  state: TranscriptState,
  task: string,
  events: Event[],
): TranscriptState {
  if (state.task !== task) state = emptyTranscript();
  const next: TranscriptState = {
    ...state,
    task,
    rows: [...state.rows],
    memoryWarnings: [...state.memoryWarnings],
  };
  for (const event of events) {
    if (event.task !== task || event.seq <= next.cursor) continue;
    next.cursor = event.seq;
    const data = event.data ?? {};
    const pendingInterrupt = next.pendingInterruptReason;
    next.pendingInterruptReason = null;

    if (
      ['task.state_changed', 'tool.result', 'checkpoint.created', 'verify.result', 'git.committed'].includes(
        event.kind,
      )
    ) {
      next.diffSeq = event.seq;
    }

    if (event.kind === 'permission.request') {
      const turnId = str(data, 'turnId');
      const callId = str(data, 'callId');
      const detail = data.detail && typeof data.detail === 'object' && !Array.isArray(data.detail)
        ? (data.detail as Record<string, unknown>)
        : null;
      next.approval = {
        task,
        request: str(data, 'reqId'),
        ...(turnId.trim() && { turnId }),
        ...(callId.trim() && { callId }),
        target: str(data, 'target'),
        rule: str(data, 'ruleName'),
        reason: str(data, 'reason'),
        session: bool(data, 'allowSessionOption'),
        ...(detail && {
          detail: {
            kind: str(detail, 'kind') || undefined,
            previewTruncated: bool(detail, 'previewTruncated'),
            bytes: typeof detail.bytes === 'number' ? detail.bytes : undefined,
            sha256: str(detail, 'sha256') || undefined,
            sensitive: bool(detail, 'sensitive'),
          },
        }),
      };
    } else if (
      event.kind === 'permission.decision' &&
      next.approval &&
      str(data, 'reqId') === next.approval.request
    ) {
      next.approval = null;
    }

    const instruction = str(data, 'queueId') || str(data, 'steerId');
    if (instruction) {
      next.rows = next.rows.filter(
        (row) => !(row.kind === 'pending' && row.id === instruction),
      );
    }

    switch (event.kind) {
      case 'git.committed':
        next.rows.push({
          kind: 'system',
          text: `已提交到本地分支 ${str(data, 'branch')} · ${str(data, 'commit').slice(0, 10)}`,
        });
        break;
      case 'prompt.queued':
      case 'prompt.dispatching':
      case 'prompt.steer_requested': {
        const label =
          event.kind === 'prompt.queued'
            ? '已排队'
            : event.kind === 'prompt.dispatching'
              ? '交接中'
              : '插话待确认';
        next.rows.push({
          kind: 'pending',
          id: instruction,
          label: `${label} · ${str(data, 'text')}`,
        });
        break;
      }
      case 'prompt.steered':
        next.rows.push({
          kind: 'user',
          text: `本轮插话 · ${str(data, 'text')}`,
        });
        break;
      case 'prompt.steer_rejected':
        next.rows.push({
          kind: 'system',
          text: `插话未确认：${str(data, 'reason')}`,
        });
        break;
      case 'prompt.delivery_unknown':
        next.rows.push({
          kind: 'system',
          text: `无法确认追问是否送达，未自动重发：${str(data, 'text')} · ${str(data, 'reason')}`,
        });
        break;
      case 'prompt.cancelled': {
        const details = [str(data, 'text'), str(data, 'reason')].filter(Boolean).join(' · ');
        next.rows.push({
          kind: 'system',
          text: details ? `排队消息未发送：${details}` : '排队消息未发送',
        });
        break;
      }
      case 'kernel.interrupt': {
        next.pendingManualCompactTurn = null;
        const reason = str(data, 'reason').trim();
        next.pendingInterruptReason = reason || null;
        next.rows.push({ kind: 'system', text: formatKernelInterrupt(data) });
        break;
      }
      case 'kernel.compacted': {
        next.pendingManualCompactTurn =
          str(data, 'reason') === 'manual' ? str(data, 'turnId') || null : null;
        next.rows.push({ kind: 'system', text: formatKernelCompacted(data) });
        break;
      }
      case 'task.state_changed':
        next.pendingManualCompactTurn = null;
        break;
      case 'message.delta': {
        const role = str(data, 'role', 'agent');
        const text = str(data, 'chunk');
        if (!text) break;
        if (role === 'agent') {
          if (
            next.pendingManualCompactTurn &&
            str(data, 'turnId') === next.pendingManualCompactTurn &&
            text.trimStart().startsWith('compact {')
          ) {
            next.pendingManualCompactTurn = null;
            break;
          }
          const last = next.rows[next.rows.length - 1];
          if (last?.kind === 'agent') {
            next.rows[next.rows.length - 1] = { kind: 'agent', text: last.text + text };
          } else {
            next.rows.push({ kind: 'agent', text });
          }
        } else if (role === 'user') {
          next.pendingManualCompactTurn = null;
          next.rows.push({ kind: 'user', text });
        } else {
          if (pendingInterrupt && isDuplicateInterruptSystem(pendingInterrupt, text)) break;
          next.rows.push({ kind: 'system', text });
        }
        break;
      }
      case 'tool.call':
        next.rows.push({
          kind: 'tool',
          call: str(data, 'callId'),
          label: str(data, 'summaryLabel', '工具调用'),
          status: '运行中',
        });
        break;
      case 'tool.result': {
        const call = str(data, 'callId');
        for (let index = next.rows.length - 1; index >= 0; index -= 1) {
          const row = next.rows[index];
          if (row.kind === 'tool' && row.call === call) {
            next.rows[index] = {
              ...row,
              status: `${str(data, 'status', 'completed')} · ${num(data, 'durationMs')}ms`,
            };
            break;
          }
        }
        break;
      }
      case 'skill.activated': {
        const name = str(data, 'name');
        if (!name) break;
        if (!next.rows.some((row) => row.kind === 'skill' && row.activation === event.seq)) {
          next.rows.push({
            kind: 'skill',
            activation: event.seq,
            turnId: str(data, 'turnId'),
            name,
            digest: str(data, 'digest'),
            version: str(data, 'version'),
            source: str(data, 'source', 'local'),
            trigger: str(data, 'trigger') === 'explicit' ? 'explicit' : 'implicit',
            feedback: null,
          });
        }
        break;
      }
      case 'skill.feedback': {
        const activation = num(data, 'activation', -1);
        for (let index = next.rows.length - 1; index >= 0; index -= 1) {
          const row = next.rows[index];
          if (row.kind !== 'skill' || row.activation !== activation) continue;
          if (row.feedback === null) {
            next.rows[index] = {
              ...row,
              feedback: bool(data, 'useful') ? 'useful' : 'useless',
            };
          }
          break;
        }
        break;
      }
      case 'memory.warning': {
        const location = str(data, 'location').trim();
        const key = `${str(data, 'turnId')}:${location}`;
        if (!next.memoryWarnings.includes(key)) {
          next.memoryWarnings.push(key);
          next.rows.push({
            kind: 'system',
            text: `${location || '记忆'} · 记忆超过 16 KiB，请在文件中整理后重新加载`,
          });
        }
        break;
      }
      case 'memory.switch': {
        if (!bool(data, 'enabled', true)) {
          next.rows = next.rows.filter((row) => row.kind !== 'memory');
        }
        break;
      }
      case 'memory.suggested': {
        const turnId = str(data, 'turnId');
        if (turnId && !next.rows.some((row) => row.kind === 'memory' && row.turnId === turnId)) {
          next.rows.push({ kind: 'memory', turnId, text: null });
        }
        break;
      }
      case 'memory.resolved': {
        const turnId = str(data, 'turnId');
        next.rows = next.rows.filter(
          (row) => !(row.kind === 'memory' && row.turnId === turnId),
        );
        next.rows.push({
          kind: 'system',
          text: bool(data, 'saved') ? '已保存记忆建议' : '已忽略记忆建议',
        });
        break;
      }
      case 'review.result':
        next.rows.push({
          kind: 'system',
          text: str(data, 'report', '审查结果异常'),
        });
        break;
      case 'verify.error':
        next.rows.push({ kind: 'system', text: str(data, 'reason', '验收失败') });
        break;
      case 'verify.result': {
        const run = str(data, 'runId');
        const step = num(data, 'stepIndex');
        const key = `${run}:${step}`;
        const files = Array.isArray(data.artifactPaths)
          ? data.artifactPaths.filter((value): value is string => typeof value === 'string')
          : [];
        const row: TranscriptRow = {
          kind: 'verify',
          key,
          run,
          step,
          tier: str(data, 'tier'),
          name: str(data, 'stepName', '验收'),
          status: str(data, 'status', 'running'),
          duration: num(data, 'durationMs'),
          log: str(data, 'logTail'),
          files,
          exit: typeof data.exitCode === 'number' ? data.exitCode : null,
          hook: bool(data, 'hook'),
          optional: bool(data, 'optional'),
        };
        const existing = next.rows.findIndex(
          (item) => item.kind === 'verify' && item.key === key,
        );
        if (existing >= 0) next.rows[existing] = row;
        else next.rows.push(row);
        break;
      }
      default:
        break;
    }
  }
  return next;
}

export function applyMemoryCandidate(
  state: TranscriptState,
  task: string,
  turnId: string,
  text: string | null,
): TranscriptState {
  if (state.task !== task) return state;
  const index = state.rows.findIndex(
    (row) => row.kind === 'memory' && row.turnId === turnId,
  );
  if (index < 0) return state;
  const value = typeof text === 'string' && text.trim() ? text : null;
  if (value === null) {
    return { ...state, rows: state.rows.filter((_, position) => position !== index) };
  }
  const row = state.rows[index];
  if (row.kind === 'memory' && row.text === value) return state;
  const rows = [...state.rows];
  rows[index] = { kind: 'memory', turnId, text: value };
  return { ...state, rows };
}

export interface DiffLine {
  text: string;
  kind: ' ' | '+' | '-' | '@' | 'file';
  old: number | null;
  new: number | null;
  path: string;
}

export function parseDiff(diff: string): DiffLine[] {
  const lines: DiffLine[] = [];
  let path = '';
  let oldLine = 0;
  let newLine = 0;
  for (const text of diff.split(/\r?\n/)) {
    if (text.startsWith('diff --git ')) {
      const rest = text.slice('diff --git '.length);
      const index = rest.indexOf(' b/');
      if (index >= 0) path = rest.slice(index + 3);
      lines.push({ text, kind: 'file', old: null, new: null, path });
      continue;
    }
    if (text.startsWith('@@')) {
      const oldPart = text.split(' ').find((part) => part.startsWith('-')) ?? '-0';
      const newPart = text.split(' ').find((part) => part.startsWith('+')) ?? '+0';
      oldLine = Number.parseInt(oldPart.slice(1).split(',')[0], 10) || 0;
      newLine = Number.parseInt(newPart.slice(1).split(',')[0], 10) || 0;
      lines.push({ text, kind: '@', old: null, new: null, path });
      continue;
    }
    if (text.startsWith('+') && !text.startsWith('+++')) {
      lines.push({ text, kind: '+', old: null, new: newLine++, path });
    } else if (text.startsWith('-') && !text.startsWith('---')) {
      lines.push({ text, kind: '-', old: oldLine++, new: null, path });
    } else if (text.startsWith(' ')) {
      lines.push({ text, kind: ' ', old: oldLine++, new: newLine++, path });
    } else {
      lines.push({ text, kind: ' ', old: null, new: null, path });
    }
  }
  return lines;
}
