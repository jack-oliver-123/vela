import { randomBytes } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, unlinkSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join } from 'node:path';
import { VELAD_VERSION } from './server.js';

export interface VelaLock {
  pid: number;
  port: number;
  token: string;
  startedAt: number;
  version: string;
}

export function velaHome(): string {
  return join(homedir(), '.vela');
}

export function lockPath(): string {
  return join(velaHome(), 'velad.lock.json');
}

export function databasePath(): string {
  return join(velaHome(), 'vela.db');
}

export function readLock(): VelaLock | null {
  try {
    const parsed = JSON.parse(readFileSync(lockPath(), 'utf8')) as VelaLock;
    if (
      !Number.isInteger(parsed.pid) ||
      !Number.isInteger(parsed.port) ||
      typeof parsed.token !== 'string'
    ) {
      return null;
    }
    return parsed;
  } catch {
    return null;
  }
}

export function processAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

export async function probeLock(lock: VelaLock): Promise<boolean> {
  if (!processAlive(lock.pid)) return false;
  try {
    const response = await fetch(`http://127.0.0.1:${lock.port}/api/v1/health`, {
      headers: { 'X-Vela-Token': lock.token },
      signal: AbortSignal.timeout(800),
    });
    return response.ok;
  } catch {
    return false;
  }
}

export async function acquireLock(port: number): Promise<VelaLock> {
  mkdirSync(dirname(lockPath()), { recursive: true });
  const existing = readLock();
  if (existing && await probeLock(existing)) {
    throw new Error(
      `velad is already running (pid ${existing.pid}, port ${existing.port})`,
    );
  }
  if (existing && existsSync(lockPath())) unlinkSync(lockPath());
  const lock: VelaLock = {
    pid: process.pid,
    port,
    token: randomBytes(32).toString('hex'),
    startedAt: Date.now(),
    version: VELAD_VERSION,
  };
  writeFileSync(lockPath(), JSON.stringify(lock, null, 2), {
    encoding: 'utf8',
    mode: 0o600,
  });
  return lock;
}

export function releaseLock(): void {
  const lock = readLock();
  if (!lock || lock.pid !== process.pid) return;
  try {
    unlinkSync(lockPath());
  } catch {
    // A stale lock is cleaned up on the next start.
  }
}
