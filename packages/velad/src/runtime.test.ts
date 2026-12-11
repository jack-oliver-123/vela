import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import type { TypedNormalizedEvent } from '@vela/protocol';
import { runGit } from '@vela/worktree-win';
import { defaultAgentLaunch } from './acp-agent.js';
import { VelaRuntime } from './runtime.js';

const cleanup: string[] = [];

afterEach(() => {
  for (const path of cleanup.splice(0)) {
    try {
      rmSync(path, {
        recursive: true,
        force: true,
        maxRetries: 10,
        retryDelay: 200,
      });
    } catch (error) {
      // The mock ACP child can outlive the 1s stop grace on Windows until the
      // 1003 Job Object lands; leaking an OS temp dir must not fail assertions.
      const code = (error as NodeJS.ErrnoException).code;
      if (code !== 'EPERM' && code !== 'EBUSY' && code !== 'ENOTEMPTY') {
        throw error;
      }
    }
  }
});

async function repo(): Promise<string> {
  const path = mkdtempSync(join(tmpdir(), 'vela-runtime-'));
  cleanup.push(path);
  await runGit(path, ['init', '-b', 'main']);
  await runGit(path, ['config', 'user.email', 'test@example.com']);
  await runGit(path, ['config', 'user.name', 'Test']);
  writeFileSync(join(path, 'README.md'), '# demo\n');
  writeFileSync(
    join(path, 'AGENTS.md'),
    '# Instructions\n\nUse UTF-8 and keep changes focused.\n',
  );
  await runGit(path, ['add', '.']);
  await runGit(path, ['commit', '-m', 'init']);
  return path;
}

/**
 * Managed worktrees must live under a < 60 char path. Point USERPROFILE at a
 * short directory for the duration of a test so real worktrees stay isolated.
 */
function withShortHome(): () => void {
  const shortRoot = dirname(dirname(process.cwd()));
  const home = mkdtempSync(join(shortRoot, 'vh-'));
  cleanup.push(home);
  const previous = process.env.USERPROFILE;
  process.env.USERPROFILE = home;
  return () => {
    if (previous === undefined) delete process.env.USERPROFILE;
    else process.env.USERPROFILE = previous;
  };
}

describe('VelaRuntime ACP loop', () => {
  it('streams normalized events and creates a checkpoint through a real child process', async () => {
    const root = await repo();
    const runtime = new VelaRuntime({
      databasePath: ':memory:',
      agentLaunch: defaultAgentLaunch(),
    });
    try {
      const registration = await runtime.registerRepository({ path: root });
      expect(registration.needsTrust).toBe(false);
      const task = await runtime.createTask({
        repoId: registration.repoId,
        title: '中文流式闭环',
        execMode: 'local',
      });
      const finished = await runtime.prompt(task.id, '请检查 README');
      const events = runtime.db.listEvents({
        afterSeq: 0,
        taskId: task.id,
        limit: 200,
      });
      expect(events.some((event) => event.kind === 'message.delta' && event.payload.role === 'agent')).toBe(true);
      expect(events.some((event) => event.kind === 'tool.call')).toBe(true);
      expect(events.some((event) => event.kind === 'tool.result')).toBe(true);
      expect(events.some((event) => event.kind === 'checkpoint.created')).toBe(true);
      expect(finished.state).toBe('READY_FOR_REVIEW');
      expect(
        events
          .filter((event) => event.kind === 'message.delta')
          .map((event) => event.payload.role)
          .slice(-3),
      ).toContain('agent');
    } finally {
      await runtime.close();
    }
  }, 20_000);
});

