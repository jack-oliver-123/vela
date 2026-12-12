import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { expect, it, vi } from 'vitest';
import { createWorktree, loadConfig, removeWorktree, runGit } from './index.js';

vi.mock('node:fs', async (importOriginal) => ({
  ...await importOriginal<typeof import('node:fs')>(),
  symlinkSync: () => { throw Object.assign(new Error('Junction unavailable'), { code: 'EPERM' }); },
}));

it('copies the directory and reports the fallback when Junction creation fails', async () => {
  const home = mkdtempSync(join(dirname(dirname(process.cwd())), 'vf-'));
  vi.stubEnv('VELA_HOME', home);
  const repoRoot = join(home, 'repo');
  try {
    mkdirSync(join(repoRoot, 'deps'), { recursive: true });
    writeFileSync(join(repoRoot, '.gitignore'), 'deps/\n');
    writeFileSync(join(repoRoot, '.vela.yaml'), 'worktree:\n  sharedDirectories: [deps]\n');
    writeFileSync(join(repoRoot, 'deps', 'fixture.txt'), 'initial');
    await runGit(repoRoot, ['init', '-b', 'main']);
    await runGit(repoRoot, ['add', '.']);
    await runGit(repoRoot, ['-c', 'user.name=Test', '-c', 'user.email=test@localhost', 'commit', '-m', 'base']);
    const tree = await createWorktree({ repoRoot, config: loadConfig(repoRoot).config, baseRef: 'HEAD', branchSlug: 'copy', fetch: false });
    expect(tree.warnings).toEqual([expect.stringContaining('copied instead')]);
    writeFileSync(join(repoRoot, 'deps', 'fixture.txt'), 'changed');
    expect(readFileSync(join(tree.path, 'deps', 'fixture.txt'), 'utf8')).toBe('initial');
    await removeWorktree({ repoRoot, path: tree.path });
  } finally {
    vi.unstubAllEnvs();
    rmSync(home, { recursive: true, force: true, maxRetries: 5 });
  }
}, 15_000);
