const normal: Record<string, string> = {
  Enter: '\r', Backspace: '\x7f', Tab: '\t', Escape: '\x1b',
  ArrowUp: '\x1b[A', ArrowDown: '\x1b[B', ArrowRight: '\x1b[C', ArrowLeft: '\x1b[D',
  Home: '\x1b[H', End: '\x1b[F', Delete: '\x1b[3~',
  PageUp: '\x1b[5~', PageDown: '\x1b[6~',
};
const control = new Set(['a', 'c', 'd', 'e', 'k', 'l', 'r', 'u', 'w', 'z']);

// Text arriving by typing, paste, drag-and-drop or IME commit must stay a
// single line without terminal control characters: without bracketed paste,
// embedded newlines execute line by line and escape/control bytes can
// interrupt or inject sequences. Key sequences are generated separately by
// terminalKey below and never pass through this check, so Ctrl+C, Enter and
// cursor keys keep working. Tab stays allowed as ordinary text input.
export function terminalTextRejection(text: string): 'multiline' | 'control' | undefined {
  if (/[\r\n]/.test(text)) return 'multiline';
  if (/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(text)) return 'control';
  return undefined;
}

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
