import { timingSafeEqual } from 'node:crypto';
import { createReadStream } from 'node:fs';
import websocket from '@fastify/websocket';
import Fastify, { type FastifyRequest } from 'fastify';
import {
  isPermissionChoice,
  PROTOCOL_VERSION,
  VELA_VERSION,
  type JsonValue,
  type PromptAttachment,
  type TypedNormalizedEvent,
  type WebSocketServerMessage,
} from '@vela/protocol';
import type { VelaRuntime } from './runtime.js';
import { WebAssets } from './web-assets.js';

export const VELAD_VERSION = VELA_VERSION;
export const VELAD_DEFAULT_PORT = 47810;

export interface ServerOptions {
  /** Built web bundle to serve; omitted keeps the daemon API-only. */
  webDir?: string;
}

class HttpError extends Error {
  constructor(readonly statusCode: number, readonly code: string, message: string) {
    super(message);
  }
}

function badRequest(message: string): never {
  throw new HttpError(400, 'INVALID_REQUEST', message);
}

function body(request: FastifyRequest): Record<string, unknown> {
  if (typeof request.body !== 'object' || !request.body || Array.isArray(request.body)) {
    badRequest('Expected a JSON object');
  }
  return request.body as Record<string, unknown>;
}

function text(value: unknown, key: string): string {
  if (typeof value !== 'string' || !value.trim()) badRequest(`${key} is required`);
  return value;
}

function optionalText(value: unknown, key: string): string | undefined {
  return value === undefined ? undefined : text(value, key);
}

function allowedOrigin(origin: string): boolean {
  return /^(?:tauri:\/\/localhost|http:\/\/(?:localhost|127\.0\.0\.1)(?::\d{1,5})?)$/.test(origin);
}

/** Browser bootstrap is only for pages served over loopback HTTP. */
function loopbackOrigin(origin: string): boolean {
  return /^http:\/\/(?:localhost|127\.0\.0\.1)(?::\d{1,5})?$/.test(origin);
}

