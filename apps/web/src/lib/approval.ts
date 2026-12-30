import type { KeyboardEvent } from 'react';
import type { Approval, ApprovalDetail } from './types';

/** 审批卡内容元数据一行：大小 + 哈希前缀 + 截断/敏感提示（issue #95）。 */
export function approvalDetailMeta(
  detail: ApprovalDetail | undefined,
  session: boolean,
): string | null {
  if (!detail) return null;
  const parts: string[] = [];
  if (typeof detail.bytes === 'number') parts.push(`${detail.bytes} 字节`);
  if (detail.sha256) parts.push(`SHA-256 ${detail.sha256.slice(0, 12)}…`);
  if (detail.previewTruncated) parts.push('预览已截断');
  if (session && detail.sha256) parts.push('会话授权只绑定这一份内容');
  if (detail.sensitive) parts.push('敏感路径，每次都要单独确认');
  return parts.length ? parts.join(' · ') : null;
}

/** 内容预览的取数状态：settled 表示已取回（可能不匹配/无预览）。 */
export type ApprovalPreviewFetch = 'loading' | 'failed' | 'settled';

/**
 * 单张审批卡的预览就绪状态（issue #227）。
 *
 * detail 存在即本应有内容预览：预览未到达（loading）或取失败/返回
 * 不匹配（unavailable）时不得盲批 allow_once/allow_session，拒绝保留。
 * 例外：受保护文件的 read 审批预览故意不上卡（只以路径+哈希审批，
 * 见 core acp 审批详情），detail 本就不存在的审批同样不门控。
 */
export type ApprovalPreviewState = 'not-needed' | 'ready' | 'loading' | 'unavailable';

export function approvalPreviewState(
  approval: Pick<Approval, 'request' | 'detail'>,
  preview: { request: string; preview: string } | null | undefined,
  fetch: ApprovalPreviewFetch,
): ApprovalPreviewState {
  if (!approval.detail) return 'not-needed';
  if (approval.detail.kind === 'acp_read' && approval.detail.sensitive) return 'not-needed';
  if (approval.detail.preview !== undefined) return 'ready';
  if (preview?.request === approval.request) return 'ready';
  return fetch === 'loading' ? 'loading' : 'unavailable';
}

/** 预览未就绪时 allow 类决定一律不可用；deny 不受影响。 */
export function approvalAllowBlocked(state: ApprovalPreviewState): boolean {
  return state === 'loading' || state === 'unavailable';
}

export function approvalTextChoice(text: string): 'allow_once' | 'allow_session' | 'deny' | null {
  switch (text.trim()) {
    case '允许这一次': return 'allow_once';
    case '会话允许': return 'allow_session';
    case '拒绝': return 'deny';
    default: return null;
  }
}

/**
 * 文字审批草稿的绑定锚点（issue #203）。
 *
 * 锚点在草稿从空开始输入时记录当时的任务与唯一合格审批卡，之后同一
 * 草稿的任何编辑都不改绑：打字中途卡片被超时/GUI 决定后换成新卡，
 * 或同 reqId 原地更新了 target/session/detail 等内容（issue #395），
 * 敲完最后一个字或增删尾随空格都不能把指令改绑到未审阅的新内容。
 * 只有清空草稿后重新输入，才按当时的卡片重新锚定。卡片为 null 表示
 * 开始输入时没有唯一合格卡（无卡或多卡），同样不能事后改绑。
 */
export interface ApprovalDraftBinding {
  task: string;
  card: string | null;
  revision: number;
  text: string;
}

/**
 * 草稿锚定的卡片键（issue #395）：除身份字段（turn/call/request）外，
 * 还纳入用户批准时所见、所授的全部内容字段——target/rule/reason、
 * session 会话授权开关与 detail 的 kind/sha256/bytes/截断/敏感标记。
 * transcript 对同 reqId 事件整卡原地替换，只锚身份会让草稿绑定期
 * 间的 target 偷换、session false→true、内容哈希变化继续盲批；
 * 任一字段变化后键即不同，草稿须清空重输（fail-closed）。
 *
 * 预览文本经单独 fetch 到达、不在投影卡的 detail.preview 里（卡片
 * 渲染时才合并），故把当前匹配这张卡的预览一并纳入：预览到达或
 * 文本变化同样使先前草稿失效，用户须在看到预览后重新输入。detail
 * 本身迟到（从无到有）同理失效。等值字段的新对象经 JSON 值比较
 * 键不变，轮询刷新不会误伤正常审批。
 */
