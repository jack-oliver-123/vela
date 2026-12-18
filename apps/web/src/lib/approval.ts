import type { KeyboardEvent } from 'react';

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
