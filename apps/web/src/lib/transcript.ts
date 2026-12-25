import type { Event, TranscriptRow, TranscriptState } from './types';

// Stable React keys per row object (issue #143): rows are append-mostly, but
// pending/memory removal shifts indexes, so index keys remount unrelated
// rows. Identity survives in-place replacement (agent coalescing, tool and
// verify updates) by transferring the key to the replacement object.
const rowKeys = new WeakMap<TranscriptRow, string>();
let nextRowKey = 1;

export function transcriptRowKey(row: TranscriptRow): string {
  let key = rowKeys.get(row);
  if (!key) {
    key = `row-${nextRowKey}`;
    nextRowKey += 1;
    rowKeys.set(row, key);
  }
  return key;
}

function replaceRow(rows: TranscriptRow[], index: number, row: TranscriptRow) {
  const previous = rows[index];
  if (previous) rowKeys.set(row, transcriptRowKey(previous));
  rows[index] = row;
}

/** Rows actually mounted in the chat view; older rows expand on demand. */
export const TRANSCRIPT_RENDER_WINDOW = 300;

export function visibleTranscriptRows(
  rows: TranscriptRow[],
  limit: number,
): { visible: TranscriptRow[]; hidden: number } {
  const bounded = Math.max(TRANSCRIPT_RENDER_WINDOW, limit);
  if (rows.length <= bounded) return { visible: rows, hidden: 0 };
  return { visible: rows.slice(rows.length - bounded), hidden: rows.length - bounded };
}

