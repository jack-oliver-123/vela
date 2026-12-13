import type { DiffResponse, HealthResponse, Repository, Task, TypedNormalizedEvent, WebSocketServerMessage } from '@vela/protocol';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const repo: Repository = {
  id: 'repo-1', name: 'sample', rootPath: 'C:/sample', envKind: 'windows', defaultBaseRef: 'main', createdAt: 1,
};
const task: Task = {
  id: 'task-1', repoId: repo.id, title: 'MVP task', mode: 'agents', execMode: 'worktree',
  sandboxTier: 'workspaceWrite', engineId: 'mock-acp', state: 'WORKING', branchName: 'vela/mvp', ports: {},
  unreadAttention: 0, createdAt: 1, updatedAt: 1,
};
const health: HealthResponse = {
  ok: true, version: '0.1.1002', protocolVersion: 'vela/v1', pid: 1, port: 47810, startedAt: 1, eventSeq: 3,
};
const diff: DiffResponse = {
  baseRef: 'main', additions: 2, deletions: 1,
  files: [
    { path: 'src/index.ts', status: 'modified', additions: 1, deletions: 1, patch: '@@\n-old text\n+new text', truncated: false },
    { path: 'notes.txt', status: 'added', additions: 1, deletions: 0, patch: '@@\n+new note', truncated: false },
  ],
};
const eventBase = { taskId: task.id, sessionId: 'session-1', createdAt: 1 };
const replay = [
  { ...eventBase, seq: 1, kind: 'message.delta', payload: { role: 'agent', chunk: 'Recovered transcript', turnId: 'turn-1' } },
  {
    ...eventBase, seq: 2, kind: 'permission.request',
    payload: {
      reqId: 'perm-1', target: 'git status', riskLevel: 'L2', ruleName: 'Execution rule', reason: 'Confirmation required',
      allowSessionOption: false, options: ['allow_once', 'deny'],
    },
  },
  { ...eventBase, seq: 3, kind: 'task.state_changed', payload: { prevState: 'WORKING', nextState: 'NEEDS_YOU', reason: 'permission requested' } },
] satisfies [TypedNormalizedEvent, TypedNormalizedEvent, TypedNormalizedEvent];

class SocketStub {
  static connections: SocketStub[] = [];
  readonly [Symbol.toStringTag] = 'WebSocket';
  onopen?: () => void;
  onmessage?: (event: { data: string }) => void;
  onclose?: () => void;
  close = vi.fn();
  send = vi.fn();

  constructor(readonly url: string, readonly protocols: string | string[]) {
    SocketStub.connections.push(this);
  }

  receive(message: WebSocketServerMessage) {
    this.onmessage?.({ data: JSON.stringify(message) });
  }
}

const fetchMock = vi.fn(async (path: string, _init?: RequestInit): Promise<Response> => {
  switch (path) {
    case '/': return new Response('<meta name="vela-bootstrap" content="fresh-nonce">');
    case '/api/v1/bootstrap': return Response.json({ token: 'test-token' });
    case '/api/v1/repos': return Response.json([repo]);
    case '/api/v1/tasks': return Response.json([task]);
    case '/api/v1/health': return Response.json(health);
    case `/api/v1/tasks/${task.id}/diff?metadata=true`: return Response.json(diff);
    case `/api/v1/tasks/${task.id}/diff?path=src%2Findex.ts`: return Response.json({ ...diff, files: [diff.files[0]] });
    case `/api/v1/tasks/${task.id}/diff?path=notes.txt`: return Response.json({ ...diff, files: [diff.files[1]] });
    case `/api/v1/tasks/${task.id}/checkpoints`: return Response.json([]);
    case `/api/v1/tasks/${task.id}/files?q=src`: return Response.json(['src/index.ts']);
    case `/api/v1/tasks/${task.id}/prompt`: return Response.json({ ...task, state: 'READY_FOR_REVIEW' });
    case '/api/v1/permissions/perm-1/decide': return new Response(null, { status: 204 });
    default: throw new Error(`Unexpected fetch: ${path}`);
  }
});
let unmount: (() => void) | undefined;

