import { spawn, type ChildProcess } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createServer, type AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';
import { lockPath, processAlive, readLock, type VelaLock } from '../../velad/src/lock.js';
import { runCli } from './index.js';

const VELAD_ENTRY = fileURLToPath(new URL('../../velad/src/main.ts', import.meta.url));
const savedEnv = {
  VELA_HOME: process.env.VELA_HOME,
  VELA_DB_PATH: process.env.VELA_DB_PATH,
  VELA_AGENT_COMMAND: process.env.VELA_AGENT_COMMAND,
  VELA_AGENT_ARGS: process.env.VELA_AGENT_ARGS,
  VELA_AGENT_ENV: process.env.VELA_AGENT_ENV,
};

let tempRoot = '';

function assertIsolatedProfile(): void {
  const path = resolve(lockPath());
  if (!path.startsWith(resolve(tempRoot))) {
    throw new Error(`refusing to use a non-temporary lock path: ${path}`);
  }
}

async function freePort(): Promise<number> {
  return await new Promise((resolvePort, reject) => {
    const server = createServer();
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const port = (server.address() as AddressInfo).port;
      server.close(() => resolvePort(port));
    });
  });
}

function spawnDaemon(port: number): ChildProcess {
  return spawn(process.execPath, ['--import', 'tsx', VELAD_ENTRY], {
    cwd: dirname(dirname(VELAD_ENTRY)),
    stdio: ['ignore', 'ignore', 'pipe'],
    windowsHide: true,
    env: { ...process.env, VELA_PORT: String(port) },
  });
}

function waitForExit(
  child: ChildProcess,
  timeoutMs: number,
): Promise<{ code: number | null; stderr: string }> {
  return new Promise((resolveExit, reject) => {
    let stderr = '';
    const timer = setTimeout(
      () => reject(new Error(`daemon ${child.pid} did not exit within ${timeoutMs}ms`)),
      timeoutMs,
    );
    child.stderr?.on('data', (chunk) => {
      stderr += String(chunk);
    });
    child.once('exit', (code) => {
      clearTimeout(timer);
      resolveExit({ code, stderr });
    });
  });
}

async function deadPid(): Promise<number> {
  const child = spawn(process.execPath, ['-e', ''], { stdio: 'ignore' });
  await new Promise<void>((done) => child.once('exit', () => done()));
  return child.pid as number;
}

beforeAll(() => {
  tempRoot = mkdtempSync(join(tmpdir(), 'vela-cli-'));
  process.env.VELA_HOME = join(tempRoot, 'home');
  process.env.VELA_DB_PATH = join(tempRoot, 'vela.db');
  delete process.env.VELA_AGENT_COMMAND;
  delete process.env.VELA_AGENT_ARGS;
  delete process.env.VELA_AGENT_ENV;
});

afterEach(async () => {
  assertIsolatedProfile();
  await runCli(['stop']);
});

afterAll(async () => {
  assertIsolatedProfile();
  await runCli(['stop']);
  for (const [key, value] of Object.entries(savedEnv)) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
  rmSync(tempRoot, { recursive: true, force: true, maxRetries: 5 });
});

describe('vela CLI', () => {
  it('prints usage for the help command', async () => {
    const result = await runCli(['help']);
    expect(result.code).toBe(0);
    expect(result.stdout).toContain('vela start');
    expect(result.stdout).toContain('vela status');
  });

  it('rejects an unknown command with a non-zero code', async () => {
    const result = await runCli(['explode']);
    expect(result.code).toBe(1);
    expect(result.stderr).toContain('Unknown command: explode');
  });

  it('rejects an invalid start port before spawning a daemon', async () => {
    const result = await runCli(['start', '--port', 'not-a-port']);
    expect(result.code).toBe(1);
    expect(result.stderr).toContain('Invalid port');
  });
});