export function emptyTranscript(): TranscriptState {
  return {
    task: null,
    cursor: 0,
    diffSeq: -1,
    diffUrgentSeq: -1,
    approvals: [],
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
          ? 'Vela'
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
  // A refresh with no new events returns the same state, so memoized rows
  // and the chat view do not re-render the whole transcript (issue #143).
  if (!events.some((event) => event.task === task && event.seq > state.cursor)) {
    return state.task === task ? state : { ...state, task };
  }
  const next: TranscriptState = {
    ...state,
    task,
    rows: [...state.rows],
    approvals: [...state.approvals],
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
      // Settlement refreshes immediately; tool/verify results are
      // coalesced by the review view so a tool chain does not re-pull
      // the full diff after every result (issue #146).
      if (['task.state_changed', 'checkpoint.created', 'git.committed'].includes(event.kind)) {
        next.diffUrgentSeq = event.seq;
      }
    }

    if (event.kind === 'permission.request') {
      const turnId = str(data, 'turnId');
      const callId = str(data, 'callId');
      const detail = data.detail && typeof data.detail === 'object' && !Array.isArray(data.detail)
        ? (data.detail as Record<string, unknown>)
        : null;
      // 同任务可多条 pending（core pending_requests 返回 Vec）：按 reqId
      // 入队逐条可见，重复 reqId 原地更新不重复入队、顺序稳定（issue #156）。
      const approval = {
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
      const existing = approval.request
        ? next.approvals.findIndex((item) => item.request === approval.request)
        : -1;
      if (existing >= 0) next.approvals[existing] = approval;
      else next.approvals.push(approval);
    } else if (event.kind === 'permission.decision') {
      // decision 只清对应 reqId，其余待审批保留（issue #156）。
      const index = next.approvals.findIndex(
        (item) => item.request === str(data, 'reqId'),
      );
      if (index >= 0) next.approvals.splice(index, 1);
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
            replaceRow(next.rows, next.rows.length - 1, {
              kind: 'agent',
              text: last.text + text,
            });
          } else {
            next.rows.push({ kind: 'agent', text });
          }
        } else if (role === 'thinking') {
          const last = next.rows[next.rows.length - 1];
          if (last?.kind === 'thinking') {
            replaceRow(next.rows, next.rows.length - 1, {
              kind: 'thinking',
              text: last.text + text,
            });
          } else {
            next.rows.push({ kind: 'thinking', text });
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
        // Issue #147: an empty key must never match (historical
        // id-less ACP calls all share it), and only a still-running
        // row may settle -- the earliest one, so sequential reuse of
        // an id settles in arrival order instead of overwriting an
        // already-finished row.
        if (!call) break;
        for (let index = 0; index < next.rows.length; index += 1) {
          const row = next.rows[index];
          if (row.kind === 'tool' && row.call === call && row.status === '运行中') {
            replaceRow(next.rows, index, {
              ...row,
              status: `${str(data, 'status', 'completed')} · ${num(data, 'durationMs')}ms`,
            });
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
            replaceRow(next.rows, index, {
              ...row,
              feedback: bool(data, 'useful') ? 'useful' : 'useless',
            });
          }
          break;
        }
        break;
      }
      case 'worktree.prepare_skipped': {
        // Issue #168: declared copyFiles/sharedDirectories that were
        // skipped during worktree creation must be visible, with the
        // declared path and reason only (never file contents).
        const skipped = Array.isArray(data.skipped) ? data.skipped : [];
        const lines = skipped.flatMap((item) => {
          if (!item || typeof item !== 'object') return [];
          const entry = item as Record<string, unknown>;
          const path = str(entry, 'path').trim();
          if (!path) return [];
          const shared = str(entry, 'kind') === 'sharedDirectories';
          const verb = shared ? '未共享' : '未复制';
          const reason =
            str(entry, 'reason') === 'source_missing'
              ? shared
                ? '源目录不存在'
                : '源文件不存在'
              : str(entry, 'reason') === 'source_not_directory'
                ? '源不是目录'
                : str(entry, 'reason') === 'target_exists'
                  ? '目标已存在，保留现有内容，未覆盖'
                  : '已跳过';
          return [`${path} ${verb}（${reason}）`];
        });
        if (lines.length > 0) {
          next.rows.push({
            kind: 'system',
            text: `工作树准备跳过：${lines.join('；')}`,
          });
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
        if (existing >= 0) replaceRow(next.rows, existing, row);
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
  replaceRow(rows, index, { kind: 'memory', turnId, text: value });
  return { ...state, rows };
}

export interface DiffLine {
  text: string;
  kind: ' ' | '+' | '-' | '@' | 'file';
  old: number | null;
  new: number | null;
  path: string;
}

const GIT_PATH_ESCAPES = new Map<string, number>([
  ['a', 7], ['b', 8], ['f', 12], ['n', 10], ['r', 13], ['t', 9], ['v', 11],
  ['\\', 92], ['"', 34],
]);

/** Decode a C-style quoted path as emitted by Git (`"b/tab\tfile"`, octal UTF-8 bytes). */
export function decodeGitQuotedPath(value: string): string | null {
  const match = /^"((?:[^"\\]|\\.)*)"$/.exec(value.trim());
  if (!match) return null;
  const input = match[1];
  const bytes: number[] = [];
  const encoder = new TextEncoder();
  for (let index = 0; index < input.length; index += 1) {
    const char = input[index];
    if (char !== '\\') {
      const unicode = String.fromCodePoint(input.codePointAt(index)!);
      bytes.push(...encoder.encode(unicode));
      index += unicode.length - 1;
      continue;
    }
    const octal = /^[0-7]{3}/.exec(input.slice(index + 1));
    if (octal) {
      const byte = Number.parseInt(octal[0], 8);
      if (byte > 255) return null;
      bytes.push(byte);
      index += 3;
      continue;
    }
    const escaped = GIT_PATH_ESCAPES.get(input[index + 1]);
    if (escaped === undefined) return null;
    bytes.push(escaped);
    index += 1;
  }
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(Uint8Array.from(bytes));
  } catch {
    return null;
  }
}

function stripDiffPrefix(value: string): string {
  return value.startsWith('a/') || value.startsWith('b/') ? value.slice(2) : value;
}

