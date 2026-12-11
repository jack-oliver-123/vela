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