export function createServer(
  runtime: VelaRuntime,
  token: string,
  startedAt = Date.now(),
  onShutdown?: () => void,
  options: ServerOptions = {},
) {
  const web = options.webDir ? new WebAssets(options.webDir) : null;
  const pathnameOf = (url: string): string => {
    try {
      return new URL(url, 'http://127.0.0.1').pathname;
    } catch {
      return '/';
    }
  };
  const app = Fastify({ bodyLimit: 2 * 1024 * 1024 });
  app.register(websocket, {
    options: { maxPayload: 4096, handleProtocols: (protocols: Set<string>) => protocols.has('vela') ? 'vela' : false },
  });
  const errorStatus = (error: Error): number => {
    const status = (error as { statusCode?: unknown }).statusCode;
    if (typeof status === 'number' && Number.isInteger(status) && status >= 400 && status <= 599) {
      return status;
    }
    return 500;
  };
  app.setErrorHandler((error: Error, request, reply) => {
    const status = errorStatus(error);
    if (status >= 500) request.log.error(error);
    reply.code(status).send({ error: {
      code: error instanceof HttpError ? error.code : status === 409 ? 'CONFLICT' : status === 500 ? 'INTERNAL_ERROR' : 'INVALID_REQUEST',
      message: error.message,
    } });
  });

  app.addHook('onRequest', async (request, reply) => {
    const origin = request.headers.origin;
    if (origin && !allowedOrigin(origin)) {
      throw new HttpError(403, 'ORIGIN_DENIED', 'Origin is not allowed');
    }
    const pathname = pathnameOf(request.url);
    const isBootstrap = web !== null && request.method === 'POST' && pathname === '/api/v1/bootstrap';
    const isStatic = web !== null
      && (request.method === 'GET' || request.method === 'HEAD')
      && !request.headers.upgrade
      && pathname !== '/ws'
      && pathname !== '/api'
      && !pathname.startsWith('/api/');
    if (isStatic) return;
    if (origin) {
      reply.header('Access-Control-Allow-Origin', origin).header('Vary', 'Origin');
      if (request.method === 'OPTIONS') {
        return reply.header('Access-Control-Allow-Headers', 'Content-Type, X-Vela-Token')
          .header('Access-Control-Allow-Methods', 'GET, POST, DELETE, OPTIONS').code(204).send();
      }
    }
    if (isBootstrap) return;
    const wsToken = request.routeOptions.url === '/ws' && request.headers.upgrade?.toLowerCase() === 'websocket'
      ? request.headers['sec-websocket-protocol']?.split(',').map((part) => part.trim())
        .find((part) => part.startsWith('token.'))?.slice(6)
      : undefined;
    const supplied = wsToken ?? request.headers['x-vela-token'];
    if (typeof supplied !== 'string' || Buffer.byteLength(supplied) !== Buffer.byteLength(token)
      || !timingSafeEqual(Buffer.from(supplied), Buffer.from(token))) {
      throw new HttpError(401, 'TOKEN_REQUIRED', 'A valid Vela token is required');
    }
  });

  app.get('/api/v1/health', () => ({
    ok: true,
    version: VELAD_VERSION,
    protocolVersion: PROTOCOL_VERSION,
    pid: process.pid,
    port: app.server.address() && (app.server.address() as { port?: number }).port,
    startedAt,
    eventSeq: runtime.db.latestSeq(),
  }));
  if (web) {
    app.post('/api/v1/bootstrap', (request, reply) => {
      const origin = request.headers.origin;
      // Only a page served by this daemon can read its per-response code; still
      // require a loopback Origin so a foreign page cannot even try to replay.
      if (!origin || !loopbackOrigin(origin)) {
        throw new HttpError(403, 'ORIGIN_DENIED', 'Bootstrap requires a loopback Origin');
      }
      const site = request.headers['sec-fetch-site'];
      if (site !== undefined && site !== 'same-origin') {
        throw new HttpError(403, 'ORIGIN_DENIED', 'Bootstrap requires a same-origin request');
      }
      if (!web.nonces.consume(body(request).nonce)) {
        throw new HttpError(401, 'BOOTSTRAP_INVALID', 'Bootstrap code is invalid, expired, or already used');
      }
      return reply.header('Cache-Control', 'no-store').send({ token });
    });
  }
  app.get('/api/v1/repos', () => runtime.db.listRepositories());
  app.get('/api/v1/agent', () => runtime.inspectAgent());
  app.post('/api/v1/repos', (request) => {
    const input = body(request);
    return runtime.registerRepository({
      path: text(input.path, 'path'),
      name: optionalText(input.name, 'name'),
      defaultBaseRef: optionalText(input.defaultBaseRef, 'defaultBaseRef'),
    });
  });
  type IdParams = { Params: { id: string } };
  app.get<IdParams>('/api/v1/repos/:id/config', (request) => runtime.previewRepository(request.params.id));
  app.post<IdParams>('/api/v1/repos/:id/trust', (request) =>
    runtime.trustRepository(request.params.id, text(body(request).configHash, 'configHash')));
  app.get<IdParams>('/api/v1/repos/:id/worktrees', (request) => runtime.listWorktrees(request.params.id));
  app.get('/api/v1/tasks', () => runtime.db.listTasks());
  app.post('/api/v1/tasks', async (request, reply) => {
    const input = body(request);
    const { execMode, sandboxTier } = input;
    if (execMode !== undefined && execMode !== 'local' && execMode !== 'worktree') badRequest('Invalid execMode');
    if (sandboxTier !== undefined && sandboxTier !== 'readOnly' && sandboxTier !== 'workspaceWrite'
      && sandboxTier !== 'externalSandbox') badRequest('Invalid sandboxTier');
    const task = await runtime.createTask({
      repoId: text(input.repoId, 'repoId'),
      title: text(input.title, 'title'),
      baseRef: optionalText(input.baseRef, 'baseRef'),
      existingWorktreePath: optionalText(input.existingWorktreePath, 'existingWorktreePath'),
      execMode,
      sandboxTier,
    });
    return reply.code(201).send(task);
  });
  app.get<IdParams & { Querystring: { q?: string } }>('/api/v1/tasks/:id/files', (request) => {
    const query = request.query.q ?? '';
    if (typeof query !== 'string' || query.length > 300) badRequest('Invalid file query');
    return runtime.findWorkspaceFiles(request.params.id, query);
  });
  app.post<IdParams>('/api/v1/tasks/:id/prompt', (request) => {
    const input = body(request);
    const prompt = typeof input.prompt === 'string' ? input.prompt.trim() : text(input.prompt, 'prompt');
    const references = input.references ?? [];
    if (!Array.isArray(references) || references.length > 6 || references.some((path) => typeof path !== 'string' || !path.trim() || path.length > 1024)) {
      badRequest('Expected at most 6 workspace references');
    }
    const attachments = input.attachments ?? [];
    if (!Array.isArray(attachments) || attachments.length > 3) badRequest('Expected at most 3 attachments');
    for (const attachment of attachments) {
      if (!attachment || typeof attachment.name !== 'string' || !attachment.name.trim() || attachment.name.length > 180
        || typeof attachment.mimeType !== 'string' || !/^(?:text\/[a-z0-9.+-]+|application\/json|image\/(?:png|jpeg|webp|gif))$/.test(attachment.mimeType)
        || typeof attachment.data !== 'string' || !/^[a-zA-Z0-9+/]*={0,2}$/.test(attachment.data)
        || attachment.data.length % 4 !== 0 || Buffer.byteLength(attachment.data, 'base64') > 512 * 1024) {
        badRequest('Invalid attachment or attachment exceeds 512 KiB');
      }
    }
    if (!prompt && !references.length && !attachments.length) badRequest('Prompt is empty');
    return runtime.prompt(request.params.id, { prompt, references, attachments: attachments as PromptAttachment[] });
  });
  app.post<IdParams>('/api/v1/tasks/:id/cancel', (request) => runtime.cancel(request.params.id));
  app.post<IdParams>('/api/v1/tasks/:id/read', (request) => runtime.markTaskRead(request.params.id));
  app.delete<IdParams>('/api/v1/tasks/:id', async (request, reply) => {
    await runtime.deleteTask(request.params.id);
    return reply.code(204).send();
  });
  app.get<IdParams & { Querystring: { metadata?: string; path?: string } }>('/api/v1/tasks/:id/diff', (request) => {
    const { metadata, path } = request.query;
    return runtime.getDiff(request.params.id, {
      metadata: metadata === 'true', path: path === undefined ? undefined : text(path, 'path'),
    });
  });
  app.get<{
    Params: { id: string };
    Querystring: { after_seq?: string; limit?: string };
  }>('/api/v1/tasks/:id/events', (request) => {
    const afterSeq = Number(request.query.after_seq ?? 0);
    const limit = Number(request.query.limit ?? 200);
    if (!Number.isSafeInteger(afterSeq) || afterSeq < 0) badRequest('Invalid after_seq');
    if (!Number.isSafeInteger(limit) || limit < 1 || limit > 200) badRequest('Invalid limit');
    return runtime.db.listEvents({
      afterSeq,
      taskId: request.params.id,
      limit,
    });
  });
  app.get<IdParams>('/api/v1/tasks/:id/checkpoints', (request) => runtime.listCheckpoints(request.params.id));
  app.post<IdParams>('/api/v1/tasks/:id/rollback', (request) =>
    runtime.rollback(request.params.id, text(body(request).checkpointId, 'checkpointId')));
  app.post<IdParams>('/api/v1/tasks/:id/verify', (request) => {
    const { tier } = body(request);
    if (tier !== 'fast' && tier !== 'full') badRequest('Invalid verification tier');
    return runtime.verify(request.params.id, { tier });
  });
  app.post<IdParams>('/api/v1/tasks/:id/git/commit', async (request) => ({
    commit: await runtime.commit(request.params.id, { message: optionalText(body(request).message, 'message') }),
  }));
  app.post<IdParams>('/api/v1/tasks/:id/ide', async (request, reply) => {
    const { ide } = body(request);
    if (ide !== 'idea' && ide !== 'code') badRequest('Invalid IDE');
    await runtime.openInIde(request.params.id, ide);
    return reply.code(204).send();
  });
  type RequestParams = { Params: { reqId: string } };
  app.post<RequestParams>('/api/v1/permissions/:reqId/decide', (request, reply) => {
    const input = body(request);
    if (!isPermissionChoice(input.decision)) badRequest('Invalid permission decision');
    runtime.decidePermission(request.params.reqId, input.decision, optionalText(input.note, 'note'));
    return reply.code(204).send();
  });
  app.post<RequestParams>('/api/v1/elicitations/:reqId/respond', (request, reply) => {
    const input = body(request);
    if (input.answers === undefined) badRequest('answers is required');
    runtime.respondElicitation(request.params.reqId, input.answers as JsonValue);
    return reply.code(204).send();
  });
  app.post('/api/v1/system/shutdown', async (_request, reply) => {
    await reply.code(204).send();
    setImmediate(() => {
      void app.close().finally(() => onShutdown?.());
    });
  });
  // Register after the websocket plugin has installed its route hook.
  app.register(async (wsApp) => {
    wsApp.get<{ Querystring: { after_seq?: string; task_id?: string } }>('/ws', {
      websocket: true,
      preValidation: async (request) => {
        const cursor = request.query.after_seq;
        if (cursor !== undefined && (typeof cursor !== 'string' || !/^\d+$/.test(cursor)
          || !Number.isSafeInteger(Number(cursor)))) badRequest('Invalid after_seq');
      },
    }, (socket, request) => {
      let cursor = Number(request.query.after_seq ?? 0);
      let missedPongs = 0;
      let lastPing = 0;
      const taskId = request.query.task_id;
      const highWater = runtime.db.latestSeq();
      let syncing = true;
      const queued: TypedNormalizedEvent[] = [];
      const send = (message: WebSocketServerMessage) => {
        if (socket.readyState === socket.OPEN) socket.send(JSON.stringify(message));
      };
      const unsubscribe = runtime.onEvent((event) => {
        if (event.seq > cursor && (!taskId || taskId === event.taskId)) {
          if (syncing) {
            if (queued.length >= 2000) return socket.terminate();
            queued.push(event);
          } else {
            cursor = event.seq;
            send({ type: 'event', event });
          }
        }
      });
      const heartbeat = setInterval(() => {
        if (missedPongs >= 2) return socket.terminate();
        missedPongs += 1;
        lastPing = Date.now();
        send({ type: 'ping', ts: lastPing });
      }, 15_000);
      socket.on('close', () => {
        unsubscribe();
        clearInterval(heartbeat);
      });
      socket.on('error', () => socket.terminate());
      socket.on('message', (raw: { toString(): string }) => {
        try {
          const message = JSON.parse(raw.toString());
          if (message?.type === 'pong' && message.ts === lastPing) missedPongs = 0;
        } catch {
          socket.close(1003, 'Expected JSON');
        }
      });
      const replay = () => {
        if (socket.readyState !== socket.OPEN) return;
        const events = runtime.db.listEvents({ afterSeq: cursor, taskId }).filter((event) => event.seq <= highWater);
        const last = events.at(-1);
        if (last) {
          cursor = last.seq;
          socket.send(JSON.stringify({ type: 'events', events }), (error?: Error) => {
            if (error) socket.terminate();
            else setImmediate(replay);
          });
          return;
        }
        cursor = Math.max(cursor, highWater);
        send({ type: 'sync.complete', latest_seq: highWater });
        for (const event of queued.splice(0)) {
          cursor = event.seq;
          send({ type: 'event', event });
        }
        syncing = false;
      };
      replay();
    });
  });
  app.setNotFoundHandler((request, reply) => {
    const pathname = pathnameOf(request.url);
    const sendIndex = () => reply.header('Cache-Control', 'no-store')
      .header('X-Content-Type-Options', 'nosniff')
      .header('X-Frame-Options', 'DENY')
      .type('text/html; charset=utf-8')
      .send(web!.index());
    if (web && (request.method === 'GET' || request.method === 'HEAD')
      && !request.headers.upgrade
      && pathname !== '/api' && !pathname.startsWith('/api/') && pathname !== '/ws') {
      const file = web.file(pathname);
      if (file && file.path === web.indexPath) return sendIndex();
      if (file) {
        const cache = pathname.startsWith('/assets/')
          ? 'public, max-age=31536000, immutable'
          : 'no-cache';
        return reply.header('Cache-Control', cache)
          .header('X-Content-Type-Options', 'nosniff')
          .type(file.mime)
          .send(createReadStream(file.path));
      }
      if (web.isClientRoute(pathname)) return sendIndex();
    }
    return reply.code(404).send({ error: { code: 'NOT_FOUND', message: 'Not found' } });
  });
  app.addHook('preClose', async () => runtime.prepareShutdown());
  app.addHook('onClose', async () => runtime.close());
  return app;
}
