import type { CSSProperties } from 'react';

export interface TerminalSpan {
  text: string;
  style: CSSProperties;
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
  throw new Error('终端帧颜色无效');
}

const object = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === 'object' && !Array.isArray(value);

/** Convert data-only v1 frames to bounded plain text and an explicit CSS allowlist. */
export function parseTerminalFrame(frame: unknown): TerminalSpan[][] | null {
  if (!object(frame) || frame.version !== 1) return null;
  if (!Array.isArray(frame.rows)) throw new Error('终端帧缺少行');
  if (frame.rows.length > 500) return null;
  let count = 0;
  let characters = 0;
  const rows: TerminalSpan[][] = [];
  for (const row of frame.rows) {
    if (!Array.isArray(row)) throw new Error('终端帧行无效');
    count += row.length;
    if (row.length > 500 || count > 20_000) return null;
    const spans: TerminalSpan[] = [];
    for (const span of row) {
      if (!object(span) || typeof span.text !== 'string') throw new Error('终端帧文本无效');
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
