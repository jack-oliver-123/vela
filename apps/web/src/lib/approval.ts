import type { KeyboardEvent } from 'react';
import type { ApprovalDetail } from './types';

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
  if (detail.sensitive) parts.push('敏感路径，每次写入都要单独确认');
  return parts.length ? parts.join(' · ') : null;
}

export function approvalTextChoice(text: string): 'allow_once' | 'allow_session' | 'deny' | null {
  switch (text.trim()) {
    case '允许这一次': return 'allow_once';
    case '会话允许': return 'allow_session';
    case '拒绝': return 'deny';
    default: return null;
  }
}

export function approvalTarget(target: string): string {
  const prefix = 'kernel:vela_create:';
  if (!target.startsWith(prefix)) return target;
  try {
    const parts: unknown = JSON.parse(target.slice(prefix.length));
    if (Array.isArray(parts) && parts.length === 3 && parts.every((part) => typeof part === 'string' && part.trim())) {
      const [repo, engine, title] = parts;
      return `创建任务：${title}\n仓库：${repo}\n引擎：${engine}`;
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
