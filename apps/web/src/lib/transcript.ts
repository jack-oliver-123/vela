/**
 * 聊天记录的视图辅助与 diff 解析。事件 → 投影的解析已收敛到
 * taskProjection.ts（issue #241）；这里只保留行渲染窗口、稳定行键
 * 的再导出（兼容旧导入路径）与与事件无关的 diff 文本解析。
 */
export {
  TRANSCRIPT_RENDER_WINDOW,
  applyEvents,
  applyMemoryCandidate,
  emptyTranscript,
  transcriptRowKey,
  visibleTranscriptRows,
} from './taskProjection';

export interface DiffLine {
  text: string;
  kind: ' ' | '+' | '-' | '@' | 'file';
  old: number | null;
  new: number | null;
  path: string;
}

const GIT_PATH_ESCAPES = new Map<string, number>([
  ['a', 7], ['b', 8], ['f', 12], ['n', 10], ['r', 13], ['t', 9], ['v', 11],
  ['\\', 92], ['"', 34],
]);

/** Decode a C-style quoted path as emitted by Git (`"b/tab\tfile"`, octal UTF-8 bytes). */
export function decodeGitQuotedPath(value: string): string | null {
  const match = /^"((?:[^"\\]|\\.)*)"$/.exec(value.trim());
  if (!match) return null;
  const input = match[1];
  const bytes: number[] = [];
  const encoder = new TextEncoder();
  for (let index = 0; index < input.length; index += 1) {
    const char = input[index];
    if (char !== '\\') {
      const unicode = String.fromCodePoint(input.codePointAt(index)!);
      bytes.push(...encoder.encode(unicode));
      index += unicode.length - 1;
      continue;
    }
    const octal = /^[0-7]{3}/.exec(input.slice(index + 1));
    if (octal) {
      const byte = Number.parseInt(octal[0], 8);
      if (byte > 255) return null;
      bytes.push(byte);
      index += 3;
      continue;
    }
    const escaped = GIT_PATH_ESCAPES.get(input[index + 1]);
    if (escaped === undefined) return null;
    bytes.push(escaped);
    index += 1;
  }
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(Uint8Array.from(bytes));
  } catch {
    return null;
  }
}

function stripDiffPrefix(value: string): string {
  return value.startsWith('a/') || value.startsWith('b/') ? value.slice(2) : value;
}

/** New-side path from the `diff --git <old> <new>` header (best effort; ---/+++ refine it). */
function diffHeaderPath(rest: string): string {
  if (rest.startsWith('"')) {
    const first = /^"(?:[^"\\]|\\.)*"/.exec(rest)?.[0];
    const second = first ? rest.slice(first.length).trim() : '';
    const decodedSecond = decodeGitQuotedPath(second);
    if (decodedSecond) return stripDiffPrefix(decodedSecond);
    if (second.startsWith('b/')) return second.slice(2);
    const decodedFirst = first ? decodeGitQuotedPath(first) : null;
    return decodedFirst ? stripDiffPrefix(decodedFirst) : '';
  }
  const quotedNew = / ("b\/(?:[^"\\]|\\.)*")$/.exec(rest)?.[1];
  if (quotedNew) {
    const decoded = decodeGitQuotedPath(quotedNew);
    if (decoded) return stripDiffPrefix(decoded);
  }
  // Unquoted paths may contain spaces; when both sides match, that split is unambiguous.
  const splits = [...rest.matchAll(/ b\//g)]
    .map(({ index }) => [rest.slice(2, index), rest.slice(index + 3)] as const);
  const equal = splits.find(([oldPath, newPath]) => oldPath === newPath);
  if (equal) return equal[1];
  const last = splits[splits.length - 1];
  return last ? last[1] : rest;
}

/** Path from a `--- `/`+++ ` header value; null for `/dev/null` or an empty value. */
function headerPathValue(value: string): string | null {
  const trimmed = value.trim();
  // Unquoted values may carry a tab-separated timestamp; quoted ones are the whole path.
  const raw = decodeGitQuotedPath(trimmed) ?? trimmed.split('\t', 1)[0];
  if (!raw || raw === '/dev/null') return null;
  return stripDiffPrefix(raw);
}

export function parseDiff(diff: string): DiffLine[] {
  const lines: DiffLine[] = [];
  let path = '';
  let fileLine: DiffLine | null = null;
  let oldLine = 0;
  let newLine = 0;
  // Remaining old/new lines in the current hunk; null outside a hunk, where
  // +++/--- are file headers rather than content lines.
  let hunk: { oldCount: number; newCount: number } | null = null;
  const setPath = (next: string) => {
    path = next;
    if (fileLine) fileLine.path = next;
  };
  for (const text of diff.split(/\r?\n/)) {
    if (text.startsWith('diff --git ')) {
      hunk = null;
      path = diffHeaderPath(text.slice('diff --git '.length));
      fileLine = { text, kind: 'file', old: null, new: null, path };
      lines.push(fileLine);
      continue;
    }
    if (text.startsWith('@@')) {
      const range = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(?: |$)/.exec(text);
      if (range) {
        oldLine = Number(range[1]);
        newLine = Number(range[3]);
        hunk = { oldCount: Number(range[2] ?? '1'), newCount: Number(range[4] ?? '1') };
        lines.push({ text, kind: '@', old: null, new: null, path });
      } else {
        hunk = null;
        lines.push({ text, kind: ' ', old: null, new: null, path });
      }
      continue;
    }
    if (hunk) {
      const kind = text[0];
      if (kind === '\\') {
        // "\ No newline at end of file" consumes no line on either side.
        lines.push({ text, kind: ' ', old: null, new: null, path });
        continue;
      }
      const consumesOld = kind === '-' || kind === ' ' || text === '';
      const consumesNew = kind === '+' || kind === ' ' || text === '';
      if ((consumesOld || consumesNew) &&
          (!consumesOld || hunk.oldCount > 0) && (!consumesNew || hunk.newCount > 0)) {
        lines.push({
          text,
          kind: kind === '+' || kind === '-' ? kind : ' ',
          old: consumesOld ? oldLine++ : null,
          new: consumesNew ? newLine++ : null,
          path,
        });
        if (consumesOld) hunk.oldCount -= 1;
        if (consumesNew) hunk.newCount -= 1;
        if (hunk.oldCount === 0 && hunk.newCount === 0) hunk = null;
        continue;
      }
      // A line the hunk counts cannot account for ends the hunk; fall through
      // and treat it as a header/meta line instead of inventing line numbers.
      hunk = null;
    }
    if (text.startsWith('--- ') || text.startsWith('+++ ')) {
      const headerPath = headerPathValue(text.slice(4));
      if (headerPath) setPath(headerPath);
    } else if (text.startsWith('rename to ') || text.startsWith('copy to ')) {
      const raw = text.slice(text.indexOf('to ') + 3);
      setPath(decodeGitQuotedPath(raw) ?? raw);
    }
    lines.push({ text, kind: ' ', old: null, new: null, path });
  }
  return lines;
}
