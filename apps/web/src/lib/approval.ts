import type { KeyboardEvent } from 'react';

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
