import { taskCapabilities, taskState } from './taskState';
import type { Event, Task, TranscriptRow, TranscriptState } from './types';

/**
 * 任务投影（issue #241）：前端唯一「事件 → 归一化任务投影」seam。
 *
 * 原始 Event.data 只在这里解析：审批队列、验收、记忆、技能、排队、
 * 状态与原因语义一次归一化，聊天、收件箱、审批卡只消费投影字段，
 * 不再各自解析事件或比较后端中文 reason 文案。后端新增事件 kind
 * 或改 reason 文案，只改这个 module。
 *
 * 两种形态共用同一 reducer：全量形态（聊天）建行与审批卡；摘要
 * 形态（收件箱）只维护 cursor/state/reasonKind/requests，不物化
 * 聊天记录。同一事件流喂两种形态，状态/原因/待审批结论一致
 * （taskProjection.test.ts 一致性用例守护）。
 */

/** 后端 state_changed 的中文 reason 归一化后的业务语义。 */
export type ReasonKind = 'verify-failed' | 'awaiting-approval' | 'other';

/**
 * 中文 reason 文案与业务语义的耦合只此一处：后端改文案时改这里，
 * 未知文案降级为 'other'（收件箱显示「需要处理」），不误判类别。
 */
export function normalizeReasonKind(reason: string, code?: unknown): ReasonKind {
  if (code !== undefined) return code === 'awaiting-approval' || code === 'verify-failed' ? code : 'other';
  if (reason === '验收失败') return 'verify-failed';
  if (reason === '等待批准') return 'awaiting-approval';
  return 'other';
}

export interface TaskProjection extends TranscriptState {
  /** 最近一次 task.state_changed 的 nextState；无事件时为空串。 */
  state: string;
  /** 最近一次 state_changed 的原始 reason（仅展示/诊断，不作枚举）。 */
  reason: string;
  reasonKind: ReasonKind;
  /** 待审批 reqId 队列（到达顺序）；只由 permission.decision 按 reqId 清除。 */
  requests: string[];
}

/** 收件箱消费的摘要投影：全量投影的子集，同一 reducer 产出。 */
export type TaskSummaryProjection = Pick<
  TaskProjection,
  'cursor' | 'state' | 'reason' | 'reasonKind' | 'requests'
>;

/** 摘要输入允许缺 reasonKind（旧缓存），按 reason 现场归一化。 */
export interface TaskSummaryInput extends Omit<TaskSummaryProjection, 'reasonKind'> {
  reasonKind?: ReasonKind;
}

export type InboxKind = 'approval' | 'verifyFailed' | 'attention' | 'review';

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

export function emptyTaskProjection(): TaskProjection {
  return {
    task: null,
    cursor: 0,
    complete: false,
    diffSeq: -1,
    diffUrgentSeq: -1,
    approvals: [],
    rows: [],
    pendingInterruptReason: null,
    pendingManualCompactTurn: null,
    memoryWarnings: [],
    state: '',
    reason: '',
    reasonKind: 'other',
    requests: [],
  };
}

/** 兼容旧名：聊天投影即任务投影的全量形态。 */
export const emptyTranscript = emptyTaskProjection;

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
  if (kind === 'loop_guard' || kind === 'budget_exhausted') return reason || '本轮已停止';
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

