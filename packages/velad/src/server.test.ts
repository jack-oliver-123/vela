import { randomBytes } from 'node:crypto';
import { describe, expect, it } from 'vitest';
import { createServer } from './server.js';
import { VelaRuntime } from './runtime.js';

function testRuntime(): VelaRuntime {
  return new VelaRuntime({ databasePath: ':memory:' });
}

describe('velad HTTP security', () => {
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
