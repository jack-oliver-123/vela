import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, it } from 'vitest';
import { VelaRuntime } from './runtime.js';
import { createServer } from './server.js';
import { BootstrapNonces } from './web-assets.js';

const TOKEN = 'web-test-token';
const ORIGIN = 'http://127.0.0.1:15173';

function bundle(): { root: string; parent: string } {
  const parent = mkdtempSync(join(tmpdir(), 'vela-web-parent-'));
  const root = join(parent, 'www');
  mkdirSync(join(root, 'assets'), { recursive: true });
  writeFileSync(join(root, 'index.html'), '<!doctype html><html><head><title>Vela</title></head><body><div id="app"></div></body></html>');
  writeFileSync(join(root, 'assets', 'app.js'), 'console.log("ok");');
  writeFileSync(join(parent, 'secret.txt'), 'TOP-SECRET');
  return { root, parent };
}

function nonceFrom(html: string): string {
  const match = /<meta name="vela-bootstrap" content="([^"]+)">/.exec(html);
  if (!match?.[1]) throw new Error('index did not carry a bootstrap code');
  return match[1];
}

async function harness(webDir?: string) {
  const runtime = new VelaRuntime({ databasePath: ':memory:' });
  const app = createServer(runtime, TOKEN, Date.now(), undefined, webDir ? { webDir } : {});
  return { app, runtime };
}

it('exchanges a per-load, single-use code for the token and serves the SPA', async () => {
  const { root: webDir, parent } = bundle();
  const { app } = await harness(webDir);
  const bootstrap = (nonce: unknown, origin: string | null = ORIGIN) => app.inject({
    method: 'POST',
    url: '/api/v1/bootstrap',
    headers: origin ? { origin } : {},
    payload: { nonce },
  });
  try {
    const first = await app.inject({ method: 'GET', url: '/' });
    expect(first.statusCode).toBe(200);
    expect(first.headers['cache-control']).toBe('no-store');
    expect(first.headers['x-frame-options']).toBe('DENY');
    const firstNonce = nonceFrom(first.body);

    const exchange = await bootstrap(firstNonce);
    expect(exchange.statusCode).toBe(200);
    expect(exchange.headers['cache-control']).toBe('no-store');
    expect(exchange.json()).toEqual({ token: TOKEN });
    expect((await bootstrap(firstNonce)).statusCode).toBe(401);

    const explicitIndex = await app.inject({ method: 'GET', url: '/index.html' });
    expect(explicitIndex.statusCode).toBe(200);
    expect(explicitIndex.headers['cache-control']).toBe('no-store');
    expect(() => nonceFrom(explicitIndex.body)).not.toThrow();

    const reloaded = await app.inject({ method: 'GET', url: '/tasks/abc' });
    expect(reloaded.statusCode).toBe(200);
    expect(reloaded.headers['cache-control']).toBe('no-store');
    const secondNonce = nonceFrom(reloaded.body);
    expect(secondNonce).not.toBe(firstNonce);
    expect((await bootstrap(secondNonce)).statusCode).toBe(200);

    expect((await bootstrap(secondNonce, 'https://evil.example')).statusCode).toBe(403);
    expect((await bootstrap(secondNonce, null)).statusCode).toBe(403);
    expect((await bootstrap(secondNonce, 'tauri://localhost')).statusCode).toBe(403);
    expect((await bootstrap(undefined)).statusCode).toBe(401);
    const crossSite = await app.inject({
      method: 'POST',
      url: '/api/v1/bootstrap',
      headers: { origin: ORIGIN, 'sec-fetch-site': 'cross-site' },
      payload: { nonce: firstNonce },
    });
    expect(crossSite.statusCode).toBe(403);
    const crossOriginIndex = await app.inject({
      method: 'GET', url: '/', headers: { origin: 'http://127.0.0.1:59999' },
    });
    expect(crossOriginIndex.statusCode).toBe(200);
    expect(crossOriginIndex.headers['access-control-allow-origin']).toBeUndefined();

    const asset = await app.inject({ method: 'GET', url: '/assets/app.js' });
    expect(asset.statusCode).toBe(200);
    expect(asset.headers['content-type']).toContain('text/javascript');
    expect(asset.headers['cache-control']).toContain('immutable');
    expect((await app.inject({ method: 'GET', url: '/assets/missing.js' })).statusCode).toBe(404);

    expect((await app.inject({ method: 'GET', url: '/api/v1/health' })).statusCode).toBe(401);
    expect((await app.inject({
      method: 'GET', url: '/api/v1/health', headers: { 'X-Vela-Token': TOKEN },
    })).statusCode).toBe(200);
    expect((await app.inject({ method: 'GET', url: '/' , headers: { origin: 'https://evil.example' } })).statusCode).toBe(403);

    const traversal = await app.inject({ method: 'GET', url: '/%2e%2e/secret.txt' });
    expect(traversal.statusCode).toBe(404);
    expect(traversal.body).not.toContain('TOP-SECRET');
  } finally {
    await app.close();
    rmSync(parent, { recursive: true, force: true });
  }
});

it('keeps the API-only daemon unchanged when no web directory is configured', async () => {
  const { app } = await harness();
  try {
    expect((await app.inject({ method: 'GET', url: '/' })).statusCode).toBe(401);
    expect((await app.inject({
      method: 'GET', url: '/', headers: { 'X-Vela-Token': TOKEN },
    })).statusCode).toBe(404);
    expect((await app.inject({ method: 'POST', url: '/api/v1/bootstrap', payload: { nonce: 'x' } })).statusCode).toBe(401);
  } finally {
    await app.close();
  }
});

it('expires and bounds bootstrap codes', () => {
  let now = 1_000;
  const nonces = new BootstrapNonces(500, 2, () => now);
  const first = nonces.issue();
  expect(nonces.consume(first)).toBe(true);
  expect(nonces.consume(first)).toBe(false);

  const expiring = nonces.issue();
  now += 501;
  expect(nonces.consume(expiring)).toBe(false);

  const kept = nonces.issue();
  const evicted = nonces.issue();
  const newest = nonces.issue();
  expect(nonces.consume(kept)).toBe(false);
  expect(nonces.consume(evicted)).toBe(true);
  expect(nonces.consume(newest)).toBe(true);
});