function button(label: string) {
  const found = [...document.querySelectorAll('button')].find((item) => item.textContent?.trim() === label);
  if (!found) throw new Error(`Missing button: ${label}`);
  return found;
}

async function startApp() {
  const { app } = await import('./main');
  unmount = () => app.unmount();
  const socket = await vi.waitFor(() => {
    const current = SocketStub.connections.at(-1);
    if (!current) throw new Error('Application did not open the event socket');
    return current;
  });
  socket.onopen?.();
  return socket;
}

beforeEach(() => {
  vi.resetModules();
  fetchMock.mockClear();
  SocketStub.connections.length = 0;
  localStorage.clear();
  document.body.innerHTML = '<div id="app"></div>';
  document.head.innerHTML = '<meta name="vela-bootstrap" content="test-nonce">';
  vi.stubGlobal('fetch', fetchMock);
  vi.stubGlobal('WebSocket', SocketStub);
});

afterEach(() => {
  unmount?.();
  unmount = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe('web entry', () => {
  it('routes desktop controls, suppresses replay toasts and clears resolved badges', async () => {
    const invoke = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal('velaDesktop', invoke);
    localStorage.setItem('vela:notifications', 'true');
    const socket = await startApp();
    socket.receive({ type: 'events', events: replay });
    socket.receive({ type: 'sync.complete', latest_seq: 3 });
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith('attention'));
    expect(invoke).not.toHaveBeenCalledWith('toast');
    document.querySelector<HTMLButtonElement>('[title="隐藏到托盘"]')!.click();
    expect(invoke).toHaveBeenCalledWith('hide');
    window.dispatchEvent(new CustomEvent('vela:shortcut', { detail: 'layout.toggleSidebar' }));
    await vi.waitFor(() => expect(document.querySelector('[title="展开侧栏 (Ctrl+B)"]')).not.toBeNull());
    invoke.mockClear();
    socket.receive({ type: 'event', event: { ...eventBase, seq: 4, kind: 'task.state_changed',
      payload: { prevState: 'NEEDS_YOU', nextState: 'WORKING', reason: 'resolved' } } });
    await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith('clear'));
    socket.receive({ type: 'events', events: [{ ...replay[2], seq: 5 }, { ...replay[2], seq: 5 }] });
    await vi.waitFor(() => expect(invoke.mock.calls.filter(([action]) => action === 'toast')).toHaveLength(1));
  });

  it('keeps slash commands local, attaches pasted text and resolves a selected @ file', async () => {
    const socket = await startApp();
    socket.receive({ type: 'event', event: { ...eventBase, seq: 1, kind: 'task.state_changed',
      payload: { prevState: 'WORKING', nextState: 'READY_FOR_REVIEW', reason: 'finished' } } });
    socket.receive({ type: 'sync.complete', latest_seq: 1 });
    const composer = document.querySelector('textarea')!;
    const type = (text: string) => {
      composer.value = text;
      composer.dispatchEvent(new Event('input', { bubbles: true }));
    };
    const send = () => composer.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, key: 'Enter', ctrlKey: true }));
    await vi.waitFor(() => expect(document.body.textContent).toContain('待审查'));
    type('/help');
    send();
    await vi.waitFor(() => expect(document.body.textContent).toContain('本地命令：/diff'));
    expect(fetchMock.mock.calls.some(([path]) => path.endsWith('/prompt'))).toBe(false);
    type('审查 @src');
    await vi.waitFor(() => button('src/index.ts')).then((element) => element.click());
    const paste = new Event('paste', { bubbles: true, cancelable: true });
    Object.defineProperty(paste, 'clipboardData', { value: { files: [new File(['data'], 'notes.txt', { type: 'text/plain' })] } });
    composer.dispatchEvent(paste);
    await vi.waitFor(() => expect(document.body.textContent).toContain('notes.txt ×'));
    send();
    const posted = fetchMock.mock.calls.find(([path]) => path.endsWith('/prompt'));
    expect(JSON.parse(String(posted?.[1]?.body))).toEqual({ prompt: '审查', references: ['src/index.ts'],
      attachments: [{ name: 'notes.txt', mimeType: 'text/plain', data: 'ZGF0YQ==' }] });
  });
  it('reacquires production bootstrap on daemon token rotation without a browser reload', async () => {
    const socket = await startApp();
    socket.receive({ type: 'events', events: replay });
    socket.receive({ type: 'sync.complete', latest_seq: 3 });
    fetchMock.mockImplementationOnce(async () => new Response(null, { status: 401 }));
    fetchMock.mockImplementationOnce(async () => new Response('<meta name="vela-bootstrap" content="rotated-nonce">'));
    fetchMock.mockImplementationOnce(async () => Response.json({ token: 'rotated-token' }));
    vi.useFakeTimers();
    socket.onclose?.();
    await vi.advanceTimersByTimeAsync(500);
    const replacement = SocketStub.connections.at(-1);
    expect(replacement).not.toBe(socket);
    expect(replacement?.protocols).toEqual(['vela', 'token.rotated-token']);
    expect(new URL(replacement!.url).searchParams.get('after_seq')).toBe('3');
    expect(fetchMock).toHaveBeenCalledWith('/api/v1/bootstrap', expect.objectContaining({ body: '{"nonce":"rotated-nonce"}' }));
    expect(JSON.stringify({ ...localStorage })).not.toContain('rotated-token');
  });

  it('replays transcript and task state from zero on reload, then reconnects from the in-memory cursor', async () => {
    localStorage.setItem('vela:last_seq', '99');
    const socket = await startApp();
    expect(new URL(socket.url).searchParams.get('after_seq')).toBe('0');
    expect(socket.protocols).toEqual(['vela', 'token.test-token']);
    expect(fetchMock).toHaveBeenCalledWith('/api/v1/bootstrap', expect.objectContaining({
      method: 'POST', body: JSON.stringify({ nonce: 'test-nonce' }),
    }));
    expect(fetchMock).toHaveBeenCalledWith('/api/v1/repos', expect.objectContaining({
      headers: { 'X-Vela-Token': 'test-token' },
    }));
    expect(JSON.stringify({ ...localStorage })).not.toContain('test-token');
    socket.receive({ type: 'events', events: replay });
    socket.receive({ type: 'sync.complete', latest_seq: 3 });
    await vi.waitFor(() => {
      expect(document.body.textContent).toContain('Recovered transcript');
      expect(document.body.textContent).toContain('需要你的批准');
      expect(document.body.textContent).toContain('待你处理');
    });
    expect(localStorage.getItem('vela:last_seq')).toBe('99');

    vi.useFakeTimers();
    socket.onclose?.();
    await vi.advanceTimersByTimeAsync(500);
    const reconnect = SocketStub.connections[1];
    expect(reconnect?.url).toBe('ws://127.0.0.1:47810/ws?after_seq=3');
    reconnect?.receive({ type: 'events', events: [replay[0]] });
    await vi.advanceTimersByTimeAsync(0);
    expect(document.body.textContent?.match(/Recovered transcript/g)).toHaveLength(1);
  });

  it.each([
    ['允许一次', 'allow_once'],
    ['拒绝', 'deny'],
  ] as const)('submits %s and retains the rule and reason after the server verdict', async (label, decision) => {
    const socket = await startApp();
    socket.receive({ type: 'events', events: replay });
    await vi.waitFor(() => button(label)).then((action) => action.click());
    expect(fetchMock).toHaveBeenCalledWith('/api/v1/permissions/perm-1/decide', expect.objectContaining({
      method: 'POST', body: JSON.stringify({ decision }),
    }));
    expect(document.body.textContent).toContain('需要你的批准');
    socket.receive({ type: 'event', event: {
      ...eventBase, seq: 4, kind: 'permission.decision', payload: { reqId: 'perm-1', decision, decidedBy: 'user' },
    } });
    socket.receive({ type: 'event', event: {
      ...eventBase, seq: 5, kind: 'task.state_changed', payload: { prevState: 'NEEDS_YOU', nextState: 'WORKING', reason: 'permission resolved' },
    } });
    await vi.waitFor(() => {
      expect(document.body.textContent).not.toContain('需要你的批准');
      expect(document.body.textContent).not.toContain('待你处理');
      expect(document.body.textContent).toContain(`审批结果：${decision}`);
      expect(document.body.textContent).toContain('Execution rule');
      expect(document.body.textContent).toContain('Confirmation required');
    });
  });

  it('does not expose approval actions for policy Deny and displays its reason on replay', async () => {
    const socket = await startApp();
    const request = {
      ...replay[1], payload: { ...replay[1].payload, riskLevel: 'L3', options: ['deny'] },
    } satisfies TypedNormalizedEvent;
    socket.receive({ type: 'event', event: request });
    await vi.waitFor(() => expect(document.body.textContent).toContain('规则禁止此操作'));
    expect(document.body.textContent).not.toContain('允许一次');
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter' }));
    expect(fetchMock.mock.calls.some(([path]) => path.includes('/permissions/'))).toBe(false);
    socket.receive({ type: 'event', event: {
      ...eventBase, seq: 3, kind: 'permission.decision', payload: { reqId: 'perm-1', decision: 'deny', decidedBy: 'policy' },
    } });
    await vi.waitFor(() => {
      expect(document.body.textContent).toContain('审批结果：deny · policy');
      expect(document.body.textContent).toContain('Execution rule · Confirmation required');
    });
  });

  it('renders the REST Diff and routes the existing layout shortcuts through the application', async () => {
    await startApp();
    await vi.waitFor(() => expect(document.body.textContent).toContain('+new text'));
    const notes = [...document.querySelectorAll('button')].find((item) => item.textContent?.includes('notes.txt'));
    expect(notes).toBeDefined();
    notes?.click();
    await vi.waitFor(() => expect(document.body.textContent).toContain('+new note'));

    const shortcut = (key: string) => window.dispatchEvent(new KeyboardEvent('keydown', { key, ctrlKey: true, cancelable: true }));
    expect(shortcut('B')).toBe(false);
    await vi.waitFor(() => expect(document.querySelector('[title="展开侧栏 (Ctrl+B)"]')).not.toBeNull());
    document.querySelector<HTMLButtonElement>('[title="展开侧栏 (Ctrl+B)"]')?.click();
    await vi.waitFor(() => expect(document.querySelector('[title="收起侧栏 (Ctrl+B)"]')).not.toBeNull());
    expect(shortcut('\\')).toBe(false);
    await vi.waitFor(() => expect(document.body.textContent).not.toContain('notes.txt'));
    expect(localStorage.getItem('vela:review-open')).toBe('false');
    expect(shortcut('\\')).toBe(false);
    await vi.waitFor(() => expect(document.body.textContent).toContain('notes.txt'));
  });

  it('shows a retryable state when the daemon rejects the bootstrap exchange', async () => {
    fetchMock.mockImplementationOnce(async () => Response.json(
      { error: { message: 'Bootstrap code is invalid' } }, { status: 410 },
    ));
    const { app } = await import('./main');
    unmount = () => app.unmount();
    await vi.waitFor(() => expect(document.body.textContent).toContain('获取本地授权失败：HTTP 410'));
    expect(document.body.textContent).toContain('无法获取本地授权');
    expect(SocketStub.connections).toHaveLength(0);
    button('重试').click();
    const socket = await vi.waitFor(() => {
      const current = SocketStub.connections.at(-1);
      if (!current) throw new Error('Retry did not open the event socket');
      return current;
    });
    expect(socket.protocols).toEqual(['vela', 'token.test-token']);
    expect(fetchMock).toHaveBeenCalledWith('/api/v1/bootstrap', expect.objectContaining({ body: '{"nonce":"fresh-nonce"}' }));
  });
});
