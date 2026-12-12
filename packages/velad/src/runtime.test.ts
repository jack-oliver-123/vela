import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import type { TypedNormalizedEvent } from '@vela/protocol';
import { runGit, worktreePathFor } from '@vela/worktree-win';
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
  it('resolves workspace references and text attachments, rejecting escapes and binary input', async () => {
    const root = await repo();
    const runtime = new VelaRuntime({ databasePath: ':memory:', agentLaunch: defaultAgentLaunch() });
    try {
      const { repoId } = await runtime.registerRepository({ path: root });
      const task = await runtime.createTask({ repoId, title: 'references', execMode: 'local' });
      expect(await runtime.findWorkspaceFiles(task.id, 'readm')).toEqual(['README.md']);
      await expect(runtime.prompt(task.id, { prompt: '', references: ['../outside.txt'] })).rejects.toThrow(/outside/);
      const attachment = { name: '附件.txt', mimeType: 'text/plain', data: Buffer.from('中文材料').toString('base64') };
      await expect(runtime.prompt(task.id, { prompt: '', attachments: [{ ...attachment, data: 'AA==' }] })).rejects.toThrow(/UTF-8/);
      expect(runtime.db.latestSeq()).toBe(0);
      await runtime.prompt(task.id, { prompt: '审阅', references: ['README.md'], attachments: [attachment] });
      const transcript = runtime.db.listEvents({ afterSeq: 0 }).filter((event) => event.kind === 'message.delta');
      expect(transcript.filter(({ payload }) => payload.role === 'agent').map(({ payload }) => payload.chunk).join(''))
        .toContain('引用文件：README.md\n# demo\n\n\n附件：附件.txt\n中文材料');
      expect(JSON.stringify(transcript)).not.toContain(attachment.data);
    } finally {
      await runtime.close();
    }
  }, 20_000);

  it('recovers from a crashed ACP process without replaying the interrupted prompt', async () => {
    const root = await repo();
    const runtime = new VelaRuntime({ databasePath: ':memory:', agentLaunch: defaultAgentLaunch() });
    try {
      const { repoId } = await runtime.registerRepository({ path: root });
      const task = await runtime.createTask({ repoId, title: 'ACP restart', execMode: 'local' });
      expect((await runtime.prompt(task.id, '[simulate-acp-exit]')).state).toBe('NEEDS_YOU');
      expect((await runtime.prompt(task.id, '继续下一轮')).state).toBe('READY_FOR_REVIEW');
      const events = runtime.db.listEvents({ afterSeq: 0 });
      const prompts = events.filter((event) => event.kind === 'message.delta' && event.payload.role === 'user');
      expect(prompts).toHaveLength(2);
      expect(events).toContainEqual(expect.objectContaining({ kind: 'message.delta', payload: expect.objectContaining({
        role: 'agent', chunk: '继续下一轮', turnId: 'turn-2',
      }) }));
    } finally {
      await runtime.close();
    }
  }, 20_000);

  it('reports a rejected adapter profile in diagnostics and blocks task creation without fallback', async () => {
    const root = await repo();
    const runtime = new VelaRuntime({ databasePath: ':memory:', agentError: 'adapter fingerprint mismatch' });
    try {
      const { repoId } = await runtime.registerRepository({ path: root });
      await expect(runtime.inspectAgent()).resolves.toMatchObject({ available: false, writeApproval: 'unverified', reason: 'adapter fingerprint mismatch' });
      await expect(runtime.createTask({ repoId, title: 'rejected profile' })).rejects.toThrow('adapter fingerprint mismatch');
      expect(runtime.db.listTasks()).toEqual([]);
    } finally {
      await runtime.close();
    }
  });
  it('validates structured elicitation and closes the same card after answering', async () => {
    const root = await repo();
    const runtime = new VelaRuntime({ databasePath: ':memory:', agentLaunch: defaultAgentLaunch() });
    try {
      const { repoId } = await runtime.registerRepository({ path: root });
      const task = await runtime.createTask({ repoId, title: 'structured question', execMode: 'local' });
      const turn = runtime.prompt(task.id, '[ask]');
      await expect.poll(() => runtime.db.getTask(task.id)?.state, { timeout: 5_000 }).toBe('NEEDS_YOU');
      const request = runtime.db.listEvents({ afterSeq: 0 }).find((event) => event.kind === 'elicitation.request');
      expect(request?.payload.prompt).toContain('选择验收方式');
      expect(() => runtime.respondElicitation(request!.payload.reqId, { choice: 'invalid' })).toThrow(/Invalid elicitation/);
      runtime.respondElicitation(request!.payload.reqId, { choice: 'fast' });
      expect((await turn).state).toBe('READY_FOR_REVIEW');
      expect(runtime.db.listEvents({ afterSeq: request!.seq })).toContainEqual(expect.objectContaining({
        kind: 'elicitation.request', payload: expect.objectContaining({ reqId: request!.payload.reqId, status: 'answered' }),
      }));
    } finally {
      await runtime.close();
    }
  }, 20_000);

  it('denies timed-out approval, records the verdict and leaves no pending work', async () => {
    const root = await repo();
    const runtime = new VelaRuntime({ databasePath: ':memory:', agentLaunch: defaultAgentLaunch(), permissionTimeoutMs: 75 });
    try {
      const { repoId } = await runtime.registerRepository({ path: root });
      const task = await runtime.createTask({ repoId, title: 'approval timeout', execMode: 'local' });
      expect((await runtime.prompt(task.id, '[delegated-write]')).state).toBe('READY_FOR_REVIEW');
      expect(existsSync(join(root, '写入证明.txt'))).toBe(false);
      expect(runtime.db.listEvents({ afterSeq: 0 })).toContainEqual(expect.objectContaining({ kind: 'permission.decision',
        payload: expect.objectContaining({ decision: 'deny', decidedBy: 'timeout' }) }));
      expect(runtime.db.unresolvedPermissions(task.id)).toEqual([]);
    } finally {
      await runtime.close();
    }
  }, 20_000);
  it('blocks unverified external launch before creating a task or spawning it', async () => {
    const root = await repo();
    const runtime = new VelaRuntime({ databasePath: ':memory:', agentLaunch: { command: 'not-a-binary', args: [], env: {} } });
    try {
      const { repoId } = await runtime.registerRepository({ path: root });
      await expect(runtime.createTask({ repoId, title: 'no coverage' })).rejects.toThrow(/无法确认/);
      expect(runtime.db.listTasks()).toEqual([]);
      expect(await runtime.inspectAgent()).toMatchObject({ available: false, writeApproval: 'unverified' });
    } finally {
      await runtime.close();
    }
  });

  it('asks before delegated writes without repository rules and leaves bytes intact on denial', async () => {
    const root = await repo();
    const target = join(root, '写入证明.txt');
    writeFileSync(target, '保留原样\n');
    const runtime = new VelaRuntime({ databasePath: ':memory:', agentLaunch: defaultAgentLaunch() });
    try {
      const { repoId } = await runtime.registerRepository({ path: root });
      const task = await runtime.createTask({ repoId, title: 'delegated write', execMode: 'local' });
      for (const choice of ['deny', 'allow_once'] as const) {
        const seq = runtime.db.latestSeq();
        const completed = runtime.prompt(task.id, '[delegated-write]');
        await expect.poll(() => runtime.db.getTask(task.id)?.state, { timeout: 5_000 }).toBe('NEEDS_YOU');
        const pending = runtime.db.listEvents({ afterSeq: seq }).find((event) => event.kind === 'permission.request');
        expect(pending?.payload.ruleName).toBe('L1_LOCAL_REVERSIBLE');
        expect(readFileSync(target, 'utf8')).toBe('保留原样\n');
        runtime.decidePermission(pending!.payload.reqId, choice);
        await completed;
      }
      expect(readFileSync(target, 'utf8')).toBe('审批后写入\n');
      expect((await runtime.getDiff(task.id)).files.find((file) => file.path === '写入证明.txt')?.patch).toContain('+审批后写入');
    } finally {
      await runtime.close();
    }
  }, 20_000);

  it('preserves history, closes an interrupted approval and resumes the next turn after restart', async () => {
    const root = await repo();
    const options = { databasePath: join(root, '.git', 'vela-test.db'), agentLaunch: defaultAgentLaunch() };
    const original = new VelaRuntime(options);
    const { repoId } = await original.registerRepository({ path: root });
    const task = await original.createTask({ repoId, title: 'restart recovery', execMode: 'local' });
    await original.prompt(task.id, '重启前');
    const session = original.db.getSessionForTask(task.id)!;
    original.db.updateTaskState(task.id, 'NEEDS_YOU');
    const request = original.appendEvent(task.id, session.id, 'permission.request', {
      reqId: 'interrupted-request', riskLevel: 'L1', ruleName: 'test', target: 'file', reason: 'test request',
      allowSessionOption: true, options: ['allow_once', 'deny'],
    });
    await original.close();
    const restarted = new VelaRuntime(options);
    try {
      await restarted.recover();
      expect(restarted.db.getTask(task.id)?.state).toBe('NEEDS_YOU');
      const recovery = restarted.db.listEvents({ afterSeq: request.seq });
      expect(recovery).toContainEqual(expect.objectContaining({ kind: 'permission.decision', payload: expect.objectContaining({ reqId: 'interrupted-request', decision: 'deny' }) }));
      const finished = await restarted.prompt(task.id, '重启后');
      expect(finished.state).toBe('READY_FOR_REVIEW');
      expect(restarted.listCheckpoints(task.id).map((item) => item.turnIndex)).toEqual([2, 1]);
      expect(restarted.db.getSessionForTask(task.id)?.externalSessionId).toBe(session.externalSessionId);
    } finally {
      await restarted.close();
    }
  }, 20_000);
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
  it('reports orphaned and missing managed trees after restart without deleting unknown paths', async () => {
    const restoreHome = withShortHome();
    const root = await repo();
    const options = { databasePath: join(root, '.git', 'recovery.db') };
    const original = new VelaRuntime(options);
    try {
      const { repoId } = await original.registerRepository({ path: root });
      const task = await original.createTask({ repoId, title: 'lost tree' });
      const orphan = worktreePathFor('deadbeef');
      await runGit(root, ['worktree', 'add', '-b', 'vela/orphan', orphan, 'HEAD']);
      await original.close();
      await runGit(root, ['worktree', 'remove', task.worktreePath!]);
      const reopened = new VelaRuntime(options);
      try {
        await reopened.recover();
        expect(reopened.db.getTask(task.id)).toMatchObject({ state: 'NEEDS_YOU', slot: null });
        const entries = await reopened.listWorktrees(repoId);
        expect(entries).toContainEqual(expect.objectContaining({ ownership: 'missing', taskId: task.id }));
        expect(entries).toContainEqual(expect.objectContaining({ ownership: 'orphan', branch: 'refs/heads/vela/orphan' }));
        expect(existsSync(orphan)).toBe(true);
        await runGit(root, ['worktree', 'remove', orphan]);
      } finally {
        await reopened.close();
      }
    } finally {
      restoreHome();
    }
  }, 20_000);

  it('discovers and binds a real external worktree without claiming or deleting it', async () => {
    const root = await repo();
    const parent = mkdtempSync(join(tmpdir(), 'vela-external-'));
    cleanup.push(parent);
    const external = join(parent, '外部 工作树');
    await runGit(root, ['worktree', 'add', '-b', 'outside', external, 'HEAD']);
    const runtime = new VelaRuntime({ databasePath: ':memory:' });
    try {
      const { repoId } = await runtime.registerRepository({ path: external, defaultBaseRef: 'main' });
      expect(runtime.db.getRepository(repoId)?.defaultBaseRef).toBe('main');
      const discovered = (await runtime.listWorktrees(repoId)).find((entry) => entry.ownership === 'external')!;
      expect(discovered.path).toContain('外部 工作树');
      const task = await runtime.createTask({ repoId, title: 'external', existingWorktreePath: discovered.path });
      expect(task).toMatchObject({ ownsWorktree: false, branchName: 'outside' });
      await expect(runtime.createTask({ repoId, title: 'same', existingWorktreePath: external })).rejects.toThrow(/not available/);
      await runtime.deleteTask(task.id);
      expect(existsSync(external)).toBe(true);
      expect((await runtime.listWorktrees(repoId)).find((entry) => entry.ownership === 'external')?.taskId).toBeUndefined();
    } finally {
      await runtime.close();
    }
  }, 15_000);

  it('assigns distinct probed ports and short paths to ten concurrent worktree requests', async () => {
    const restoreHome = withShortHome();
    const root = await repo();
    writeFileSync(join(root, '.vela.local.yaml'), 'isolation:\n  ports:\n    BACKEND_PORT: { base: 43410 }\n    FRONTEND_PORT: { base: 43410 }\n');
    const runtime = new VelaRuntime({ databasePath: ':memory:' });
    try {
      const { repoId, configHash } = await runtime.registerRepository({ path: root });
      runtime.trustRepository(repoId, configHash);
      const tasks = await Promise.all(Array.from({ length: 10 }, (_, index) => runtime.createTask({ repoId, title: `并发 ${index}` })));
      expect(new Set(tasks.map((task) => task.slot)).size).toBe(10);
      expect(new Set(tasks.flatMap((task) => Object.values(task.ports))).size).toBe(20);
      const entries = await runtime.listWorktrees(repoId);
      expect(entries.filter((entry) => entry.ownership === 'managed')).toHaveLength(10);
      expect(tasks.every((task) => Boolean(task.worktreePath && task.worktreePath.length < 60))).toBe(true);
      await Promise.all(tasks.map((task) => runtime.deleteTask(task.id)));
      expect(runtime.db.listTasks()).toEqual([]);
    } finally {
      await runtime.close();
      restoreHome();
    }
  }, 45_000);

  it('shares a Junction and copies only explicitly configured files, including from Git slash-style roots', async () => {
    const restoreHome = withShortHome();
    const root = await repo();
    const sourceModules = join(root, 'frontend', 'node_modules');
    mkdirSync(sourceModules, { recursive: true });
    writeFileSync(join(sourceModules, 'sentinel.txt'), 'shared source');
    writeFileSync(join(root, 'frontend', '应用.local'), 'copy this');
    writeFileSync(join(root, 'frontend', 'unlisted.secret'), 'do not copy');
    writeFileSync(join(root, '.gitignore'), 'node_modules/\n*.local\n');
    await runGit(root, ['add', '.gitignore']);
    await runGit(root, ['commit', '-m', 'ignore local files']);
    writeFileSync(join(root, '.vela.local.yaml'), 'worktree:\n  sharedDirectories: [frontend/node_modules]\n  copyFiles: ["frontend/**/*.local"]\n');
    const runtime = new VelaRuntime({ databasePath: ':memory:' });
    try {
      const { repoId, configHash } = await runtime.registerRepository({ path: root });
      runtime.trustRepository(repoId, configHash);
      const task = await runtime.createTask({ repoId, title: 'Junction and copy' });
      expect(readFileSync(join(task.worktreePath!, 'frontend', '应用.local'), 'utf8')).toBe('copy this');
      expect(existsSync(join(task.worktreePath!, 'frontend', 'unlisted.secret'))).toBe(false);
      writeFileSync(join(sourceModules, 'sentinel.txt'), 'updated source');
      expect(readFileSync(join(task.worktreePath!, 'frontend', 'node_modules', 'sentinel.txt'), 'utf8')).toBe('updated source');
      await runtime.deleteTask(task.id);
      expect(readFileSync(join(sourceModules, 'sentinel.txt'), 'utf8')).toBe('updated source');
      mkdirSync(join(root, 'target'));
      symlinkSync(join(root, 'target'), join(root, 'frontend', 'alias'), 'junction');
      writeFileSync(join(root, '.vela.local.yaml'), 'worktree:\n  sharedDirectories: [frontend/alias]\n');
      runtime.trustRepository(repoId, runtime.previewRepository(repoId).configHash);
      await expect(runtime.createTask({ repoId, title: 'linked build output' })).rejects.toThrow(/linked configuration path/);
    } finally {
      await runtime.close();
      restoreHome();
    }
  }, 20_000);

  it('filters Verify by Git changes and persists running output with task environment and UTF-8', async () => {
    const root = await repo();
    mkdirSync(join(root, 'frontend'));
    writeFileSync(join(root, 'frontend', '中文.txt'), '改动\n');
    writeFileSync(join(root, '.vela.local.yaml'), [
      'isolation:', '  ports:', '    BACKEND_PORT: { base: 43290 }',
      '  env:', '    DB_SCHEMA: "vela_${VELA_TASK_ID}"',
      'verify:', '  fast:', '    - name: matched', '      cwd: frontend', '      when: ["frontend/**"]',
      `      run: node -e "console.log('验证', process.env.DB_SCHEMA, process.env.BACKEND_PORT, require('node:path').basename(process.cwd()))"`,
      '    - name: skipped', '      when: ["backend/**"]', '      run: echo should-not-run',
      '  full:', '    - name: all', '      run: git status --short', '',
    ].join('\n'));
    const runtime = new VelaRuntime({ databasePath: ':memory:' });
    try {
      const { repoId, configHash } = await runtime.registerRepository({ path: root });
      runtime.trustRepository(repoId, configHash);
      const task = await runtime.createTask({ repoId, execMode: 'local', title: 'verification' });
      await runtime.verify(task.id, { tier: 'fast' });
      await runtime.verify(task.id, { tier: 'full' });
      const output = runtime.db.listEvents({ afterSeq: 0, taskId: task.id })
        .filter((event) => event.kind === 'verify.result').map((event) => event.payload);
      const marker = `验证 vela_${task.id} ${task.ports.BACKEND_PORT} frontend`;
      expect(output).toEqual(expect.arrayContaining([
        expect.objectContaining({ stepName: 'matched', status: 'running', logTail: expect.stringContaining(marker) }),
        expect.objectContaining({ stepName: 'matched', status: 'passed', logTail: expect.stringContaining(marker) }),
        expect.objectContaining({ stepName: 'skipped', status: 'skipped', logTail: expect.stringContaining('when') }),
        expect.objectContaining({ stepName: 'all', status: 'passed', tier: 'full' }),
      ]));
    } finally {
      await runtime.close();
    }
  }, 20_000);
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
