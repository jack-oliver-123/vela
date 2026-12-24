export interface TerminalSize {
  rows: number;
  cols: number;
}

// Only a fallback for when the container cannot be measured yet; the
// ResizeObserver sync replaces it with the real container size as soon as
// the output pane is mounted.
export const FALLBACK_TERMINAL_SIZE: TerminalSize = { rows: 30, cols: 120 };

// The core rejects sizes outside 2..=500 (terminal::Terminal::open/resize).
const MIN_SIZE = 2;
const MAX_SIZE = 500;

function clamp(value: number): number {
  return Math.min(MAX_SIZE, Math.max(MIN_SIZE, value));
}

// Convert the output pane's content box into terminal rows/cols using the
// measured monospace cell size. Returns undefined when any input is not a
// positive finite number, so callers keep the previous size instead of
// resizing ConPTY to a bogus geometry.
export function terminalSizeForBox(box: {
  width: number;
  height: number;
  charWidth: number;
  lineHeight: number;
}): TerminalSize | undefined {
  const { width, height, charWidth, lineHeight } = box;
  if (![width, height, charWidth, lineHeight].every((value) => Number.isFinite(value) && value > 0)) {
    return undefined;
  }
  return {
    rows: clamp(Math.floor(height / lineHeight)),
    cols: clamp(Math.floor(width / charWidth)),
  };
}

export function sameTerminalSize(a: TerminalSize | undefined, b: TerminalSize): boolean {
  return a?.rows === b.rows && a?.cols === b.cols;
}