export function approvalCardKey(
  card: Approval | null,
  preview?: { request: string; preview: string } | null,
): string | null {
  if (!card) return null;
  const detail = card.detail;
  // 与卡片渲染口径一致：单独取回且匹配本卡的预览覆盖 detail.preview。
  const previewText =
    preview?.request === card.request ? preview.preview : detail?.preview;
  return JSON.stringify([
    card.task,
    card.turnId ?? null,
    card.callId ?? null,
    card.request,
    card.target,
    card.rule,
    card.reason,
    card.session,
    detail
      ? [
          detail.kind || null,
          previewText ?? null,
          detail.previewTruncated ?? false,
          detail.bytes ?? null,
          detail.sha256 || null,
          detail.sensitive ?? false,
        ]
      : null,
    // 无 detail 时若仍取回匹配预览（与投影不一致），到达即失效。
    detail ? null : (previewText ?? null),
  ]);
}

export function editApprovalDraftBinding(
  previous: ApprovalDraftBinding | null,
  edit: { task: string; card: string | null; before: string; next: string; revision: number },
): ApprovalDraftBinding | null {
  // 清空（含只剩空白）解除锚点，下一次输入重新锚定当时的卡片。
  if (!edit.next.trim()) return null;
  if (!edit.before.trim()) {
    return { task: edit.task, card: edit.card, revision: edit.revision, text: edit.next };
  }
  // 同一任务的既有草稿只推进 revision/文本，锚定的卡片永不随编辑改变。
  if (previous?.task === edit.task) {
    return { ...previous, revision: edit.revision, text: edit.next };
  }
  // 预填草稿（重挂载、切任务带入）没有可信锚点：编辑不产生绑定，
  // 必须清空重输。保留旧锚点，切回原任务时仍按原卡片核对。
  return previous;
}

export function approvalDraftBound(
  binding: ApprovalDraftBinding | null,
  current: { task: string; card: string | null; revision: number; text: string },
): boolean {
  return Boolean(
    binding &&
      binding.task === current.task &&
      binding.card !== null &&
      binding.card === current.card &&
      binding.revision === current.revision &&
      binding.text === current.text,
  );
}

/** 草稿锚定后卡片已换成另一张（或从无卡/多卡变成有卡），须清空重输。 */
export function approvalDraftCardChanged(
  binding: ApprovalDraftBinding | null,
  current: { task: string; card: string | null },
): boolean {
  return Boolean(
    binding && binding.task === current.task && current.card !== null && binding.card !== current.card,
  );
}

/**
 * 审批卡字段的可见转义（issue #204）：title 是模型可控自由文本，含换行
 * 时能在卡片上伪造「仓库：/引擎：」行，bidi/零宽等格式字符同理可扰乱
 * 阅读顺序。控制与格式字符一律显示为字面转义，字段本身永不产生新行，
 * 卡片上只有一组真实的仓库/引擎行。
 */
function escapeApprovalField(value: string): string {
  return value.replace(
    // C0/C1 控制符、DEL、行/段分隔符、bidi 控制与零宽/方向标记。
    /[\u0000-\u001f\u007f-\u009f\u061c\u200b-\u200f\u2028\u2029\u202a-\u202e\u2066-\u2069\ufeff]/g,
    (ch) => {
      if (ch === '\n') return '\\n';
      if (ch === '\r') return '\\r';
      if (ch === '\t') return '\\t';
      return `\\u${ch.charCodeAt(0).toString(16).padStart(4, '0')}`;
    },
  );
}

export function approvalTarget(target: string): string {
  const prefix = 'kernel:vela_create:';
  if (!target.startsWith(prefix)) return target;
  try {
    const parts: unknown = JSON.parse(target.slice(prefix.length));
    if (Array.isArray(parts) && parts.length === 3 && parts.every((part) => typeof part === 'string' && part.trim())) {
      const [repo, engine, title] = parts;
      return `创建任务：${escapeApprovalField(title)}\n仓库：${escapeApprovalField(repo)}\n引擎：${escapeApprovalField(engine)}`;
    }
  } catch {
    // Legacy targets aren't necessarily JSON.
  }
  return target;
}

type ApprovalKey = Pick<KeyboardEvent<EventTarget>,
  'key' | 'target' | 'currentTarget' | 'defaultPrevented' | 'keyCode' | 'repeat' |
  'ctrlKey' | 'metaKey' | 'altKey' | 'shiftKey'
> & { nativeEvent: Pick<globalThis.KeyboardEvent, 'isComposing'> };

export function approvalShortcut(event: ApprovalKey) {
  // Focused buttons must retain their own native keyboard action.
  if (
    event.defaultPrevented || event.target !== event.currentTarget ||
    event.nativeEvent.isComposing || event.keyCode === 229 || event.repeat ||
    event.ctrlKey || event.metaKey || event.altKey || event.shiftKey
  ) return null;
  if (event.key === 'Escape') return 'deny';
  if (event.key === 'Enter') return 'allow_once';
  return null;
}
