import { execFile, execFileSync } from 'node:child_process';
import { promisify } from 'node:util';
import { readFile } from 'node:fs/promises';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { VelaRuntime } from '../packages/velad/src/runtime.js';
import { createServer } from '../packages/velad/src/server.js';
import { randomBytes } from 'node:crypto';
import { VELA_VERSION } from '../packages/protocol/src/index.js';

const profile = mkdtempSync(join(tmpdir(), 'vela-browser-bench-'));
const runtime = new VelaRuntime({ databasePath: ':memory:' });
const token = randomBytes(32).toString('hex');
const app = createServer(runtime, token, Date.now(), undefined, {
  webDir: resolve('apps/web/dist'),
});
let running: NodeJS.Timeout | undefined;
let stopTimer: NodeJS.Timeout | undefined;
const clean = async () => {
  clearInterval(running);
  clearTimeout(stopTimer);
  await app.close();
  if (dirname(profile) === tmpdir() && basename(profile).startsWith('vela-browser-bench-')) {
    await rm(profile, { recursive: true, force: true });
  }
};

try {
  const git = (args: string[]) => execFileSync('git', args, { cwd: profile, encoding: 'utf8', windowsHide: true }).trim();
  git(['init', '-b', 'main']);
  git(['config', 'user.name', 'Vela benchmark']);
  git(['config', 'user.email', 'benchmark@localhost']);
  writeFileSync(join(profile, 'large.txt'), 'base\n');
  writeFileSync(join(profile, 'small.txt'), 'original\n');
  git(['add', '.']);
  git(['commit', '-m', 'benchmark baseline']);
  const baseRef = git(['rev-parse', 'HEAD']);
  writeFileSync(join(profile, 'large.txt'), `base\n${Array.from({ length: 1994 }, (_, index) => `标记行 ${index}`).join('\n')}\n`);
  writeFileSync(join(profile, 'small.txt'), 'small-diff-marker\n');
  runtime.db.createRepository({ id: 'bench-repo', rootPath: profile, name: 'Benchmark fixture', defaultBaseRef: 'main' });
  const tasks = Array.from({ length: 5 }, (_, index) => {
    const task = runtime.db.createTask({ id: `bench-${index}`, repoId: 'bench-repo', title: `Perf task ${index}`,
      execMode: 'local', sandboxTier: 'readOnly', mode: 'agents', engineId: 'synthetic', slot: index, ports: {}, state: 'WORKING', baseRef });
    const session = runtime.db.createSession({ id: `session-${index}`, taskId: task.id, engineId: 'synthetic' });
    for (let item = 0; item < 200; item++) {
      runtime.appendEvent(task.id, session.id, 'message.delta', { chunk: `History ${item}`, turnId: `seed-${item}`, role: 'agent' });
    }
    return { taskId: task.id, sessionId: session.id };
  });
  const diff = await runtime.getDiff(tasks[0]!.taskId, { path: 'large.txt' });
  if (diff.files[0]?.patch.replace(/\n$/, '').split('\n').length !== 2000) throw new Error('Fixture must have exactly 2,000 patch lines');
  const url = await app.listen({ host: '127.0.0.1', port: 0 });
  console.log(JSON.stringify({ url, streams: tasks.length, targetEventsPerSecondPerTask: 50, diffLines: 2000 }));
  let tick = 0;
  running = setInterval(() => {
    tick++;
    for (const { taskId, sessionId } of tasks) {
      runtime.appendEvent(taskId, sessionId, 'message.delta', { role: 'agent', chunk: '流式输出 ', turnId: `stream-${Math.floor(tick / 12)}` });
      if (tick % 25 === 0) {
        runtime.appendEvent(taskId, sessionId, 'tool.call', { callId: `call-${tick}`, name: 'read', summaryLabel: 'Perf tool', argsPreview: 'small.txt' });
        runtime.appendEvent(taskId, sessionId, 'tool.result', { callId: `call-${tick}`, status: 'completed', durationMs: 1, truncated: false, outputPreview: 'expanded tool marker' });
      }
      if (tick % 150 === 0) {
        const reqId = `${taskId}-approval-${tick}`;
        runtime.appendEvent(taskId, sessionId, 'permission.request', { reqId, ruleName: 'BENCHMARK', target: 'small.txt', riskLevel: 'L1',
          reason: `PERF-APPROVAL-${Date.now()}`, allowSessionOption: true, options: ['allow_once', 'deny'] });
      } else if (tick % 150 === 60 && tick > 150) {
        runtime.appendEvent(taskId, sessionId, 'permission.decision', { reqId: `${taskId}-approval-${tick - 60}`, decision: 'deny', decidedBy: 'policy' });
      }
    }
  }, 20);
  const binary = process.env.AGENT_BROWSER_BIN;
  if (process.argv.includes('--desktop')) {
    const { checkDesktop } = await import('./accept-1003-desktop.mjs');
    await checkDesktop({ pid: process.pid, port: Number(new URL(url).port), version: VELA_VERSION, token, startedAt: Date.now() });
    await clean();
  } else if (binary) {
    const chrome = async (...args: string[]) => (await promisify(execFile)(binary,
      ['--session', `vela-bench-${process.pid}`, ...args], { windowsHide: true, encoding: 'utf8', timeout: 35_000 })).stdout;
    try {
      await chrome('open', url);
      await chrome('wait', '--text', '标记行 0');
      const script = await readFile(new URL('./measure-1002-web.js', import.meta.url));
      const metrics = JSON.parse(await chrome('eval', '-b', script.toString('base64')));
      console.log(JSON.stringify(metrics, null, 2));
      if (metrics.fps < 55 || metrics.p95FrameMs > 20 || metrics.diffMs.length < 10 || [metrics.switchMs, metrics.toolMs, metrics.approvalMs]
        .some((times: number[]) => !times.length || Math.max(...times) >= 100)) process.exitCode = 1;
    } finally {
      await chrome('close');
    }
    await clean();
  } else {
    stopTimer = setTimeout(() => { void clean(); }, 120_000);
    process.once('SIGINT', () => { void clean(); });
  }
} catch (error) {
  await clean();
  throw error;
}
