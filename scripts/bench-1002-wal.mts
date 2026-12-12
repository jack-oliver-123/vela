import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join } from 'node:path';
import { rm } from 'node:fs/promises';
import { Worker } from 'node:worker_threads';
import { setTimeout as delay } from 'node:timers/promises';
import { VelaDatabase } from '../packages/velad/src/db.js';

const profile = mkdtempSync(join(tmpdir(), 'vela-wal-'));
const path = join(profile, 'vela.db');
const store = new VelaDatabase(path);
const taskCount = 5;
const ticks = 250;
const durations: number[] = [];
let writeBusy = 0;
let reader: Worker | undefined;

try {
  store.createRepository({ id: 'repo', name: 'WAL benchmark', rootPath: profile, defaultBaseRef: 'HEAD' });
  const tasks = Array.from({ length: taskCount }, (_, index) => {
    const task = store.createTask({
      id: `task-${index}`, repoId: 'repo', title: `WAL ${index}`, baseRef: 'HEAD',
      execMode: 'local', mode: 'agents', sandboxTier: 'readOnly', engineId: 'benchmark',
      slot: index, ports: {}, state: 'WORKING',
    });
    const session = store.createSession({ id: `session-${index}`, taskId: task.id, engineId: task.engineId });
    return { taskId: task.id, sessionId: session.id };
  });

  reader = new Worker(`
    const { workerData, parentPort } = require('node:worker_threads');
    const { DatabaseSync } = require('node:sqlite');
    const db = new DatabaseSync(workerData, { readOnly: true });
    const query = db.prepare('SELECT seq, payload_json FROM events WHERE seq > ? ORDER BY seq LIMIT 200');
    let cursor = 0, reads = 0, busy = 0;
    const read = () => {
      try {
        for (const row of query.all(cursor)) cursor = row.seq;
        reads++;
      } catch (error) {
        if (!/busy|locked/i.test(error.message)) throw error;
        busy++;
      }
    };
    const timer = setInterval(read, 10);
    parentPort.postMessage({ ready: true });
    parentPort.once('message', () => {
      clearInterval(timer);
      read();
      parentPort.postMessage({ cursor, reads, busy });
      db.close();
      parentPort.close();
    });`, { eval: true, workerData: path });

  await new Promise<void>((resolve, reject) => { reader!.once('message', () => resolve()); reader!.once('error', reject); });
  const started = performance.now();
  for (let tick = 1; tick <= ticks; tick++) {
    await delay(Math.max(0, 20 * tick - (performance.now() - started)));
    for (const task of tasks) {
      const before = performance.now();
      try {
        store.appendEvent({ ...task, kind: 'message.delta', payload: { chunk: '并发流式写入事件', role: 'agent', turnId: 'benchmark' } });
        durations.push(performance.now() - before);
      } catch (error) {
        if (!/busy|locked/i.test((error as Error).message)) throw error;
        writeBusy++;
      }
    }
  }
  const elapsedMs = performance.now() - started;
  const result = new Promise<{ cursor: number; reads: number; busy: number }>((resolve, reject) => {
    reader!.once('message', resolve);
    reader!.once('error', reject);
  });
  reader.postMessage('finish');
  const observed = await result;
  durations.sort((left, right) => left - right);
  const maxWriteMs = durations.at(-1) ?? Infinity;
  const wal = store.db.prepare('PRAGMA journal_mode').get()?.journal_mode === 'wal';
  console.log(JSON.stringify({
    wal, tasks: taskCount, elapsedMs, attemptedPerTask: ticks, perTaskRate: ticks * 1000 / elapsedMs,
    writes: durations.length, writeBusy, reads: observed.reads, readerBusy: observed.busy, cursor: observed.cursor,
    p95WriteMs: durations[Math.floor(durations.length * 0.95)], maxWriteMs,
  }, null, 2));
  if (!wal || observed.cursor !== ticks * taskCount || writeBusy || observed.busy || maxWriteMs >= 5) process.exitCode = 1;
} finally {
  await reader?.terminate();
  await store.close();
  if (dirname(profile) === tmpdir() && basename(profile).startsWith('vela-wal-')) {
    await rm(profile, { force: true, recursive: true });
  }
}
