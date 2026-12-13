import { randomBytes } from 'node:crypto';
import { describe, expect, it, vi } from 'vitest';
import { createServer, VELAD_VERSION } from './server.js';
import { probeLock } from './lock.js';
import { VelaRuntime } from './runtime.js';

function testRuntime(): VelaRuntime {
  return new VelaRuntime({ databasePath: ':memory:' });
}

describe('velad HTTP security', () => {
  it('checks daemon identity even when Windows denies process inspection', async () => {
    const token = randomBytes(32).toString('hex');
    const app = createServer(testRuntime(), token);
    const url = await app.listen({ host: '127.0.0.1', port: 0 });
    const lock = { port: Number(new URL(url).port), pid: process.pid, token, version: VELAD_VERSION, startedAt: 1 };
    const denied = vi.spyOn(process, 'kill').mockImplementation(() => {
      throw Object.assign(new Error('Permission denied'), { code: 'EPERM' });
    });
    try {
      expect(await probeLock(lock)).toBe(true);
      expect(await probeLock({ ...lock, pid: lock.pid + 1 })).toBe(false);
      expect(await probeLock({ ...lock, version: 'different' })).toBe(false);
    } finally {
      denied.mockRestore();
      await app.close();
    }
  });

  it('requires a token and rejects unknown origins', async () => {
    const runtime = testRuntime();
    const token = randomBytes(32).toString('hex');
    const app = createServer(runtime, token);
    try {
      const missing = await app.inject({ method: 'GET', url: '/api/v1/health' });
      expect(missing.statusCode).toBe(401);

      const ok = await app.inject({
        method: 'GET',
        url: '/api/v1/health',
        headers: { 'X-Vela-Token': token },
      });
      expect(ok.statusCode).toBe(200);
      expect(ok.json()).toMatchObject({ ok: true, protocolVersion: 'vela/v1' });

      const denied = await app.inject({
        method: 'GET',
        url: '/api/v1/health',
        headers: {
          'X-Vela-Token': token,
          Origin: 'https://evil.example',
        },
      });
      expect(denied.statusCode).toBe(403);
    } finally {
      await app.close();
    }
  });

  it('replays event history after a cursor', () => {
    const runtime = testRuntime();
    const now = Date.now();
    runtime.db.createRepository({
      id: 'repo',
      name: 'repo',
      rootPath: process.cwd(),
      defaultBaseRef: 'HEAD',
    });
    const task = runtime.db.createTask({
      id: 'task',
      repoId: 'repo',
      mode: 'agents',
      execMode: 'local',
      sandboxTier: 'workspaceWrite',
      engineId: 'mock',
      title: 'test',
      baseRef: 'HEAD',
      slot: 0,
      ports: {},
      state: 'WORKING',
    });
    const session = runtime.db.createSession({
      id: 'session',
      taskId: task.id,
      engineId: 'mock',
    });
    const first = runtime.db.appendEvent({
      taskId: task.id,
      sessionId: session.id,
      kind: 'message.delta',
      payload: { role: 'agent', chunk: 'one', turnId: 't1' },
    });
    const second = runtime.db.appendEvent({
      taskId: task.id,
      sessionId: session.id,
      kind: 'message.delta',
      payload: { role: 'agent', chunk: 'two', turnId: 't1' },
    });
    expect(first.seq).toBeLessThan(second.seq);
    expect(
      runtime.db.listEvents({ afterSeq: first.seq }).map((event) => event.seq),
    ).toEqual([second.seq]);
    runtime.db.close();
  });
});

describe('velad task teardown API', () => {
  it('releases the slot and keeps event history through DELETE', async () => {
    const runtime = testRuntime();
    const token = randomBytes(32).toString('hex');
    runtime.db.createRepository({
      id: 'repo',
      name: 'repo',
      rootPath: process.cwd(),
      defaultBaseRef: 'HEAD',
    });
    const task = runtime.db.createTask({
      id: 'task',
      repoId: 'repo',
      mode: 'agents',
      execMode: 'local',
      sandboxTier: 'workspaceWrite',
      engineId: 'mock',
      title: 'teardown',
      baseRef: 'HEAD',
      slot: 0,
      ports: {},
      state: 'WORKING',
    });
    const session = runtime.db.createSession({
      id: 'session',
      taskId: task.id,
      engineId: 'mock',
    });
    runtime.db.appendEvent({
      taskId: task.id,
      sessionId: session.id,
      kind: 'message.delta',
      payload: { role: 'agent', chunk: 'history', turnId: 't1' },
    });
    expect(task.slot).not.toBeNull();

    const app = createServer(runtime, token);
    try {
      await app.listen({ host: '127.0.0.1', port: 0 });
      const address = app.server.address() as { port: number };
      const response = await fetch(
        `http://127.0.0.1:${address.port}/api/v1/tasks/${task.id}`,
        { method: 'DELETE', headers: { 'X-Vela-Token': token } },
      );
      expect(response.status).toBe(204);

      const after = runtime.db.getTask(task.id);
      expect(after).not.toBeNull();
      expect(after!.slot).toBeNull();
      expect(after!.state).toBe('SLEEPING_DONE');
      const events = runtime.db.listEvents({ afterSeq: 0, taskId: task.id });
      expect(events.length).toBeGreaterThan(0);
    } finally {
      await app.close();
    }
  });
});
