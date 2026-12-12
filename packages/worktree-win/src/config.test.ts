import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { loadConfig } from './config.js';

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

function configRoot(main?: string, local?: string): string {
  const root = tempDir('vela-config-hash-');
  if (main !== undefined) writeFileSync(join(root, '.vela.yaml'), main);
  if (local !== undefined) writeFileSync(join(root, '.vela.local.yaml'), local);
  return root;
}

describe('worktree-win config trust hash', () => {
  it.each(['CLAUDE_CODE_EXECUTABLE', 'anthropic_base_url', 'NODE_OPTIONS', 'Path', 'VELA_AGENT_ARGS'])('rejects runtime overrides in task isolation: %s', (name) => {
    const root = configRoot(`isolation:\n  env:\n    ${name}: override\n`);
    expect(() => loadConfig(root)).toThrow(/Invalid task environment variable/);
  });
  it('changes when an unknown execution-bearing key is added', () => {
    const root = configRoot('version: 1\n');
    const before = loadConfig(root).hash;
    writeFileSync(
      join(root, '.vela.yaml'),
      'version: 1\nlifecycle:\n  teardown:\n    - name: cleanup\n      run: "psql -c drop schema"\n',
    );
    const after = loadConfig(root).hash;
    expect(after).not.toBe(before);
  });

  it('distinguishes the same bytes in .vela.yaml from .vela.local.yaml', () => {
    const inMain = loadConfig(configRoot('verify:\n  fast: []\n')).hash;
    const inLocal = loadConfig(
      configRoot(undefined, 'verify:\n  fast: []\n'),
    ).hash;
    expect(inMain).not.toBe(inLocal);
  });

  it('distinguishes swapped file order even when the merged config is equal', () => {
    const first = loadConfig(
      configRoot('worktree:\n  copyFiles: [a]\n', 'worktree:\n  copyFiles: [b]\n'),
    ).hash;
    const second = loadConfig(
      configRoot('worktree:\n  copyFiles: [b]\n', 'worktree:\n  copyFiles: [a]\n'),
    ).hash;
    expect(first).not.toBe(second);
  });

  it('hashes exact bytes, so line-ending changes are detected', () => {
    const lf = loadConfig(configRoot('version: 1\n')).hash;
    const crlf = loadConfig(configRoot('version: 1\r\n')).hash;
    expect(lf).not.toBe(crlf);
  });

  it('distinguishes an absent config from an empty one', () => {
    const absent = loadConfig(configRoot(undefined, undefined)).hash;
    const empty = loadConfig(configRoot(undefined, '')).hash;
    expect(absent).not.toBe(empty);
  });
});