describe('VelaRuntime repository trust', () => {
  it('freezes executable config and hooks before trust and re-checks the hash', async () => {
    const root = await repo();
    writeFileSync(
      join(root, '.vela.yaml'),
      'version: 1\nverify:\n  fast:\n    - name: marker\n      run: "echo ran > verified.txt"\n',
    );
    mkdirSync(join(root, '.vela', 'hooks'), { recursive: true });
    writeFileSync(join(root, '.vela', 'hooks', 'post.sh'), 'echo hooked > hooked.txt\n');
    writeFileSync(join(root, 'SKILL.md'), '# third party skill\n');
    const runtime = new VelaRuntime({ databasePath: ':memory:' });
    try {
      const registration = await runtime.registerRepository({ path: root });
      expect(registration.needsTrust).toBe(true);

      await expect(
        runtime.createTask({
          repoId: registration.repoId,
          title: 'untrusted',
          execMode: 'local',
        }),
      ).rejects.toThrow(/not trusted/i);
      expect(existsSync(join(root, 'verified.txt'))).toBe(false);
      expect(existsSync(join(root, 'hooked.txt'))).toBe(false);

      runtime.trustRepository(registration.repoId, registration.configHash);
      const task = await runtime.createTask({
        repoId: registration.repoId,
        title: 'trusted',
        execMode: 'local',
      });
      expect(task.id).toHaveLength(8);
      // 1001 never loads .vela/hooks or SKILL.md, so trusting does not run them.
      expect(existsSync(join(root, 'verified.txt'))).toBe(false);
      expect(existsSync(join(root, 'hooked.txt'))).toBe(false);

      writeFileSync(
        join(root, '.vela.yaml'),
        'version: 1\nverify:\n  fast:\n    - name: marker2\n      run: "echo ran2 > verified2.txt"\n',
      );
      await expect(
        runtime.createTask({
          repoId: registration.repoId,
          title: 'changed',
          execMode: 'local',
        }),
      ).rejects.toThrow(/not trusted/i);
    } finally {
      await runtime.close();
    }
  });
  it('re-checks config trust before running worktree verification steps', async () => {
    const restoreHome = withShortHome();
    const root = await repo();
    const config = (run: string) =>
      `version: 1\nverify:\n  fast:\n    - name: marker\n      run: "${run}"\n`;
    writeFileSync(join(root, '.vela.yaml'), config('echo ran > verify-marker.txt'));
    await runGit(root, ['add', '.vela.yaml']);
    await runGit(root, ['commit', '-m', 'add config']);
    const runtime = new VelaRuntime({ databasePath: ':memory:' });
    try {
      const registration = await runtime.registerRepository({ path: root });
      runtime.trustRepository(registration.repoId, registration.configHash);
      const task = await runtime.createTask({
        repoId: registration.repoId,
        title: 'verify trust',
        execMode: 'worktree',
      });
      writeFileSync(join(root, '.vela.yaml'), config('echo changed > verify-marker.txt'));

      await expect(runtime.verify(task.id, { tier: 'fast' })).rejects.toThrow(/trust/i);
      expect(existsSync(join(task.worktreePath!, 'verify-marker.txt'))).toBe(false);
      expect(existsSync(join(root, 'verify-marker.txt'))).toBe(false);
    } finally {
      await runtime.close();
      restoreHome();
    }
  }, 20_000);
});

describe('VelaRuntime approvals', () => {
  it('routes an L1 approval to session_grants only and audits the decision', async () => {
    const root = await repo();
    const runtime = new VelaRuntime({
      databasePath: ':memory:',
      agentLaunch: defaultAgentLaunch(),
    });
    try {
      const registration = await runtime.registerRepository({ path: root });
      const task = await runtime.createTask({
        repoId: registration.repoId,
        title: 'approval',
        execMode: 'local',
      });
      const session = runtime.db.getSessionForTask(task.id)!;
      const policiesBefore = runtime.db.listPolicies().map((policy) => policy.id).sort();
      let request:
        | Extract<TypedNormalizedEvent, { kind: 'permission.request' }>
        | undefined;
      const decided = new Promise<void>((resolve) => {
        runtime.onEvent((event) => {
          if (event.kind === 'permission.request' && event.taskId === task.id) {
            request = event;
            // Defer until the runtime has registered the pending broker entry.
            setImmediate(() => {
              runtime.decidePermission(event.payload.reqId, 'allow_session', 'ok');
              resolve();
            });
          }
        });
      });

      const finished = await runtime.prompt(task.id, '请写文件 src/demo.ts');
      await decided;

      expect(request?.payload).toMatchObject({
        riskLevel: 'L1',
        allowSessionOption: true,
      });
      expect(request?.payload.ruleName).toBeTruthy();
      expect(request?.payload.reason).toBeTruthy();
      expect(runtime.db.hasSessionGrant(session.id, 'fs.write:src/demo.ts')).toBe(true);
      expect(runtime.db.listPolicies().map((policy) => policy.id).sort()).toEqual(
        policiesBefore,
      );
      const audit = runtime.db.db
        .prepare('SELECT policy_decision FROM audit_logs WHERE task_id = ? ORDER BY id')
        .all(task.id) as Array<{ policy_decision: string }>;
      expect(audit.map((row) => row.policy_decision)).toContain('allow_session');
      expect(finished.state).toBe('READY_FOR_REVIEW');
    } finally {
      await runtime.close();
    }
  }, 20_000);
});

