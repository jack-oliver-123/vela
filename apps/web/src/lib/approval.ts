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
  if (detail.previewTruncated) parts.push('预览已截断，尾部无法核对，不能允许');
  if (detail.previewUnavailable) parts.push('没有可核对的内容预览，不能允许');
  if (detail.unknownSemantics) parts.push('含无法核对的未知字段，不能允许');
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
 * 见 core acp 审批详情），detail 本就不存在的审批同样不门控。但
 * 被标记 previewUnavailable（无可核对内容，issues #410、#504，
 * 不分敏感与否）时不是这个例外：allow 一律不可用，只能拒绝。
 * 含未知语义字段（unknownSemantics，issue #411）同理：预览可能与实际执行范围
 * 不一致，有预览也不能允许。预览被截断（previewTruncated，
 * issue #413）同理：哈希覆盖全文但尾部从未展示，allow_once
 * 与会话授权都是盲批，只能拒绝、拆小后重新请求。受保护文件
 * read 的 detail 故意不带预览且 previewTruncated=false，
 * 仍按路径+哈希审批。
 */
export type ApprovalPreviewState = 'not-needed' | 'ready' | 'loading' | 'unavailable';

/**
 * 单独取回的内容预览（issue #412）：绑定取回时的任务、request 与
 * 内容哈希。request id 可在裁决后复用（内核 id 为 kernel-{call}，
 * 跨轮/跨任务重复常见），只按 request 绑定会把旧卡预览挂到同 id
 * 的新卡上，用户看着 A 的内容批准 B。
 */
export interface ApprovalPreview {
  task: string;
  request: string;
  sha256?: string;
  preview: string;
}

/** 预览是否确属这张卡：任务、request、内容哈希三键全等才算。 */
export function approvalPreviewMatches(
  approval: Pick<Approval, 'task' | 'request' | 'detail'>,
  preview: ApprovalPreview | null | undefined,
): preview is ApprovalPreview {
  return Boolean(
    preview &&
      preview.task === approval.task &&
      preview.request === approval.request &&
      preview.sha256 === approval.detail?.sha256,
  );
}

export function approvalPreviewState(
  approval: Pick<Approval, 'task' | 'request' | 'detail'>,
  preview: ApprovalPreview | null | undefined,
  fetch: ApprovalPreviewFetch,
): ApprovalPreviewState {
  if (!approval.detail) return 'not-needed';
  if (approval.detail.unknownSemantics) return 'unavailable';
  if (approval.detail.previewTruncated) return 'unavailable';
  if (approval.detail.previewUnavailable) return 'unavailable';
  if (approval.detail.kind === 'acp_read' && approval.detail.sensitive) return 'not-needed';
  if (approval.detail.preview !== undefined) return 'ready';
  // refetch 期间旧预览不算就绪（issue #412）：同 id 新卡可能已换内容，
  // 须等本轮取回并三键核对一致才放行，期间判 loading 禁止盲批。
  if (fetch === 'settled' && approvalPreviewMatches(approval, preview)) return 'ready';
  return fetch === 'loading' ? 'loading' : 'unavailable';
}

/** 预览未就绪时 allow 类决定一律不可用；deny 不受影响。 */
export function approvalAllowBlocked(state: ApprovalPreviewState): boolean {
  return state === 'loading' || state === 'unavailable';
}

/**
 * 文字审批的唯一门控入口（issue #314/#361/#395）：历史未追平前
 * `projectionComplete=false`，隐藏所有合格卡，冷启动草稿里残留的「允许」
 * 不得绑定到可能已裁决的卡并发出决定。
 */
