import type { CSSProperties } from 'react';

export interface TerminalSpan {
  text: string;
  style: CSSProperties;
}

/**
 * A v1 frame whose shape is invalid (bad color/row/span). Distinct from
 * transport/command errors so callers can degrade to the plain-text
 * snapshot instead of retrying the same bad frame forever.
 */
export class TerminalFrameParseError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'TerminalFrameParseError';
  }
}

export function isTerminalFrameParseError(error: unknown): boolean {
  return error instanceof TerminalFrameParseError
    || (error instanceof Error && error.name === 'TerminalFrameParseError');
}

/** Normal terminal poll cadence; snapshot polling keeps this rate. */
export const TERMINAL_POLL_MS = 350;
/** Upper bound for delaying the next structured-frame attempt after bad frames. */
export const TERMINAL_FRAME_MAX_RETRY_DELAY_MS = 30_000;

/**
 * Delay before retrying the structured frame after `consecutiveParseFailures`
 * bad frames in a row. Doubles per failure from the poll cadence and caps at
 * 30s, so one persistently bad frame is not re-fetched every 350ms while the
 * snapshot fallback keeps the terminal usable in the meantime.
 */
export function terminalFrameRetryDelayMs(consecutiveParseFailures: number): number {
  if (consecutiveParseFailures <= 0) return TERMINAL_POLL_MS;
  const doublings = Math.min(consecutiveParseFailures, 7);
  return Math.min(TERMINAL_POLL_MS * 2 ** doublings, TERMINAL_FRAME_MAX_RETRY_DELAY_MS);
}

const ansi = [
  '#23221f', '#d55353', '#7bb16d', '#d7ad5f', '#689bd5', '#b985c5', '#69b5b7', '#c9c7bc',
  '#77756d', '#f27e7a', '#a0d38b', '#f3cd80', '#92bcf5', '#d7a4e2', '#94d6d8', '#faf8f0',
];
const levels = [0, 95, 135, 175, 215, 255];
const byte = (value: unknown): value is number =>
  typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= 255;

const rgb = (r: number, g: number, b: number) => `rgb(${r}, ${g}, ${b})`;

function color(value: unknown): string | undefined {
  if (value === undefined) return;
  if (byte(value)) {
    if (value < 16) return ansi[value];
    if (value < 232) {
      const n = value - 16;
      return rgb(levels[Math.floor(n / 36)], levels[Math.floor(n / 6) % 6], levels[n % 6]);
    }
    const gray = 8 + (value - 232) * 10;
    return rgb(gray, gray, gray);
  }
  if (Array.isArray(value) && value.length === 3 && value.every(byte)) {
    return rgb(value[0], value[1], value[2]);
  }
  throw new TerminalFrameParseError('终端帧颜色无效');
}

const object = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === 'object' && !Array.isArray(value);

/**
 * Convert data-only v1 frames to bounded plain text and an explicit CSS allowlist.
 * Returns null for unknown versions and over-limit frames (caller falls back
 * to the snapshot); throws TerminalFrameParseError for malformed v1 shapes.
 */
export function parseTerminalFrame(frame: unknown): TerminalSpan[][] | null {
  if (!object(frame) || frame.version !== 1) return null;
  if (!Array.isArray(frame.rows)) throw new TerminalFrameParseError('终端帧缺少行');
  if (frame.rows.length > 500) return null;
  let count = 0;
  let characters = 0;
  const rows: TerminalSpan[][] = [];
  for (const row of frame.rows) {
    if (!Array.isArray(row)) throw new TerminalFrameParseError('终端帧行无效');
    count += row.length;
    if (row.length > 500 || count > 20_000) return null;
    const spans: TerminalSpan[] = [];
    for (const span of row) {
      if (!object(span) || typeof span.text !== 'string') throw new TerminalFrameParseError('终端帧文本无效');
      characters += span.text.length;
      if (characters > 1_000_000) return null;
      const fg = color(span.fg);
      const bg = color(span.bg);
      const inverse = span.inverse === true;
      spans.push({
        text: span.text.replace(/[\u0000-\u001f\u007f-\u009f]/g, ''),
        style: {
          color: inverse ? bg ?? '#1f1e1b' : fg,
          backgroundColor: inverse ? fg ?? '#ece9e1' : bg,
          fontWeight: span.bold === true ? 'bold' : undefined,
          textDecoration: span.underline === true ? 'underline' : undefined,
        },
      });
    }
    rows.push(spans);
  }
  return rows;
}

export function unavailableTerminalFrameCommand(error: unknown): boolean {
  const message = String(error).trim();
  return /^(?:Error:\s*)?Command [`'"]?vela_terminal_frame[`'"]? not found\.?$/i.test(message);
}
