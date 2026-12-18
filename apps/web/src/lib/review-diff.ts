import { parseDiff } from './transcript';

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
      // Use the current header, not parser state left over from the previous file.
      const header = line.text.slice('diff --git '.length);
      const path = header.match(/ ("b\/.*")$/)?.[1]?.replace(/^"b\//, '').slice(0, -1)
        ?? [...header.matchAll(/ b\//g)]
          .map(({ index }) => [header.slice(2, index), header.slice(index + 3)] as const)
          .find(([oldPath, newPath]) => oldPath === newPath)?.[1]
        ?? header.match(/ b\/(.+)$/)?.[1]
        ?? header;
      file = { id: files.length, path, lines: [] };
      files.push(file);
    } else if (file && line.kind === ' ' && line.text.startsWith('rename to ')) {
      file.path = line.text.slice('rename to '.length);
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
