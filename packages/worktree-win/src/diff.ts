import { lstatSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import type { DiffFile, DiffResponse } from '@vela/protocol';
import { runGit } from './git.js';

const MAX_FILES = 200;
const MAX_PATCH_LINES = 2000;

interface NameStatus {
  path: string;
  oldPath?: string;
  status: DiffFile['status'];
}

function mapStatus(code: string): DiffFile['status'] {
  if (code.startsWith('A')) return 'added';
  if (code.startsWith('D')) return 'deleted';
  if (code.startsWith('R')) return 'renamed';
  return 'modified';
}

function parseNameStatus(output: string): NameStatus[] {
  const files: NameStatus[] = [];
  const fields = output.split('\0');
  for (let index = 0; index < fields.length - 1;) {
    const code = fields[index++]!;
    const path = fields[index++]!;
    if (code.startsWith('R')) files.push({ status: 'renamed', oldPath: path, path: fields[index++]! });
    else files.push({ status: mapStatus(code), path });
  }
  return files;
}

function parseNumstat(output: string): Map<string, { additions: number; deletions: number }> {
  const fields = output.split('\0');
  const counts = new Map<string, { additions: number; deletions: number }>();
  for (let index = 0; index < fields.length - 1;) {
    const match = /^([^\t]*)\t([^\t]*)\t([\s\S]*)$/.exec(fields[index++]!);
    if (!match) continue;
    let path = match[3];
    if (!path) {
      index++;
      path = fields[index++]!;
    }
    counts.set(path, { additions: Number.parseInt(match[1]!, 10) || 0, deletions: Number.parseInt(match[2]!, 10) || 0 });
  }
  return counts;
}

function contentLines(content: string): string[] {
  return content ? content.replace(/\r?\n$/, '').split(/\r?\n/) : [];
}

function makeUntrackedPatch(path: string, content: string): string {
  const lines = contentLines(content);
  return [
    '--- /dev/null',
    `+++ b/${path}`,
    '@@ -0,0 +1,' + lines.length + ' @@',
    ...lines.map((line) => `+${line}`),
  ].join('\n');
}

function truncatePatch(patch: string, selected: boolean): { patch: string; truncated: boolean } {
  if (selected) return { patch: patch.replaceAll('\r\n', '\n'), truncated: false };
  const lines = patch.split(/\r?\n/);
  if (lines.length <= MAX_PATCH_LINES) {
    return { patch: lines.join('\n'), truncated: false };
  }
  return {
    patch: lines.slice(0, MAX_PATCH_LINES).join('\n'),
    truncated: true,
  };
}

async function diffEntries(worktreePath: string, baseRef: string) {
  const [nameStatus, untrackedResult] = await Promise.all([
    runGit(worktreePath, ['diff', '--no-ext-diff', '--find-renames', '--name-status', '-z', baseRef, '--']),
    runGit(worktreePath, ['ls-files', '--others', '--exclude-standard', '-z']),
  ]);
  const tracked = parseNameStatus(nameStatus.stdout);
  const untracked = untrackedResult.stdout
    .split('\0')
    .filter(Boolean)
    .map<NameStatus>((path) => ({ path, status: 'added' }));
  return { tracked, untracked };
}

export async function getChangedPaths(worktreePath: string, baseRef: string): Promise<string[]> {
  const { tracked, untracked } = await diffEntries(worktreePath, baseRef);
  return [...tracked, ...untracked].flatMap(({ path, oldPath }) => oldPath ? [oldPath, path] : [path]);
}

export async function getDiff(
  worktreePath: string,
  baseRef: string,
  options: { metadata?: boolean; path?: string } = {},
): Promise<DiffResponse> {
  const { tracked, untracked } = await diffEntries(worktreePath, baseRef);
  const untrackedPaths = new Set(untracked.map((entry) => entry.path));
  const all = [...tracked, ...untracked];
  const entries = options.path === undefined ? (options.metadata ? all : all.slice(0, MAX_FILES)) : all.filter((entry) => entry.path === options.path);
  const files: DiffFile[] = [];
  const args = ['-c', 'core.quotePath=false', '--literal-pathspecs', 'diff', '--no-ext-diff', '--no-textconv', '--find-renames'];
  const numstat = tracked.length ? parseNumstat((await runGit(worktreePath, [...args, '--numstat', '-z', baseRef, '--'])).stdout) : new Map();
  for (const entry of entries) {
    if (untrackedPaths.has(entry.path)) {
      const fullPath = resolve(worktreePath, entry.path);
      const stat = lstatSync(fullPath, { throwIfNoEntry: false });
      if (options.metadata && stat && stat.size > 24 * 1024) {
        files.push({ ...entry, additions: 0, deletions: 0, patch: '', truncated: true });
        continue;
      }
      if (!stat) throw new Error(`Diff file disappeared: ${entry.path}`);
      const tooLarge = stat.size > 2 * 1024 * 1024;
      const content = stat.isFile() && !tooLarge ? readFileSync(fullPath, 'utf8') : '';
      const binary = !stat.isFile() || tooLarge || content.includes('\u0000');
      const additions = binary ? 0 : contentLines(content).length;
      if (options.metadata) {
        files.push({ ...entry, additions, deletions: 0, patch: '', truncated: additions + 3 > MAX_PATCH_LINES });
        continue;
      }
      const patch = tooLarge ? '未跟踪文件大于 2 MiB，请在 IDE 中查看。' : binary
        ? `Binary file ${entry.path}`
        : makeUntrackedPatch(entry.path, content);
      const truncated = truncatePatch(patch, options.path !== undefined);
      files.push({
        path: entry.path,
        status: 'added',
        additions,
        deletions: 0,
        patch: truncated.patch,
        truncated: truncated.truncated,
      });
      continue;
    }
    const paths = entry.oldPath ? [entry.oldPath, entry.path] : [entry.path];
    const counts = numstat.get(entry.path) ?? { additions: 0, deletions: 0 };
    const patch = options.metadata ? '' : (await runGit(worktreePath, [...args, '--unified=3', baseRef, '--', ...paths])).stdout;
    const truncated = truncatePatch(patch, options.path !== undefined);
    files.push({
      path: entry.path,
      oldPath: entry.oldPath,
      status: entry.status,
      additions: counts.additions,
      deletions: counts.deletions,
      patch: truncated.patch,
      truncated: options.metadata ? counts.additions + counts.deletions > MAX_PATCH_LINES : truncated.truncated,
    });
  }
  return {
    baseRef,
    files,
    additions: files.reduce((sum, file) => sum + file.additions, 0),
    deletions: files.reduce((sum, file) => sum + file.deletions, 0),
  };
}
