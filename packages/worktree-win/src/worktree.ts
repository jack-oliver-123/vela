import {
  cpSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  realpathSync,
  symlinkSync,
  unlinkSync,
  writeFileSync,
} from 'node:fs';
import { homedir } from 'node:os';
import { basename, dirname, isAbsolute, join, relative, resolve } from 'node:path';
import { randomBytes } from 'node:crypto';
import type { VelaConfig } from './config.js';
import { runGit, tryRunGit } from './git.js';

export interface CreateWorktreeOptions {
  repoRoot: string;
  baseRef: string;
  branchSlug: string;
  config: VelaConfig;
  fetch?: boolean;
}

export interface CreatedWorktree {
  id: string;
  path: string;
  branch: string;
  baseRef: string;
  warnings: string[];
}

export interface WorktreeEntry {
  path: string;
  head?: string;
  branch?: string;
  bare: boolean;
  detached: boolean;
}

export function shortId(): string {
  return randomBytes(4).toString('hex');
}

/**
 * Default is `%USERPROFILE%\.vela\wt` per AGENTS.md §3. `VELA_HOME` moves the
 * whole profile (lock, database, worktrees) so isolated test runs and portable
 * installs keep every artifact on the same drive.
 */
export function worktreeBase(): string {
  const home = process.env.VELA_HOME?.trim();
  return join(home ? resolve(home) : join(homedir(), '.vela'), 'wt');
}

export function worktreePathFor(id: string): string {
  return join(worktreeBase(), id);
}

/**
 * Resolve symlinks/junctions in the part of the path that still exists. A
 * Windows profile can itself be a junction, so `resolve()` alone disagrees
 * with the path git records even when both point at the same folder.
 */
export function canonicalPath(input: string): string {
  let current = resolve(input);
  const tail: string[] = [];
  while (!existsSync(current)) {
    const parent = dirname(current);
    if (parent === current) break;
    tail.unshift(basename(current));
    current = parent;
  }
  try {
    current = realpathSync(current);
  } catch {
    // Keep the unresolved path; the comparison stays best-effort.
  }
  const joined = tail.length > 0 ? join(current, ...tail) : current;
  return process.platform === 'win32' ? joined.toLowerCase() : joined;
}

export function assertShortWorktreePath(path: string): void {
  if (path.length >= 60) {
    throw new Error(`Managed worktree path is too long (${path.length}): ${path}`);
  }
}

function slugify(value: string): string {
  const slug = value
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 32);
  return slug || 'task';
}

function assertInside(root: string, path: string): void {
  const rel = relative(resolve(root), resolve(path));
  if (!rel || rel === '..' || rel.split(/[\\/]/)[0] === '..' || isAbsolute(rel)) {
    throw new Error(`Path escapes worktree: ${path}`);
  }
}

function assertNoLinks(root: string, path: string): void {
  const parent = resolve(root);
  assertInside(parent, path);
  let current = resolve(path);
  while (relative(parent, current)) {
    if (lstatSync(current, { throwIfNoEntry: false })?.isSymbolicLink()) {
      throw new Error(`Refusing linked configuration path: ${current}`);
    }
    current = dirname(current);
  }
}

async function linkDirectory(
  repoRoot: string,
  worktreePath: string,
  relativePath: string,
): Promise<{ linked?: true; warning?: string }> {
  const source = resolve(repoRoot, relativePath);
  const target = resolve(worktreePath, relativePath);
  assertNoLinks(repoRoot, source);
  assertNoLinks(worktreePath, target);
  if (!existsSync(source)) return {};
  if (!lstatSync(source).isDirectory()) throw new Error(`Shared path is not a directory: ${relativePath}`);
  if (existsSync(target)) return { warning: `Shared directory already exists in the Worktree: ${relativePath}` };
  mkdirSync(dirname(target), { recursive: true });
  try {
    symlinkSync(source, target, 'junction');
    return { linked: true };
  } catch {
    cpSync(source, target, { recursive: true, verbatimSymlinks: true });
    return { warning: `Junction failed for ${relativePath}; copied instead.` };
  }
}

