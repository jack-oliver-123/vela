#!/usr/bin/env node
import { spawn } from 'node:child_process';
import { unlinkSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  databasePath,
  lockPath,
  probeLock,
  processAlive,
  readLock,
  velaHome,
} from '../../velad/src/lock.js';

export const CLI_VERSION = '0.1.1001';

export interface CliResult {
  code: number;
  stdout: string;
  stderr: string;
}

function veladEntry(): string {
  return fileURLToPath(new URL('../../velad/src/main.ts', import.meta.url));
}

async function waitForReady(timeoutMs = 10_000) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const lock = readLock();
    if (lock && await probeLock(lock)) return lock;
    if (Date.now() >= deadline) {
      throw new Error(
        'velad did not become ready. Run pnpm --filter @vela/velad dev to see startup errors.',
      );
    }
    await new Promise((resolve) => setTimeout(resolve, 150));
  }
}

export async function startDaemon(port = 47810): Promise<CliResult> {
  const existing = readLock();
  if (existing && await probeLock(existing)) {
    return {
      code: 0,
      stdout: `velad is already running (pid ${existing.pid}, port ${existing.port})\n`,
      stderr: '',
    };
  }
  // Stale locks are taken over atomically by velad's acquireLock; deleting the
  // file here could race with another daemon that just created it.
  const entry = veladEntry();
  const child = spawn(process.execPath, ['--import', 'tsx', entry], {
    cwd: dirname(dirname(entry)),
    detached: true,
    stdio: 'ignore',
    windowsHide: true,
    env: { ...process.env, VELA_PORT: String(port) },
  });
  child.unref();
  const lock = await waitForReady();
  return {
    code: 0,
    stdout: `velad started (pid ${lock.pid}, port ${lock.port})\n`,
    stderr: '',
  };
}

export async function stopDaemon(): Promise<CliResult> {
  const lock = readLock();
  if (!lock) return { code: 0, stdout: 'velad is not running\n', stderr: '' };
  let requested = false;
  try {
    const response = await fetch(`http://127.0.0.1:${lock.port}/api/v1/system/shutdown`, {
      method: 'POST',
      headers: { 'X-Vela-Token': lock.token },
      signal: AbortSignal.timeout(1500),
    });
    requested = response.ok;
  } catch {
    requested = false;
  }
  if (!requested) {
    try {
      process.kill(lock.pid);
    } catch {
      // The process already exited.
    }
  }
  const deadline = Date.now() + 5_000;
  while (processAlive(lock.pid) && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  if (processAlive(lock.pid)) {
    return {
      code: 1,
      stdout: '',
      stderr: `velad did not stop (pid ${lock.pid})\n`,
    };
  }
  const remaining = readLock();
  if (remaining && remaining.pid === lock.pid) {
    try {
      unlinkSync(lockPath());
    } catch {
      // Another process cleaned up the stale lock first.
    }
  }
  return { code: 0, stdout: 'velad stopped\n', stderr: '' };
}

export async function statusDaemon(): Promise<CliResult> {
  const lock = readLock();
  if (!lock) return { code: 1, stdout: 'velad is not running\n', stderr: '' };
  try {
    const response = await fetch(`http://127.0.0.1:${lock.port}/api/v1/health`, {
      headers: { 'X-Vela-Token': lock.token },
      signal: AbortSignal.timeout(1500),
    });
    const health = await response.json();
    return {
      code: response.ok ? 0 : 1,
      stdout: `${JSON.stringify(health, null, 2)}\n`,
      stderr: response.ok ? '' : `HTTP ${response.status}\n`,
    };
  } catch (error) {
    return {
      code: 1,
      stdout: '',
      stderr: `velad is not reachable: ${(error as Error).message}\n`,
    };
  }
}

export async function doctor(): Promise<CliResult> {
  const lock = readLock();
  const checks = [
    `node: ${process.version}`,
    `lock: ${lock ? `${lock.pid}@${lock.port}` : 'not running'}`,
    `db: ${databasePath()}`,
    `home: ${velaHome()}`,
  ];
  return { code: 0, stdout: `${checks.join('\n')}\n`, stderr: '' };
}

const HELP = `Vela CLI ${CLI_VERSION}

Usage:
  vela start [--port <port>]   Start velad in the background
  vela stop                    Stop velad
  vela status                  Print daemon health
  vela doctor                  Print environment checks
`;

export async function runCli(argv: string[]): Promise<CliResult> {
  const [command = 'help', ...rest] = argv;
  if (command === 'help' || command === '--help' || command === '-h') {
    return { code: 0, stdout: HELP, stderr: '' };
  }
  if (command === 'start') {
    const portIndex = rest.indexOf('--port');
    const port = portIndex >= 0 ? Number(rest[portIndex + 1]) : 47810;
    if (!Number.isInteger(port) || port < 1 || port > 65535) {
      return { code: 1, stdout: '', stderr: 'Invalid port\n' };
    }
    return startDaemon(port);
  }
  if (command === 'stop') return stopDaemon();
  if (command === 'status') return statusDaemon();
  if (command === 'doctor') return doctor();
  return {
    code: 1,
    stdout: '',
    stderr: `Unknown command: ${command}\n\n${HELP}`,
  };
}

if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  runCli(process.argv.slice(2))
    .then((result) => {
      process.stdout.write(result.stdout);
      process.stderr.write(result.stderr);
      process.exitCode = result.code;
    })
    .catch((error) => {
      process.stderr.write(`${(error as Error).message}\n`);
      process.exitCode = 1;
    });
}