/** New-side path from the `diff --git <old> <new>` header (best effort; ---/+++ refine it). */
function diffHeaderPath(rest: string): string {
  if (rest.startsWith('"')) {
    const first = /^"(?:[^"\\]|\\.)*"/.exec(rest)?.[0];
    const second = first ? rest.slice(first.length).trim() : '';
    const decodedSecond = decodeGitQuotedPath(second);
    if (decodedSecond) return stripDiffPrefix(decodedSecond);
    if (second.startsWith('b/')) return second.slice(2);
    const decodedFirst = first ? decodeGitQuotedPath(first) : null;
    return decodedFirst ? stripDiffPrefix(decodedFirst) : '';
  }
  const quotedNew = / ("b\/(?:[^"\\]|\\.)*")$/.exec(rest)?.[1];
  if (quotedNew) {
    const decoded = decodeGitQuotedPath(quotedNew);
    if (decoded) return stripDiffPrefix(decoded);
  }
  // Unquoted paths may contain spaces; when both sides match, that split is unambiguous.
  const splits = [...rest.matchAll(/ b\//g)]
    .map(({ index }) => [rest.slice(2, index), rest.slice(index + 3)] as const);
  const equal = splits.find(([oldPath, newPath]) => oldPath === newPath);
  if (equal) return equal[1];
  const last = splits[splits.length - 1];
  return last ? last[1] : rest;
}

/** Path from a `--- `/`+++ ` header value; null for `/dev/null` or an empty value. */
function headerPathValue(value: string): string | null {
  const trimmed = value.trim();
  // Unquoted values may carry a tab-separated timestamp; quoted ones are the whole path.
  const raw = decodeGitQuotedPath(trimmed) ?? trimmed.split('\t', 1)[0];
  if (!raw || raw === '/dev/null') return null;
  return stripDiffPrefix(raw);
}

export function parseDiff(diff: string): DiffLine[] {
  const lines: DiffLine[] = [];
  let path = '';
  let fileLine: DiffLine | null = null;
  let oldLine = 0;
  let newLine = 0;
  // Remaining old/new lines in the current hunk; null outside a hunk, where
  // +++/--- are file headers rather than content lines.
  let hunk: { oldCount: number; newCount: number } | null = null;
  const setPath = (next: string) => {
    path = next;
    if (fileLine) fileLine.path = next;
  };
  for (const text of diff.split(/\r?\n/)) {
    if (text.startsWith('diff --git ')) {
      hunk = null;
      path = diffHeaderPath(text.slice('diff --git '.length));
      fileLine = { text, kind: 'file', old: null, new: null, path };
      lines.push(fileLine);
      continue;
    }
    if (text.startsWith('@@')) {
      const range = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(?: |$)/.exec(text);
      if (range) {
        oldLine = Number(range[1]);
        newLine = Number(range[3]);
        hunk = { oldCount: Number(range[2] ?? '1'), newCount: Number(range[4] ?? '1') };
        lines.push({ text, kind: '@', old: null, new: null, path });
      } else {
        hunk = null;
        lines.push({ text, kind: ' ', old: null, new: null, path });
      }
      continue;
    }
    if (hunk) {
      const kind = text[0];
      if (kind === '\\') {
        // "\ No newline at end of file" consumes no line on either side.
        lines.push({ text, kind: ' ', old: null, new: null, path });
        continue;
      }
      const consumesOld = kind === '-' || kind === ' ' || text === '';
      const consumesNew = kind === '+' || kind === ' ' || text === '';
      if ((consumesOld || consumesNew) &&
          (!consumesOld || hunk.oldCount > 0) && (!consumesNew || hunk.newCount > 0)) {
        lines.push({
          text,
          kind: kind === '+' || kind === '-' ? kind : ' ',
          old: consumesOld ? oldLine++ : null,
          new: consumesNew ? newLine++ : null,
          path,
        });
        if (consumesOld) hunk.oldCount -= 1;
        if (consumesNew) hunk.newCount -= 1;
        if (hunk.oldCount === 0 && hunk.newCount === 0) hunk = null;
        continue;
      }
      // A line the hunk counts cannot account for ends the hunk; fall through
      // and treat it as a header/meta line instead of inventing line numbers.
      hunk = null;
    }
    if (text.startsWith('--- ') || text.startsWith('+++ ')) {
      const headerPath = headerPathValue(text.slice(4));
      if (headerPath) setPath(headerPath);
    } else if (text.startsWith('rename to ') || text.startsWith('copy to ')) {
      const raw = text.slice(text.indexOf('to ') + 3);
      setPath(decodeGitQuotedPath(raw) ?? raw);
    }
    lines.push({ text, kind: ' ', old: null, new: null, path });
  }
  return lines;
}
