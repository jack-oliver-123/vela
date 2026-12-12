import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { loadConfig } from './config.js';
import { createCheckpoint, rollbackCheckpoint } from './checkpoint.js';
import { getDiff } from './diff.js';
import { runGit } from './git.js';
import { findAvailablePort } from './ports.js';
import { listWorktrees, removeWorktree, worktreeBase } from './worktree.js';

const cleanup: string[] = [];

afterEach(() => {
  for (const path of cleanup.splice(0)) {
    rmSync(path, { recursive: true, force: true, maxRetries: 5 });
  }
});

function tempDir(prefix: string): string {
  const path = mkdtempSync(join(tmpdir(), prefix));
  cleanup.push(path);
  return path;
}

async function initRepo(): Promise<string> {
  const path = tempDir('vela-repo-');
  await runGit(path, ['init', '-b', 'main']);
  await runGit(path, ['config', 'user.email', 'test@example.com']);
  await runGit(path, ['config', 'user.name', 'Test']);
  writeFileSync(join(path, 'README.md'), '# test\n');
  await runGit(path, ['add', '.']);
  await runGit(path, ['commit', '-m', 'init']);
  return path;
}

describe('worktree-win config', () => {
  it('merges local config and hashes exact content', () => {
    const root = tempDir('vela-config-');
    writeFileSync(
      join(root, '.vela.yaml'),
      'version: 1\nworktree:\n  sharedDirectories: [node_modules]\nisolation:\n  ports:\n    VELAD_PORT: { base: 47810 }\n',
    );
    writeFileSync(
      join(root, '.vela.local.yaml'),
      'worktree:\n  copyFiles: [.env.local]\n',
    );
    const loaded = loadConfig(root);
    expect(loaded.config.worktree.sharedDirectories).toEqual(['node_modules']);
    expect(loaded.config.worktree.copyFiles).toEqual(['.env.local']);
    expect(loaded.config.isolation.ports.VELAD_PORT?.base).toBe(47810);
    expect(loaded.hash).toHaveLength(64);
  });

  it('rejects build output directories in sharedDirectories', () => {
    const root = tempDir('vela-config-bad-');
    writeFileSync(
      join(root, '.vela.yaml'),
      'worktree:\n  sharedDirectories: [target]\n',
    );
    expect(() => loadConfig(root)).toThrow(/Refusing to share build output/);
  });
});

describe('worktree-win removal', () => {
  it('recovers when the working tree was deleted outside Vela', async () => {
    const repo = await initRepo();
    const path = join(tempDir('vela-wt-parent-'), 'linked');
    await runGit(repo, ['worktree', 'add', '-b', 'vela/manual', path, 'HEAD']);
    // Assert on the branch, not the absolute path: GitHub's Windows runners
    // expose %TEMP% through a profile junction, so os.tmpdir() and git disagree
    // about the prefix even for the same folder.
    const listed = await listWorktrees(repo);
    expect(listed.some((entry) => entry.branch === 'refs/heads/vela/manual')).toBe(true);
    rmSync(path, { recursive: true, force: true });

    // Must not throw: the directory is gone and its administrative entry is
    // pruned even though the recorded path looks different.
    await removeWorktree({ repoRoot: repo, path });

    const remaining = await listWorktrees(repo);
    expect(remaining.some((entry) => entry.branch === 'refs/heads/vela/manual')).toBe(false);
  });
});

describe('worktree-win ports', () => {
  it('finds a free port near the preferred base', async () => {
    const port = await findAvailablePort(45000, 0, 1, 100);
    expect(port).toBeGreaterThanOrEqual(45000);
  });
});

describe('worktree-win diff and checkpoint', () => {
  it('defers large files but includes the last hunk in the explicitly requested patch', async () => {
    const root = await initRepo();
    writeFileSync(join(root, '大文件.txt'), `${'line\r\n'.repeat(2020)}末尾\r\n`);
    const listing = await getDiff(root, 'HEAD', { metadata: true });
    expect(listing.files[0]).toMatchObject({ truncated: true, patch: '' });
    const selected = await getDiff(root, 'HEAD', { path: '大文件.txt' });
    expect(selected.files[0]).toMatchObject({ truncated: false, additions: 2021 });
    expect(selected.files[0]?.patch).toContain('+末尾');
    expect((await getDiff(root, 'HEAD', { path: '../outside' })).files).toEqual([]);
  });

  it('captures tracked and untracked changes, then restores a checkpoint', async () => {
    const repo = await initRepo();
    writeFileSync(join(repo, 'README.md'), '# test\nchanged\n');
    writeFileSync(join(repo, 'new.txt'), 'hello\nworld\n');
    const diff = await getDiff(repo, 'HEAD');
    expect(diff.files.map((file) => file.path).sort()).toEqual([
      'README.md',
      'new.txt',
    ]);
    expect(diff.additions).toBeGreaterThanOrEqual(3);

    const checkpoint = await createCheckpoint({
      worktreePath: repo,
      taskId: 'task1',
      turnIndex: 0,
      summary: 'before edits',
    });
    writeFileSync(join(repo, 'README.md'), '# test\nafter\n');
    await runGit(repo, ['add', 'README.md']);
    const index = (await runGit(repo, ['ls-files', '--stage', '-z'])).stdout;
    writeFileSync(join(repo, 'later.txt'), 'created after checkpoint\n');
    await rollbackCheckpoint({ worktreePath: repo, gitRef: checkpoint.gitRef });
    expect((await runGit(repo, ['ls-files', '--stage', '-z'])).stdout).toBe(index);
    const restored = await getDiff(repo, 'HEAD');
    expect(restored.files.map((file) => file.path)).not.toContain('later.txt');
    expect(restored.files.find((file) => file.path === 'README.md')?.patch).toContain(
      'changed',
    );
  });

  it('loads selected UTF-8 paths on demand for tracked and untracked files', async () => {
    const root = await initRepo();
    writeFileSync(join(root, '中文 空格.txt'), '第一行\r\n第二行\r\n');
    await runGit(root, ['add', '.']);
    await runGit(root, ['commit', '-m', '中文']);
    writeFileSync(join(root, '中文 空格.txt'), '第一行\r\n有变化\r\n');
    writeFileSync(join(root, '新增.txt'), '正文\r\n');
    const metadata = await getDiff(root, 'HEAD', { metadata: true });
    expect(metadata.files.map((file) => [file.path, file.patch])).toEqual([['中文 空格.txt', ''], ['新增.txt', '']]);
    const selected = await getDiff(root, 'HEAD', { path: '新增.txt' });
    expect(selected.files).toEqual([expect.objectContaining({ path: '新增.txt', additions: 1 })]);
    expect(selected.files[0]?.patch).toContain('+正文');
    expect(selected.files[0]?.patch).not.toContain('\r');
  });
});

describe('worktreeBase', () => {
  const originalHome = process.env.VELA_HOME;

  afterEach(() => {
    if (originalHome === undefined) delete process.env.VELA_HOME;
    else process.env.VELA_HOME = originalHome;
  });

  it('defaults to the user profile and follows VELA_HOME when set', () => {
    delete process.env.VELA_HOME;
    expect(worktreeBase()).toBe(join(homedir(), '.vela', 'wt'));

    const override = join(tmpdir(), 'vela-home-test');
    process.env.VELA_HOME = override;
    expect(worktreeBase()).toBe(join(override, 'wt'));
  });
});
