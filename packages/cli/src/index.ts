#!/usr/bin/env node
import { spawn } from 'node:child_process';
import { closeSync, openSync, unlinkSync } from 'node:fs';
import { dirname, isAbsolute, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { VELA_VERSION } from '@vela/protocol';
import { nativeDoctor } from '@vela/worktree-win';
import {
  databasePath,
  lockPath,
  probeLock,
  processAlive,
  readLock,
  velaHome,
} from '../../velad/src/lock.js';

export const CLI_VERSION = VELA_VERSION;

/**
 * Bundled CJS builds have no `import.meta.url`; the CLI must stay importable
 * there without the entry-point guard throwing.
 */
const moduleUrl: string | undefined = (import.meta as { url?: string }).url;

/**
 * Launch command used by packaged builds (portable zip / single-file exe) where
 * the TypeScript sources and `tsx` no longer exist. Holds a JSON string array:
 * `[executable, ...arguments]`.
 */
export const DAEMON_LAUNCH_ENV = 'VELA_VELAD_LAUNCH';
/** Argument that puts a packaged launcher into foreground daemon mode. */
export const DAEMON_SERVE_FLAG = '--serve';

export interface CliResult {
  code: number;
  stdout: string;
  stderr: string;
}

export interface DaemonLaunch {
  command: string;
  args: string[];
  cwd: string;
}

function veladEntry(): string {
  return fileURLToPath(new URL('../../velad/src/main.ts', import.meta.url));
}

/**
 * Resolve how to spawn velad. Source checkouts run `main.ts` through `tsx`;
 * packaged builds set `VELA_VELAD_LAUNCH` because neither exists there.
 */
export function resolveDaemonLaunch(): DaemonLaunch {
  const raw = process.env[DAEMON_LAUNCH_ENV]?.trim();
  if (raw) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch {
      throw new Error(`${DAEMON_LAUNCH_ENV} must contain valid JSON`);
    }
    if (!Array.isArray(parsed) || parsed.length === 0) {
      throw new Error(`${DAEMON_LAUNCH_ENV} must be a non-empty JSON string array`);
    }
    const items = parsed.filter((item): item is string => typeof item === 'string' && item.trim() !== '');
    if (items.length !== parsed.length) {
      throw new Error(`${DAEMON_LAUNCH_ENV} must be a non-empty JSON string array`);
    }
    const [command, ...args] = items;
    if (command === undefined) {
      throw new Error(`${DAEMON_LAUNCH_ENV} must be a non-empty JSON string array`);
    }
    const resolved = isAbsolute(command) ? command : resolve(command);
    return { command: resolved, args, cwd: dirname(resolved) };
  }
  const entry = veladEntry();
  return {
    command: process.execPath,
    args: ['--import', 'tsx', entry],
    cwd: dirname(dirname(entry)),
  };
}

async function waitForReady(
  timeoutMs = 10_000,
  onPoll?: () => Error | undefined,
  hint = 'Run pnpm --filter @vela/velad dev to see startup errors.',
) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    // A failed spawn never writes a lock file, so surface it instead of
    // waiting out the whole timeout.
    const failure = onPoll?.();
    if (failure) throw failure;
    const lock = readLock();
    if (lock && await probeLock(lock)) return lock;
    if (Date.now() >= deadline) {
      throw new Error(`velad did not become ready. ${hint}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 150));
  }
}

export async function startDaemon(
  port = 47810,
  options: { logPath?: string } = {},
): Promise<CliResult> {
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
  const launch = resolveDaemonLaunch();
  let logFd: number | undefined;
  if (options.logPath) logFd = openSync(options.logPath, 'a');
  const child = spawn(launch.command, launch.args, {
    cwd: launch.cwd,
    detached: true,
    stdio: logFd === undefined ? 'ignore' : ['ignore', logFd, logFd],
    windowsHide: true,
    env: { ...process.env, VELA_PORT: String(port) },
  });
  // A spawn failure is an async 'error' event; without a listener Node would
  // crash the CLI instead of reporting a usable message.
  let spawnFailure: Error | undefined;
  child.once('error', (error) => {
    spawnFailure = error;
  });
  child.unref();
  if (logFd !== undefined) closeSync(logFd);
  const hint = options.logPath
    ? `See ${options.logPath} for startup errors.`
    : 'Run pnpm --filter @vela/velad dev to see startup errors.';
  const lock = await waitForReady(10_000, () => spawnFailure, hint);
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
  const native = nativeDoctor();
  return { ...native, stdout: `${checks.join('\n')}\n${native.stdout}` };
}

const HELP = `Vela CLI ${CLI_VERSION}

Usage:
  vela start [--port <port>]   Start velad in the background
  vela stop                    Stop velad
  vela status                  Print daemon health
  vela doctor                  Print environment checks
  vela version                 Print the CLI version
`;

export async function runCli(argv: string[]): Promise<CliResult> {
  const [command = 'help', ...rest] = argv;
  if (command === 'help' || command === '--help' || command === '-h') {
    return { code: 0, stdout: HELP, stderr: '' };
  }
  if (command === 'version' || command === '--version' || command === '-v') {
    return { code: 0, stdout: `${CLI_VERSION}\n`, stderr: '' };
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
  moduleUrl !== undefined &&
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(moduleUrl)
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