export function textApprovalDecision({
  projectionComplete,
  taskId,
  pendingApprovalCount,
  eligibleApprovals,
  approvalPreview,
  approvalPreviewFetch,
  text,
  approvalReply,
  binding,
  draftRevision,
}: {
  projectionComplete: boolean;
  taskId: string;
  pendingApprovalCount: number;
  eligibleApprovals: readonly Approval[];
  approvalPreview?: ApprovalPreview | null;
  approvalPreviewFetch: ApprovalPreviewFetch;
  text: string;
  approvalReply?: boolean;
  binding: ApprovalDraftBinding | null;
  draftRevision: number;
}) {
  const eligible = projectionComplete ? eligibleApprovals : [];
  // 多卡守卫按可见待审批总数（issue #361）：1 张合格卡 + 1 张不合格卡
  // 时用户看到两张，整句指令指代不明，不得只绑合格卡盲批。
  const card = pendingApprovalCount === 1 && eligible.length === 1 ? eligible[0] : null;
  // 锚点含卡片全部内容字段与单独取回的预览（issue #395）：同 reqId
  // 原地更新 target/session/detail 或预览迟到，键即变化。
  const cardKey = approvalCardKey(card ?? null, approvalPreview);
  const choice = projectionComplete && (eligible.length > 0 || approvalReply)
    ? approvalTextChoice(text)
    : null;
  // 绑定锚定草稿开始输入时的卡片（issue #203）：打字中途换卡或同卡
  // 内容变更后，继续编辑不改绑，须清空重输，避免盲批未审阅的新 target。
  const bound = approvalDraftBound(binding, {
    task: taskId,
    card: cardKey,
    revision: draftRevision,
    text,
  });
  // 文字审批与卡片同一门控：预览未就绪时不能盲批允许，拒绝不受影响（issue #227）。
  const cardPreviewState = card
    ? approvalPreviewState(card, approvalPreview, approvalPreviewFetch)
    : null;
  const approvalError =
    pendingApprovalCount > 1
      ? '多个待审批，请在卡片上逐条处理'
      : !bound
        ? approvalDraftCardChanged(binding, { task: taskId, card: cardKey })
          ? '审批已变更，请清空后重新输入'
          : '审批已失效'
        : choice && choice !== 'deny' && cardPreviewState && approvalAllowBlocked(cardPreviewState)
          ? cardPreviewState === 'loading'
            ? '内容预览还在加载，加载好之前不能允许'
            : '内容预览没取到，暂时不能允许；请在卡片上重试预览，或先拒绝'
          : choice === 'allow_session' && !card?.session
            ? '此操作不允许会话授权'
            : null;
  return { card, cardKey, choice, bound, approvalError };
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
  preview?: ApprovalPreview | null,
): string | null {
  if (!card) return null;
  const detail = card.detail;
  // 与卡片渲染口径一致：单独取回且三键匹配本卡的预览覆盖
  // detail.preview；同 request 的旧预览不纳入锚点（issue #412）。
  const previewText =
    approvalPreviewMatches(card, preview) ? preview.preview : detail?.preview;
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
          detail.previewUnavailable ?? false,
          detail.unknownSemantics ?? false,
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
 * 审批卡文本的可见转义（issue #204、#396）：target 与创建任务的
 * title/repo/engine 都是模型可控自由文本。bidi/零宽等格式字符能扰乱
 * 卡面阅读顺序（Trojan Source 式伪造，显示与实际批准内容不一致），
 * 控制符同理。按 Unicode 类别一律显示为字面转义：Cc 控制符、Cf 格式
 * 字符（含 bidi 控制、零宽、方向标记、词连接符、标签字符）、Zl/Zp
 * 行/段分隔符；正常中文、路径与标点不受影响。
 *
 * preserveNewline 只用于普通 target：多行命令的真实换行保留原样展示
 * （块内没有结构标签可伪造），但 \r/\t 仍转义——\r 可伪造行首、\t
 * 宽度不定，两者都会让显示与实际内容对不上。创建任务三字段不保留
 * 换行，字段本身永不产生新行，卡片上只有一组真实的仓库/引擎行。
 */
function escapeApprovalField(value: string, preserveNewline = false): string {
  return value.replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, (ch) => {
    if (ch === '\n') return preserveNewline ? '\n' : '\\n';
    if (ch === '\r') return '\\r';
    if (ch === '\t') return '\\t';
    const code = ch.codePointAt(0) ?? 0;
    return code > 0xffff
      ? `\\u{${code.toString(16)}}`
      : `\\u${code.toString(16).padStart(4, '0')}`;
  });
}

/**
 * 审批内容预览的可见转义（issue #506）：预览正文与 target 同为模型/
 * 适配器可控文本，且是用户据以批准的主体。原样渲染时 bidi 控制、
 * 零宽等格式字符能重排显示顺序（Trojan Source 式伪造），所见与所批
 * 不一致。与 target 同口径转义 Cc/Cf/Zl/Zp，保留真实换行，\\r/\\t
 * 同样转义；正常代码与中文不受影响。只改卡面显示，批准绑定的仍是
 * 原内容哈希。
 */
export function approvalPreviewText(preview: string): string {
  return escapeApprovalField(preview, true);
}

export function approvalTarget(target: string): string {
  const prefix = 'kernel:vela_create:';
  if (target.startsWith(prefix)) {
    try {
      const parts: unknown = JSON.parse(target.slice(prefix.length));
      if (Array.isArray(parts) && parts.length === 3 && parts.every((part) => typeof part === 'string' && part.trim())) {
        const [repo, engine, title] = parts;
        return `创建任务：${escapeApprovalField(title)}\n仓库：${escapeApprovalField(repo)}\n引擎：${escapeApprovalField(engine)}`;
      }
    } catch {
      // Legacy targets aren't necessarily JSON.
    }
  }
  // 普通 target 与解析失败/字段为空的回退分支同口径转义（issue #396）：
  // 此前原样返回，bidi/控制符可伪造卡面显示。
  return escapeApprovalField(target, true);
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
