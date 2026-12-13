import { randomBytes } from 'node:crypto';
import {
  closeSync,
  mkdirSync,
  openSync,
  readFileSync,
  statSync,
  unlinkSync,
  writeFileSync,
} from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { VELAD_VERSION } from './server.js';

export interface VelaLock {
  pid: number;
  port: number;
  token: string;
  startedAt: number;
  version: string;
}

/** Give a freshly written lock time to finish daemon startup before reclaiming it. */
const STARTUP_GRACE_MS = 10_000;
/** A guard file left behind by a crashed process is reclaimed after this. */
const GUARD_STALE_MS = 10_000;
const ACQUIRE_TIMEOUT_MS = 20_000;

export function velaHome(): string {
  const override = process.env.VELA_HOME?.trim();
  return override ? resolve(override) : join(homedir(), '.vela');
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
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === 'EPERM';
  }
}

export async function probeLock(lock: VelaLock): Promise<boolean> {
  if (!processAlive(lock.pid)) return false;
  try {
    const response = await fetch(`http://127.0.0.1:${lock.port}/api/v1/health`, {
      headers: { 'X-Vela-Token': lock.token },
      redirect: 'error',
      signal: AbortSignal.timeout(800),
    });
    if (!response.ok) return false;
    const health = await response.json() as { pid: number; port: number; version: string };
    return health.pid === lock.pid && health.port === lock.port && health.version === lock.version;
  } catch {
    return false;
  }
}

function guardPath(): string {
  return `${lockPath()}.guard`;
}

/** Exclusive-create the acquisition guard; null means another process holds it. */
function openGuard(): number | null {
  try {
    return openSync(guardPath(), 'wx', 0o600);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'EEXIST') throw error;
    try {
      if (Date.now() - statSync(guardPath()).mtimeMs > GUARD_STALE_MS) {
        unlinkSync(guardPath());
      }
    } catch {
      // Another process released or reclaimed the guard first.
    }
    return null;
  }
}

function closeGuard(fd: number): void {
  try {
    closeSync(fd);
  } finally {
    try {
      unlinkSync(guardPath());
    } catch {
      // Another process already removed it.
    }
  }
}

/** Create the lock file only when it does not exist yet. */
function createLock(lock: VelaLock): boolean {
  let fd: number;
  try {
    fd = openSync(lockPath(), 'wx', 0o600);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'EEXIST') return false;
    throw error;
  }
  try {
    writeFileSync(fd, JSON.stringify(lock, null, 2));
    closeSync(fd);
    return true;
  } catch (error) {
    try {
      closeSync(fd);
    } catch {
      // Already closed.
    }
    try {
      unlinkSync(lockPath());
    } catch {
      // Nothing to clean up.
    }
    throw error;
  }
}

const delay = (ms: number): Promise<void> =>
  new Promise<void>((done) => setTimeout(done, ms));

export async function acquireLock(port: number): Promise<VelaLock> {
  mkdirSync(dirname(lockPath()), { recursive: true });
  const lock: VelaLock = {
    pid: process.pid,
    port,
    token: randomBytes(32).toString('hex'),
    startedAt: Date.now(),
    version: VELAD_VERSION,
  };
  const deadline = Date.now() + ACQUIRE_TIMEOUT_MS;
  for (;;) {
    const guard = openGuard();
    if (guard === null) {
      if (Date.now() >= deadline) break;
      await delay(50);
      continue;
    }
    try {
      const existing = readLock();
      if (!existing) {
        // The lock is written with an exclusive create, so two daemons cannot
        // both observe "no lock" and both win.
        if (createLock(lock)) return lock;
        // The file exists but is unreadable (e.g. truncated by a crash).
        // Lock writes happen under this guard, so nothing is writing it now.
        try {
          unlinkSync(lockPath());
        } catch (error) {
          if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
        }
        if (createLock(lock)) return lock;
      } else if (await probeLock(existing)) {
        throw new Error(
          `velad is already running (pid ${existing.pid}, port ${existing.port})`,
        );
      } else if (
        processAlive(existing.pid) &&
        Date.now() - existing.startedAt < STARTUP_GRACE_MS
      ) {
        // Another instance owns the lock but is still starting; wait for it
        // instead of treating its lock as stale.
      } else {
        try {
          unlinkSync(lockPath());
        } catch (error) {
          if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
        }
        if (createLock(lock)) return lock;
      }
    } finally {
      closeGuard(guard);
    }
    if (Date.now() >= deadline) break;
    await delay(100);
  }
  throw new Error(
    'Timed out waiting for the velad lock; another instance may be starting',
  );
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