describe('vela CLI against an isolated profile', () => {
  it('starts, reports health, never prints the token, and stops cleanly', async () => {
    assertIsolatedProfile();
    const port = await freePort();

    const started = await runCli(['start', '--port', String(port)]);
    expect(started.code).toBe(0);
    expect(started.stdout).toContain('velad started');

    const lock = readLock();
    expect(lock).not.toBeNull();
    expect(lock?.port).toBe(port);
    expect(lock?.token).toMatch(/^[0-9a-f]{64}$/);
    const token = lock?.token as string;
    expect(started.stdout).not.toContain(token);
    expect(started.stderr).not.toContain(token);

    const again = await runCli(['start', '--port', String(port)]);
    expect(again.code).toBe(0);
    expect(again.stdout).toContain('already running');
    expect(`${again.stdout}${again.stderr}`).not.toContain(token);

    const status = await runCli(['status']);
    expect(status.code).toBe(0);
    const health = JSON.parse(status.stdout) as { ok: boolean; pid: number; port: number };
    expect(health.ok).toBe(true);
    expect(health.pid).toBe(lock?.pid);
    expect(health.port).toBe(port);
    expect(status.stdout).not.toContain(token);
    expect(status.stderr).not.toContain(token);

    const stopped = await runCli(['stop']);
    expect(stopped.code).toBe(0);
    expect(stopped.stdout).toContain('velad stopped');
    expect(existsSync(lockPath())).toBe(false);
    expect(processAlive(lock?.pid as number)).toBe(false);

    const afterStop = await runCli(['status']);
    expect(afterStop.code).toBe(1);
    expect(afterStop.stdout).toContain('not running');
  }, 40_000);

  it('reports not running in a profile that has no lock', async () => {
    assertIsolatedProfile();
    const status = await runCli(['status']);
    expect(status.code).toBe(1);
    expect(status.stdout).toContain('not running');

    const stopped = await runCli(['stop']);
    expect(stopped.code).toBe(0);
    expect(stopped.stdout).toContain('not running');
  }, 15_000);

  it('clears a stale lock whose daemon process is gone', async () => {
    assertIsolatedProfile();
    mkdirSync(dirname(lockPath()), { recursive: true });
    const stale: VelaLock = {
      pid: await deadPid(),
      port: 1,
      token: '0'.repeat(64),
      startedAt: Date.now() - 60_000,
      version: '0.1.1001',
    };
    writeFileSync(lockPath(), JSON.stringify(stale), 'utf8');
    expect(processAlive(stale.pid)).toBe(false);

    const stopped = await runCli(['stop']);
    expect(stopped.code).toBe(0);
    expect(stopped.stdout).toContain('velad stopped');
    expect(existsSync(lockPath())).toBe(false);
  }, 15_000);

  it('recovers from a malformed lock file left in the profile', async () => {
    assertIsolatedProfile();
    const port = await freePort();
    mkdirSync(dirname(lockPath()), { recursive: true });
    writeFileSync(lockPath(), '{"pid":', 'utf8');

    const started = await runCli(['start', '--port', String(port)]);
    expect(started.code).toBe(0);
    const lock = readLock();
    expect(lock?.port).toBe(port);
    expect(lock?.token).toMatch(/^[0-9a-f]{64}$/);

    const stopped = await runCli(['stop']);
    expect(stopped.code).toBe(0);
    expect(existsSync(lockPath())).toBe(false);
  }, 30_000);

  it('lets exactly one of two concurrent daemons acquire a stale lock', async () => {
    assertIsolatedProfile();
    const port = await freePort();
    mkdirSync(dirname(lockPath()), { recursive: true });
    writeFileSync(
      lockPath(),
      JSON.stringify({
        pid: await deadPid(),
        port,
        token: '0'.repeat(64),
        startedAt: Date.now() - 60_000,
        version: '0.1.1001',
      } satisfies VelaLock),
      'utf8',
    );

    const daemons = [spawnDaemon(port), spawnDaemon(port)];
    const exits = daemons.map((child) => waitForExit(child, 30_000));
    const loser = await Promise.race([
      exits[0]!.then((result) => ({ index: 0, ...result })),
      exits[1]!.then((result) => ({ index: 1, ...result })),
    ]);
    const winnerIndex = loser.index === 0 ? 1 : 0;
    const winner = daemons[winnerIndex] as ChildProcess;

    expect(loser.code).toBe(1);
    expect(loser.stderr).toContain('already running');
    expect(processAlive(winner.pid as number)).toBe(true);
    const lock = readLock();
    expect(lock?.pid).toBe(winner.pid);
    expect(lock?.token).not.toBe('0'.repeat(64));

    const stopped = await runCli(['stop']);
    expect(stopped.code).toBe(0);
    const winnerExit = await exits[winnerIndex]!;
    expect(winnerExit.code).toBe(0);
    expect(existsSync(lockPath())).toBe(false);
  }, 45_000);
});
