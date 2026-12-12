import { expect, it } from 'vitest';
import { VelaRuntime } from './runtime.js';
import { createServer } from './server.js';

type Frame = { type: string; latest_seq?: number };

it('authenticates a real WebSocket upgrade and validates its replay cursor', async () => {
  const app = createServer(new VelaRuntime({ databasePath: ':memory:' }), 'ws-test-token');
  const base = await app.listen({ host: '127.0.0.1', port: 0 });
  const open = (query: string, protocols: string[]) => new WebSocket(
    `${base.replace('http:', 'ws:')}/ws${query}`, protocols,
  );
  const frame = (socket: WebSocket) => new Promise<Frame>((resolve, reject) => {
    socket.addEventListener('message', (event) => resolve(JSON.parse(event.data)), { once: true });
    socket.addEventListener('error', reject, { once: true });
  }).finally(() => socket.close());
  try {
    const protocols = ['vela', 'token.ws-test-token'];
    const socket = open('?after_seq=0', protocols);
    await expect(frame(socket)).resolves.toEqual({ type: 'sync.complete', latest_seq: 0 });
    expect(socket.protocol).toBe('vela');
    await expect(frame(open('?after_seq=-1', protocols))).rejects.toBeDefined();
    await expect(frame(open('', ['vela']))).rejects.toBeDefined();
    await expect(frame(open('', ['vela', 'token.forged']))).rejects.toBeDefined();
    await expect(app.injectWS('/ws', { headers: {
      origin: 'https://example.invalid', 'sec-websocket-protocol': protocols.join(', '),
    } })).rejects.toThrow('403');
  } finally {
    await app.close();
  }
});

it('replays 200 at a time, then sends a concurrent live event after sync.complete', async () => {
  const runtime = new VelaRuntime({ databasePath: ':memory:' });
  runtime.db.createRepository({ id: 'repo', name: 'repo', rootPath: process.cwd(), defaultBaseRef: 'HEAD' });
  runtime.db.createTask({ id: 'task', repoId: 'repo', mode: 'agents', execMode: 'local', sandboxTier: 'readOnly',
    engineId: 'mock', title: 'replay', baseRef: 'HEAD', slot: 0, ports: {}, state: 'WORKING' });
  runtime.db.createSession({ id: 'session', taskId: 'task', engineId: 'mock' });
  const append = () => runtime.appendEvent('task', 'session', 'message.delta', { role: 'agent', chunk: '中文', turnId: 'test' });
  for (let index = 0; index < 425; index++) append();
  const app = createServer(runtime, 'test-token');
  const base = await app.listen({ host: '127.0.0.1', port: 0 });
  const socket = new WebSocket(`${base.replace('http:', 'ws:')}/ws?after_seq=0`, ['vela', 'token.test-token']);
  const frames: Array<{ type: string; latest_seq?: number; events?: Array<{ seq: number }>; event?: { seq: number } }> = [];
  try {
    await new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('Replay timed out')), 5_000);
      socket.addEventListener('error', () => { clearTimeout(timer); reject(new Error('WebSocket error')); });
      socket.addEventListener('message', ({ data }) => {
        const frame = JSON.parse(data) as typeof frames[number];
        frames.push(frame);
        if (frames.length === 1) append();
        if (frame.type === 'event') { clearTimeout(timer); resolve(); }
      });
    });
    expect(frames.map((frame) => frame.type)).toEqual(['events', 'events', 'events', 'sync.complete', 'event']);
    expect(frames.slice(0, 3).map((frame) => frame.events?.length)).toEqual([200, 200, 25]);
    expect(frames[3]?.latest_seq).toBe(425);
    expect(frames.flatMap((frame) => (frame.events ?? (frame.event ? [frame.event] : [])).map(({ seq }) => seq)))
      .toEqual(Array.from({ length: 426 }, (_, index) => index + 1));
  } finally {
    socket.close();
    await app.close();
  }
}, 10_000);
