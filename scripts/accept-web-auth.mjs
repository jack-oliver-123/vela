#!/usr/bin/env node
/**
 * End-to-end acceptance for the daemon-served web app.
 *
 *   pnpm --filter @vela/web build
 *   node scripts/accept-web-auth.mjs
 *
 * Starts a throwaway velad (temporary HOME, database and port), loads `/` like
 * a browser, exchanges the single-use bootstrap nonce for a token, then proves
 * REST and WebSocket authentication and the SPA fallback.
 */
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const webDist = join(root, 'apps', 'web', 'dist');
const port = 47900 + Math.floor(Math.random() * 90);
const origin = `http://127.0.0.1:${port}`;
const base = origin;

if (!existsSync(join(webDist, 'index.html'))) {
  console.error('Missing apps/web/dist/index.html. Run: pnpm --filter @vela/web build');
  process.exit(1);
}

const home = await mkdtemp(join(tmpdir(), 'vela-accept-'));
const dbPath = join(home, 'vela.db');
let child;
let stderrText = '';
const results = [];

function check(name, ok, detail = '') {
  results.push({ name, ok, detail });
  console.log(`${ok ? 'PASS' : 'FAIL'} ${name}${detail ? ` — ${detail}` : ''}`);
}

async function waitForLock(timeoutMs = 15000) {
  const lockPath = join(home, '.vela', 'velad.lock.json');
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (child?.exitCode !== null) throw new Error(`velad exited with code ${child.exitCode}`);
    try {
      const lock = JSON.parse(await readFile(lockPath, 'utf8'));
      if (lock.port === port && lock.token) return lock;
    } catch {
      // Lock not written yet.
    }
    await new Promise((done) => setTimeout(done, 100));
  }
  throw new Error('velad did not publish its lock file');
}

async function waitForHttp(path, timeoutMs = 15000) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    try {
      return await fetch(`${base}${path}`);
    } catch (error) {
      if (Date.now() >= deadline) throw error;
      await new Promise((done) => setTimeout(done, 100));
    }
  }
}

function wsHandshake(token) {
  const protocols = token ? ['vela', `token.${token}`] : ['vela'];
  return new Promise((resolvePromise, reject) => {
    const socket = new WebSocket(`${origin.replace('http', 'ws')}/ws?after_seq=0`, protocols);
    const timer = setTimeout(() => {
      socket.close();
      reject(new Error('WebSocket handshake timed out'));
    }, 8000);
    socket.onmessage = (event) => {
      const message = JSON.parse(event.data);
      if (message.type === 'sync.complete') {
        clearTimeout(timer);
        socket.close();
        resolvePromise(message);
      }
    };
    socket.onerror = () => {
      clearTimeout(timer);
      reject(new Error('WebSocket handshake failed'));
    };
  });
}

try {
  child = spawn(
    process.execPath,
    ['--import', 'tsx', join(root, 'packages', 'velad', 'src', 'main.ts')],
    {
      cwd: root,
      env: {
        ...process.env,
      PATH: process.env.PATH ?? process.env.Path ?? process.env.PATHEXT ?? '',
      PATHEXT: process.env.PATHEXT ?? '',
        VELA_PORT: String(port),
        VELA_WEB_DIR: webDist,
        VELA_DB_PATH: dbPath,
      USERPROFILE: home,
      HOME: home,
      },
      stdio: ['ignore', 'pipe', 'pipe'],
      windowsHide: true,
    },
  );
  child.stderr.on('data', (chunk) => {
    stderrText = `${stderrText}${chunk}`.slice(-4000);
  });

  const lock = await waitForLock();
  const unauthorized = await waitForHttp('/api/v1/health');
  check('REST without token is rejected', unauthorized.status === 401, `HTTP ${unauthorized.status}`);

  const page = await waitForHttp('/');
  const html = await page.text();
  check('GET / serves the production page', page.status === 200
    && (page.headers.get('content-type') ?? '').includes('text/html'), `HTTP ${page.status}`);
  const nonce = html.match(/<meta name="vela-bootstrap" content="([^"]+)"/)?.[1];
  check('page carries a bootstrap nonce', typeof nonce === 'string' && nonce.length >= 32);
  check('page never carries the daemon token', !html.includes(lock.token));

  const bootstrap = await fetch(`${base}/api/v1/bootstrap`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Origin: origin },
    body: JSON.stringify({ nonce }),
  });
  const issued = await bootstrap.json().catch(() => ({}));
  check('bootstrap exchanges the nonce for a token', bootstrap.status === 200
    && issued.token === lock.token);
  check('bootstrap response is not cacheable', bootstrap.headers.get('cache-control') === 'no-store');

  const replay = await fetch(`${base}/api/v1/bootstrap`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Origin: origin },
    body: JSON.stringify({ nonce }),
  });
  check('bootstrap nonce is single use', replay.status === 401, `HTTP ${replay.status}`);

  if (issued.token) {
    const repos = await fetch(`${base}/api/v1/repos`, {
      headers: { 'X-Vela-Token': issued.token },
    });
    check('authenticated REST returns 200', repos.status === 200, `HTTP ${repos.status}`);
  } else {
    check('authenticated REST returns 200', false, 'bootstrap did not return a token');
  }

  const deep = await fetch(`${base}/tasks/route-that-does-not-exist`);
  check('SPA deep route falls back to index.html', deep.status === 200
    && (await deep.text()).includes('id="app"'), `HTTP ${deep.status}`);

  const sync = await wsHandshake(issued.token);
  check('authenticated WebSocket reaches sync.complete', sync.type === 'sync.complete');

  const unauthenticatedWs = await wsHandshake('').then(() => false, () => true);
  check('WebSocket without token is rejected', unauthenticatedWs);

  const refresh = await fetch(`${base}/`);
  const refreshed = await refresh.text();
  const secondNonce = refreshed.match(/<meta name="vela-bootstrap" content="([^"]+)"/)?.[1];
  check('reload issues a fresh bootstrap nonce', typeof secondNonce === 'string'
    && secondNonce !== nonce);
} catch (error) {
  check('acceptance run completed', false, error.message);
  if (stderrText) console.error(stderrText);
} finally {
  if (child) {
    child.kill();
    try {
      process.kill(child.pid ?? 0, 'SIGKILL');
    } catch {
      // Process already dead.
    }
  }
  await new Promise((done) => setTimeout(done, 300));
  const resolvedHome = resolve(home);
  if (resolvedHome.startsWith(resolve(tmpdir()))) {
    await rm(resolvedHome, { recursive: true, force: true });
  }
}

const failed = results.filter((result) => !result.ok);
console.log(`\n${results.length - failed.length}/${results.length} checks passed`);
process.exit(failed.length === 0 ? 0 : 1);
