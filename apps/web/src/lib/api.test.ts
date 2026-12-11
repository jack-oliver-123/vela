import type { Task } from '@vela/protocol';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from './api';

const task: Task = {
  id: 'task-1', repoId: 'repo-1', title: 'MVP task', mode: 'agents', execMode: 'worktree',
  sandboxTier: 'workspaceWrite', engineId: 'mock-acp', ports: {}, state: 'WORKING', unreadAttention: 0,
  createdAt: 1, updatedAt: 1,
};

afterEach(() => vi.unstubAllGlobals());

describe('API client', () => {
  it('uses relative same-origin REST routes and sends JSON only for a body', async () => {
    const fetchMock = vi.fn()
      .mockResolvedValueOnce(Response.json([]))
      .mockResolvedValueOnce(Response.json(task))
      .mockResolvedValueOnce(Response.json(task));
    vi.stubGlobal('fetch', fetchMock);

    await api.events('task-1', 17);
    await expect(api.prompt('task-1', 'Inspect the diff')).resolves.toEqual(task);
    await expect(api.cancel('task-1')).resolves.toEqual(task);

    expect(fetchMock).toHaveBeenNthCalledWith(1, '/api/v1/tasks/task-1/events?after_seq=17', {
      mode: 'same-origin', redirect: 'error', headers: {},
    });
    expect(fetchMock).toHaveBeenNthCalledWith(2, '/api/v1/tasks/task-1/prompt', {
      method: 'POST', body: '{"prompt":"Inspect the diff"}', mode: 'same-origin', redirect: 'error',
      headers: { 'Content-Type': 'application/json' },
    });
    expect(fetchMock).toHaveBeenNthCalledWith(3, '/api/v1/tasks/task-1/cancel', {
      method: 'POST', mode: 'same-origin', redirect: 'error', headers: {},
    });
  });

  it('handles an empty decision response and reports the daemon error or HTTP status', async () => {
    vi.stubGlobal('fetch', vi.fn()
      .mockResolvedValueOnce(new Response(null, { status: 204 }))
      .mockResolvedValueOnce(Response.json({ error: { code: 'TOKEN_REQUIRED', message: 'A valid Vela token is required' } }, { status: 401 }))
      .mockResolvedValueOnce(new Response('upstream error', { status: 502 })));

    await expect(api.decide('perm-1', 'deny')).resolves.toBeUndefined();
    await expect(api.health()).rejects.toThrow('A valid Vela token is required');
    await expect(api.health()).rejects.toThrow('HTTP 502');
  });
});
