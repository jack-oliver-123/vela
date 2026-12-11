import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Task } from '@vela/protocol';
import { runGit } from '@vela/worktree-win';
import { expect, it } from 'vitest';
import { defaultAgentLaunch } from './acp-agent.js';
import { VelaRuntime } from './runtime.js';
import { createServer } from './server.js';

it('stops and releases the slot once, makes a dirty cleanup retryable, and retains the branch and transcript', async () => {
  const repo = mkdtempSync(join(tmpdir(), 'vela-teardown-'));
  const runtime = new VelaRuntime({ databasePath: ':memory:', agentLaunch: defaultAgentLaunch() });
  const app = createServer(runtime, 'teardown-test-token');
  const api = (method: 'GET' | 'POST' | 'DELETE', url: string, payload?: object) =>
    app.inject({ method, url: `/api/v1${url}`, headers: { 'X-Vela-Token': 'teardown-test-token' }, payload });
  try {
    await runGit(repo, ['init', '-b', 'main']);
    await runGit(repo, ['config', 'user.email', 'fixture@example.test']);
    await runGit(repo, ['config', 'user.name', 'cuiqinwei']);
    writeFileSync(join(repo, 'README.md'), '# teardown fixture\n');
    await runGit(repo, ['add', '.']);
    await runGit(repo, ['commit', '-m', 'fixture']);
    const { repoId } = (await api('POST', '/repos', { path: repo, defaultBaseRef: 'HEAD' })).json();
    const created = await api('POST', '/tasks', { repoId, title: 'first' });
    expect(created.statusCode).toBe(201);
    const task = created.json<Task>();
    const url = `/tasks/${task.id}`;
    expect((await api('POST', `${url}/prompt`, { prompt: '检查 README' })).json()).toMatchObject({ state: 'READY_FOR_REVIEW' });
    const path = task.worktreePath!;
    writeFileSync(join(path, 'answer.txt'), '保留这项改动\n');
    const dirty = await Promise.all([api('DELETE', url), api('DELETE', url)]);
    expect(dirty.map((response) => response.statusCode)).toEqual([409, 409]);
    expect(existsSync(join(path, 'answer.txt'))).toBe(true);
    expect((await api('GET', '/tasks')).json()).toContainEqual(expect.objectContaining({ id: task.id, slot: null }));
    expect((await api('POST', `${url}/prompt`, { prompt: 'must not relaunch' })).statusCode).toBe(409);
    const replacement = (await api('POST', '/tasks', { repoId, title: 'replacement' })).json<Task>();
    expect(replacement.slot).toBe(task.slot);
    expect((await api('GET', `${url}/diff`)).json()).toMatchObject({ files: [expect.objectContaining({ path: 'answer.txt' })] });
    const commit = (await api('POST', `${url}/git/commit`, { message: 'save fixture' })).json().commit;
    expect(commit).toMatch(/^[a-f0-9]{40}$/);
    const clean = await Promise.all([api('DELETE', url), api('DELETE', url)]);
    expect(clean.map((response) => response.statusCode)).toEqual([204, 204]);
    expect((await api('DELETE', url)).statusCode).toBe(204);
    expect(existsSync(path)).toBe(false);
    expect((await runGit(repo, ['rev-parse', task.branchName!])).stdout.trim()).toBe(commit);
    expect((await api('GET', '/tasks')).json()).not.toContainEqual(expect.objectContaining({ id: task.id }));
    expect((await api('GET', `${url}/events`)).json()).toContainEqual(expect.objectContaining({
      kind: 'message.delta', payload: expect.objectContaining({ role: 'agent' }),
    }));
    expect((await api('DELETE', `/tasks/${replacement.id}`)).statusCode).toBe(204);
  } finally {
    await app.close();
    const remaining = await runGit(repo, ['worktree', 'list', '--porcelain']);
    for (const line of remaining.stdout.split(/\r?\n/)) {
      if (line.startsWith('worktree ') && line.slice(9).replaceAll('\\', '/') !== repo.replaceAll('\\', '/')) {
        await runGit(repo, ['worktree', 'remove', '--force', line.slice(9)]);
      }
    }
    rmSync(repo, { recursive: true, force: true, maxRetries: 5 });
  }
}, 30_000);
