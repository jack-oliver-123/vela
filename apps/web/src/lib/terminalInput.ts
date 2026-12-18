const normal: Record<string, string> = {
  Enter: '\r', Backspace: '\x7f', Tab: '\t', Escape: '\x1b',
  ArrowUp: '\x1b[A', ArrowDown: '\x1b[B', ArrowRight: '\x1b[C', ArrowLeft: '\x1b[D',
  Home: '\x1b[H', End: '\x1b[F', Delete: '\x1b[3~',
  PageUp: '\x1b[5~', PageDown: '\x1b[6~',
};
const control = new Set(['a', 'c', 'd', 'e', 'k', 'l', 'r', 'u', 'w', 'z']);

// Fixed normal cursor mode: the current snapshot API does not export DEC modes.
export function terminalKey(event: {
  key: string; altKey?: boolean; ctrlKey?: boolean; metaKey?: boolean;
  shiftKey?: boolean; isComposing?: boolean; hasSelection?: boolean;
}): string | undefined {
  if (event.altKey || event.metaKey || event.isComposing) return;
  const key = event.key.toLowerCase();
  if (event.ctrlKey) {
    if (event.shiftKey || !control.has(key) || (key === 'c' && event.hasSelection)) return;
    return String.fromCharCode(key.charCodeAt(0) - 96);
  }
  if (event.shiftKey && event.key === 'Tab') return; // Keep a keyboard route out.
  return normal[event.key];
}
