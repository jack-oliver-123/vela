import { readFileSync, statSync } from 'node:fs';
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
  for (const line of output.split(/\r?\n/)) {
    if (!line.trim()) continue;
    const parts = line.split('\t');
    const code = parts[0] ?? '';
    if (code.startsWith('R') && parts[1] && parts[2]) {
      files.push({
        status: 'renamed',
        oldPath: parts[1],
        path: parts[2],
      });
    } else if (parts[1]) {
      files.push({ status: mapStatus(code), path: parts[1] });
    }
  }
  return files;
}

function parseNumstat(output: string): { additions: number; deletions: number } {
  let additions = 0;
  let deletions = 0;
  for (const line of output.split(/\r?\n/)) {
    if (!line.trim()) continue;
    const [add, del] = line.split('\t');
    additions += Number.parseInt(add ?? '0', 10) || 0;
    deletions += Number.parseInt(del ?? '0', 10) || 0;
  }
  return { additions, deletions };
}

function countLines(content: string): number {
  if (!content) return 0;
  return content.split(/\r?\n/).length;
}

function makeUntrackedPatch(path: string, content: string): string {
  const lines = content.split(/\r?\n/);
  return [
    '--- /dev/null',
    `+++ b/${path}`,
    '@@ -0,0 +1,' + lines.length + ' @@',
    ...lines.map((line) => `+${line}`),
  ].join('\n');
}

function truncatePatch(patch: string): { patch: string; truncated: boolean } {
  const lines = patch.split(/\r?\n/);
  if (lines.length <= MAX_PATCH_LINES) {
    return { patch, truncated: false };
  }
  return {
    patch: lines.slice(0, MAX_PATCH_LINES).join('\n'),
    truncated: true,
  };
}

export async function getDiff(
  worktreePath: string,
  baseRef: string,
): Promise<DiffResponse> {
  const nameStatus = await runGit(worktreePath, [
    'diff',
    '--find-renames',
    '--name-status',
    baseRef,
    '--',
  ]);
  const tracked = parseNameStatus(nameStatus.stdout);
  const untrackedResult = await runGit(worktreePath, [
    'ls-files',
    '--others',
    '--exclude-standard',
  ]);
  const untracked = untrackedResult.stdout
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean)
    .slice(0, MAX_FILES)
    .map<NameStatus>((path) => ({ path, status: 'added' }));
  const files: DiffFile[] = [];
  for (const entry of [...tracked, ...untracked].slice(0, MAX_FILES)) {
    if (entry.status === 'added' && untracked.some((item) => item.path === entry.path)) {
      const fullPath = resolve(worktreePath, entry.path);
      let content = '';
      let binary = false;
      try {
        if (statSync(fullPath).size > 2 * 1024 * 1024) {
          binary = true;
        } else {
          content = readFileSync(fullPath, 'utf8');
          binary = content.includes('\u0000');
        }
      } catch {
        binary = true;
      }
      const additions = binary ? 0 : countLines(content);
      const patch = binary
        ? `Binary file ${entry.path}`
        : makeUntrackedPatch(entry.path, content);
      const truncated = truncatePatch(patch);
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
    const diffArgs = [
      'diff',
      '--no-ext-diff',
      '--unified=3',
      baseRef,
      '--',
      entry.path,
    ];
    const patch = await runGit(worktreePath, diffArgs);
    const numstat = await runGit(worktreePath, [
      'diff',
      '--numstat',
      baseRef,
      '--',
      entry.path,
    ]);
    const counts = parseNumstat(numstat.stdout);
    const truncated = truncatePatch(patch.stdout);
    files.push({
      path: entry.path,
      oldPath: entry.oldPath,
      status: entry.status,
      additions: counts.additions,
      deletions: counts.deletions,
      patch: truncated.patch,
      truncated: truncated.truncated,
    });
  }
  return {
    baseRef,
    files,
    additions: files.reduce((sum, file) => sum + file.additions, 0),
    deletions: files.reduce((sum, file) => sum + file.deletions, 0),
  };
}