async function junctionManifest(path: string): Promise<string> {
  const result = await runGit(path, ['rev-parse', '--absolute-git-dir']);
  return join(result.stdout.trim(), 'vela-junctions.json');
}

function detachJunctions(repoRoot: string, worktree: string, directories: string[], detached: Array<{ source: string; path: string }>): void {
  for (const directory of directories) {
    const path = resolve(worktree, directory);
    const source = resolve(repoRoot, directory);
    assertInside(worktree, path);
    assertInside(repoRoot, source);
    if (!lstatSync(path, { throwIfNoEntry: false })?.isSymbolicLink()) continue;
    if (relative(worktree, dirname(path))) assertNoLinks(worktree, dirname(path));
    if (canonicalPath(path) !== canonicalPath(source)) throw new Error(`Shared Junction was changed: ${path}`);
    unlinkSync(path);
    detached.push({ source, path });
  }
}

function globToRegExp(glob: string): RegExp {
  const escaped = glob
    .replaceAll('\\', '/')
    .replace(/[.+^${}()|[\]\\]/g, '\\$&')
    .replaceAll('**/', '\u0001')
    .replaceAll('**', '\u0000')
    .replaceAll('*', '[^/]*')
    .replaceAll('?', '[^/]')
    .replaceAll('\u0001', '(?:.*/)?')
    .replaceAll('\u0000', '.*');
  return new RegExp(`^${escaped}$`, process.platform === 'win32' ? 'i' : '');
}

