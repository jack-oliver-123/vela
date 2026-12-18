export function approvalShortcut(event: {
  key: string;
  target: EventTarget;
  currentTarget: EventTarget;
  defaultPrevented: boolean;
  nativeEvent: { isComposing: boolean };
}) {
  if (event.defaultPrevented || event.nativeEvent.isComposing) return null;
  if (event.key === 'Escape') return 'deny';
  // Enter on a focused button must activate that button's own decision.
  if (event.key === 'Enter' && event.target === event.currentTarget) return 'allow_once';
  return null;
}