function reduceTaskEvents(
  state: TaskProjection,
  task: string,
  events: readonly Event[],
  buildRows: boolean,
): TaskProjection {
  if (state.task !== task) state = emptyTaskProjection();
  // A refresh with no new events returns the same state, so memoized rows
  // and the chat view do not re-render the whole transcript (issue #143).
  if (!events.some((event) => event.task === task && event.seq > state.cursor)) {
    return state.task === task ? state : { ...state, task };
  }
  const next: TaskProjection = {
    ...state,
    task,
    // 摘要形态不建行、不建审批卡：rows/approvals 原样共享且永不写入，
    // 收件箱扫全历史时不为每个任务物化整份聊天记录。
    rows: buildRows ? [...state.rows] : state.rows,
    approvals: state.approvals,
    memoryWarnings: [...state.memoryWarnings],
    requests: [...state.requests],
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
      const reqId = str(data, 'reqId');
      if (reqId && !next.requests.includes(reqId)) next.requests.push(reqId);
    } else if (event.kind === 'permission.decision') {
      next.requests = next.requests.filter((request) => request !== data.reqId);
    }

    if (event.kind === 'task.state_changed') {
      next.state = str(data, 'nextState');
      next.reason = str(data, 'reason');
      next.reasonKind = normalizeReasonKind(next.reason, data.reasonCode);
      // state_changed 只更新 state/reason，不动待审批队列（issue #362）：
      // 同任务可多条 pending，决定其中一条后 core 可能先发 WORKING，
      // 整队清空会把其余仍 pending 的 reqId 一并丢掉，之后回到
      // NEEDS_YOU/等待批准时无新 request 事件，收件箱徽章永久消失。
      // 队列与聊天审批卡一致，只由 permission.decision 按 reqId 清除
      // （正常裁决/超时/取消结算都落 decision）；任务不在「需要你」
      // 时 inboxKind 本就不给 approval，保留队列不会误报。
    }

    if (buildRows && event.kind === 'permission.request') {
      if (next.approvals === state.approvals) next.approvals = [...state.approvals];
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
            previewUnavailable: bool(detail, 'previewUnavailable'),
            unknownSemantics: bool(detail, 'unknownSemantics'),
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
    } else if (buildRows && event.kind === 'permission.decision') {
      // decision 只清对应 reqId，其余待审批保留（issue #156）。
      const index = next.approvals.findIndex(
        (item) => item.request === str(data, 'reqId'),
      );
      if (index >= 0) {
        if (next.approvals === state.approvals) next.approvals = [...state.approvals];
        next.approvals.splice(index, 1);
      }
    }

    const instruction = str(data, 'queueId') || str(data, 'steerId');
    if (instruction && buildRows) {
      next.rows = next.rows.filter(
        (row) => !(row.kind === 'pending' && row.id === instruction),
      );
    }

    if (!buildRows) continue;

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
      case 'prompt.delivery_unconfirmed':
        next.rows.push({
          kind: 'system',
          text: `追问已送往引擎，确认记录待对账：${str(data, 'text')}`,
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
      case 'kernel.tool_skipped': {
        const error = data.error as { reason?: unknown } | undefined;
        next.rows.push({kind: 'system', text: typeof error?.reason === 'string' ? error.reason : '工具未执行'});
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
            const denial = data.denial as { rule?: unknown; reason?: unknown } | undefined;
            const status = typeof denial?.rule === 'string' && typeof denial.reason === 'string'
              ? `审批拒绝：${denial.rule} · ${denial.reason}`
              : `${str(data, 'status', 'completed')} · ${num(data, 'durationMs')}ms`;
            replaceRow(next.rows, index, {
              ...row,
              status,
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
  state: TaskProjection,
  task: string,
  turnId: string,
  text: string | null,
): TaskProjection {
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

/** 全量投影：聊天行、审批卡与摘要字段一次更新。 */
export function applyTaskEvents(
  state: TaskProjection,
  task: string,
  events: readonly Event[],
): TaskProjection {
  return reduceTaskEvents(state, task, events, true);
}

/** 兼容旧名。 */
export const applyEvents = applyTaskEvents;

/** 摘要投影：收件箱用，不建聊天行；与全量形态结论一致。 */
export function applyTaskSummaryEvents(
  taskId: string,
  events: readonly Event[],
  previous: TaskSummaryInput = { cursor: 0, state: '', reason: '', requests: [] },
): TaskSummaryProjection {
  const seed: TaskProjection = {
    ...emptyTaskProjection(),
    task: taskId,
    cursor: previous.cursor,
    state: previous.state,
    reason: previous.reason,
    reasonKind: previous.reasonKind ?? normalizeReasonKind(previous.reason),
    requests: [...previous.requests],
  };
  const next = reduceTaskEvents(seed, taskId, events, false);
  return {
    cursor: next.cursor,
    state: next.state,
    reason: next.reason,
    reasonKind: next.reasonKind,
    requests: next.requests,
  };
}

/**
 * 收件箱类别只看归一化投影：任务当前状态 + 摘要的 reasonKind 与
 * 待审批队列，不比较中文 reason。无详情或详情已过期时降级 attention。
 */
export function inboxKind(
  task: Pick<Task, 'state'>,
  detail?: TaskSummaryInput,
): InboxKind | null {
  const meta = taskState(task.state);
  if (meta.canReview) return 'review';
  if (!meta.needsYou) return null;
  if (detail && taskState(detail.state).needsYou) {
    const reasonKind = detail.reasonKind ?? normalizeReasonKind(detail.reason);
    if (reasonKind === 'verify-failed') return 'verifyFailed';
    if (reasonKind === 'awaiting-approval' && detail.requests.length > 0) return 'approval';
  }
  return 'attention';
}

/**
 * 聊天视图的运行/审批态只从投影字段派生（issue #241）：ChatView
 * 不再自行组合 task.state、transcript.approval 与 task.engine。
 */
export function chatTaskView(
  task: Pick<Task, 'id' | 'state' | 'slot' | 'terminal_open' | 'engine'>,
  projection: Pick<TaskProjection, 'task' | 'approvals'>,
) {
  const current = projection.task === task.id;
  const builtin = task.engine === 'vela-builtin';
  const hasPendingApproval = current && projection.approvals.length > 0;
  // 可见待审批总数与卡片渲染口径一致：approvals 全部逐条渲染，decision
  // 才移除（含无 turnId/callId 的非 kernel 卡）。文字审批的多卡守卫必须
  // 按这个总数判断，只数合格卡会在混合队列里盲批（issue #361）。
  const pendingApprovalCount = current ? projection.approvals.length : 0;
  // 文字审批只能绑定唯一一张合格卡：多条待审批时整句指令指代不明，
  // 不得盲批任意一张，须在卡片上逐条处理（issue #156，延续 #203 绑定）。
  const eligibleApprovals =
    builtin && current
      ? projection.approvals.filter(
          (pending) =>
            pending.task === task.id && pending.turnId && pending.callId && pending.request,
        )
      : [];
  const meta = taskCapabilities(task, hasPendingApproval);
  return {
    meta,
    running: meta.running,
    builtin,
    hasPendingApproval,
    pendingApprovalCount,
    eligibleApprovals,
  };
}
