import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { runGit } from '@vela/worktree-win';
import { defaultAgentLaunch } from './acp-agent.js';
import { VelaRuntime } from './runtime.js';

const cleanup: string[] = [];

afterEach(() => {
  for (const path of cleanup.splice(0)) {
    rmSync(path, { recursive: true, force: true, maxRetries: 5 });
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
