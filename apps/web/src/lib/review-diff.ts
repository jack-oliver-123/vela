import { decodeGitQuotedPath, parseDiff } from './transcript';

type Line = ReturnType<typeof parseDiff>[number];

export interface ReviewDiffFile {
  id: number;
  path: string;
  lines: Line[];
}

export function groupReviewDiff(diff: string) {
  const lines = parseDiff(diff.replace(/\r?\n$/, ''));
  const files: ReviewDiffFile[] = [];
  let file: ReviewDiffFile | undefined;
  for (const line of lines) {
    if (line.kind === 'file') {
      // parseDiff already resolved this file's real path (decoding Git-quoted
      // headers and refining from ---/+++/rename lines); fall back to the raw
      // header only when it could not.
      const path = line.path || line.text.slice('diff --git '.length);
      file = { id: files.length, path, lines: [] };
      files.push(file);
    } else if (file && line.kind === ' ' && line.text.startsWith('rename to ')) {
      const raw = line.text.slice('rename to '.length);
      file.path = decodeGitQuotedPath(raw) ?? raw;
    }
    file?.lines.push(line);
  }
  return { files, lines };
}

export function filterReviewFiles(files: ReviewDiffFile[], query: string) {
  const needle = query.trim().toLowerCase();
  return files.filter((file) => file.path.toLowerCase().includes(needle));
}

// Invalidate responses rather than expecting IPC requests to be abortable.
export class LatestReviewRequest {
  private sequence = 0;

  begin() {
    const sequence = ++this.sequence;
    return () => sequence === this.sequence;
  }

  invalidate() {
    this.sequence++;
  }
}