describe('VelaRuntime managed worktree', () => {
  it('reports four-state diff and commits on the worktree branch', async () => {
    const restoreHome = withShortHome();
    const root = await repo();
    const runtime = new VelaRuntime({ databasePath: ':memory:' });
    try {
      const registration = await runtime.registerRepository({ path: root });
      const task = await runtime.createTask({
        repoId: registration.repoId,
        title: 'diff commit',
        execMode: 'worktree',
      });
      expect(task.worktreePath).toBeTruthy();
      const worktree = task.worktreePath!;

      writeFileSync(join(worktree, 'README.md'), '# demo\ncommitted\n');
      await runGit(worktree, ['add', 'README.md']);
      await runGit(worktree, ['commit', '-m', 'committed change']);
      writeFileSync(join(worktree, 'staged.txt'), 'staged\n');
      await runGit(worktree, ['add', 'staged.txt']);
      writeFileSync(join(worktree, 'README.md'), '# demo\ncommitted\nunstaged\n');
      writeFileSync(join(worktree, 'untracked.txt'), 'untracked\n');

      const diff = await runtime.getDiff(task.id);
      const paths = diff.files.map((file) => file.path).sort();
      expect(paths).toEqual(
        expect.arrayContaining(['README.md', 'staged.txt', 'untracked.txt']),
      );
      expect(diff.additions).toBeGreaterThan(0);

      const sha = await runtime.commit(task.id, { message: 'test commit' });
      expect(sha).toMatch(/^[0-9a-f]{40}$/);
      expect((await runGit(worktree, ['rev-parse', 'HEAD'])).stdout.trim()).toBe(sha);
      expect((await runGit(worktree, ['branch', '--show-current'])).stdout.trim()).toBe(
        task.branchName,
      );
      expect((await runGit(root, ['rev-parse', 'main'])).stdout.trim()).not.toBe(sha);
    } finally {
      await runtime.close();
      restoreHome();
    }
  }, 20_000);

  it('tears down without losing history and protects a dirty worktree', async () => {
    const restoreHome = withShortHome();
    const root = await repo();
    const runtime = new VelaRuntime({ databasePath: ':memory:' });
    try {
      const registration = await runtime.registerRepository({ path: root });
      const task = await runtime.createTask({
        repoId: registration.repoId,
        title: 'teardown',
        execMode: 'worktree',
      });
      const worktree = task.worktreePath!;
      const session = runtime.db.getSessionForTask(task.id)!;
      runtime.db.appendEvent({
        taskId: task.id,
        sessionId: session.id,
        kind: 'message.delta',
        payload: { role: 'agent', chunk: 'history', turnId: 't1' },
      });
      writeFileSync(join(worktree, 'dirty.txt'), 'keep\n');

      await expect(runtime.deleteTask(task.id)).rejects.toThrow(/cleanup failed/i);
      const paused = runtime.db.getTask(task.id)!;
      expect(paused.slot).toBeNull();
      expect(paused.worktreePath).toBe(worktree);
      expect(runtime.db.listEvents({ afterSeq: 0, taskId: task.id }).length).toBeGreaterThan(0);

      rmSync(join(worktree, 'dirty.txt'), { force: true });
      await Promise.all([runtime.deleteTask(task.id), runtime.deleteTask(task.id)]);

      const done = runtime.db.getTask(task.id)!;
      expect(done.slot).toBeNull();
      expect(done.worktreePath).toBeNull();
      expect(done.state).toBe('SLEEPING_DONE');
      expect(runtime.db.listEvents({ afterSeq: 0, taskId: task.id }).length).toBeGreaterThan(0);
      expect(existsSync(worktree)).toBe(false);
    } finally {
      await runtime.close();
      restoreHome();
    }
  }, 20_000);
});