function collectFiles(
  root: string,
  relativePath: string,
  result: string[],
): void {
  const fullPath = resolve(root, relativePath);
  if (!existsSync(fullPath)) return;
  const stat = readdirSync(fullPath, { withFileTypes: true });
  for (const entry of stat) {
    if (entry.name.toLowerCase() === '.git' || entry.isSymbolicLink()) continue;
    const child = relativePath ? `${relativePath}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      collectFiles(root, child, result);
    } else {
      result.push(child);
    }
  }
}

function copyConfiguredFiles(
  repoRoot: string,
  worktreePath: string,
  patterns: string[],
): string[] {
  const warnings: string[] = [];
  const allFiles: string[] = [];
  for (const pattern of patterns) {
    const normalized = pattern.replaceAll('\\', '/');
    if (/[*?]/.test(normalized)) {
      const segments = normalized.split('/');
      const parent = segments.slice(0, segments.findIndex((segment) => /[*?]/.test(segment))).join('/');
      if (parent) assertNoLinks(repoRoot, resolve(repoRoot, parent));
      collectFiles(repoRoot, parent, allFiles);
    } else {
      allFiles.push(pattern.replaceAll('\\', '/'));
    }
  }
  for (const pattern of patterns) {
    const matcher = globToRegExp(pattern.replaceAll('\\', '/'));
    for (const file of allFiles) {
      if (!matcher.test(file)) continue;
      const source = resolve(repoRoot, file);
      const target = resolve(worktreePath, file);
      assertNoLinks(repoRoot, source);
      assertNoLinks(worktreePath, target);
      if (!existsSync(source)) continue;
      if (!lstatSync(source).isFile()) throw new Error(`copyFiles only accepts files: ${file}`);
      mkdirSync(dirname(target), { recursive: true });
      cpSync(source, target, { recursive: false, force: true });
    }
  }
  return warnings;
}

export async function createWorktree(
  options: CreateWorktreeOptions,
): Promise<CreatedWorktree> {
  const id = shortId();
  const path = worktreePathFor(id);
  assertShortWorktreePath(path);
  mkdirSync(worktreeBase(), { recursive: true });
  if (options.fetch !== false) {
    await tryRunGit(options.repoRoot, ['fetch', 'origin', '--prune']);
  }
  const branch = `vela/${slugify(options.branchSlug)}-${id}`;
  await runGit(options.repoRoot, [
    'worktree',
    'add',
    '-b',
    branch,
    path,
    options.baseRef,
  ]);
  const warnings: string[] = [];
  const junctions: string[] = [];
  let manifest: string | undefined;
  try {
    if (options.config.worktree.sharedDirectories.length) manifest = await junctionManifest(path);
    for (const directory of options.config.worktree.sharedDirectories) {
      const result = await linkDirectory(
        options.repoRoot,
        path,
        directory,
      );
      if (result.linked) junctions.push(directory);
      if (result.warning) warnings.push(result.warning);
    }
    if (manifest) writeFileSync(manifest, JSON.stringify(junctions), 'utf8');
    warnings.push(
      ...copyConfiguredFiles(
        options.repoRoot,
        path,
        options.config.worktree.copyFiles,
      ),
    );
  } catch (error) {
    if (junctions.length && (!manifest || !existsSync(manifest))) detachJunctions(options.repoRoot, path, junctions, []);
    await removeWorktree({
      repoRoot: options.repoRoot,
      path,
      force: true,
    });
    throw error;
  }
  return { id, path, branch, baseRef: options.baseRef, warnings };
}

export async function listWorktrees(repoRoot: string): Promise<WorktreeEntry[]> {
  const { stdout } = await runGit(repoRoot, ['worktree', 'list', '--porcelain', '-z']);
  const entries: WorktreeEntry[] = [];
  let current: Partial<WorktreeEntry> = {};
  for (const line of stdout.split('\0')) {
    if (!line) {
      if (current.path) {
        entries.push({
          path: current.path,
          head: current.head,
          branch: current.branch,
          bare: current.bare ?? false,
          detached: current.detached ?? false,
        });
      }
      current = {};
      continue;
    }
    if (line.startsWith('worktree ')) current.path = line.slice(9);
    if (line === 'bare') current.bare = true;
    if (line === 'detached') current.detached = true;
    if (line.startsWith('HEAD ')) current.head = line.slice(5);
    if (line.startsWith('branch ')) current.branch = line.slice(7);
  }
  if (current.path) {
    entries.push({
      path: current.path,
      head: current.head,
      branch: current.branch,
      bare: current.bare ?? false,
      detached: current.detached ?? false,
    });
  }
  return entries;
}

export async function removeWorktree(options: {
  repoRoot: string;
  path: string;
  force?: boolean;
}): Promise<void> {
  const args = ['worktree', 'remove'];
  if (options.force) args.push('--force');
  args.push(options.path);
  const detached: Array<{ source: string; path: string }> = [];
  try {
    if (existsSync(options.path)) {
      const manifest = await junctionManifest(options.path);
      if (existsSync(manifest)) {
        const directories: unknown = JSON.parse(readFileSync(manifest, 'utf8'));
        if (!Array.isArray(directories) || directories.some((item) => typeof item !== 'string')) throw new Error('Invalid worktree Junction manifest');
        if (!options.force && (await runGit(options.path, ['status', '--porcelain', '--untracked-files=all'])).stdout.trim()) {
          throw new Error('Worktree has uncommitted changes');
        }
        detachJunctions(options.repoRoot, options.path, directories, detached);
      }
    }
    await runGit(options.repoRoot, args);
    if (existsSync(options.path)) throw new Error(`Worktree directory is still present: ${options.path}`);
  } catch (error) {
    if (existsSync(options.path)) {
      for (const link of detached) {
        if (existsSync(dirname(link.path)) && !lstatSync(link.path, { throwIfNoEntry: false })) symlinkSync(link.source, link.path, 'junction');
      }
      throw error;
    }
    // The working tree is already gone (for example it was deleted outside
    // Vela). Prune its stale administrative entry, then accept the removal.
    await runGit(options.repoRoot, ['worktree', 'prune']).catch(() => undefined);
    if ((await listWorktrees(options.repoRoot)).some((entry) => canonicalPath(entry.path) === canonicalPath(options.path))) {
      throw error;
    }
  }
}

export async function findWorktreeBranch(path: string): Promise<string | null> {
  const result = await tryRunGit(path, ['branch', '--show-current']);
  return result.ok ? result.result?.stdout.trim() || null : null;
}
