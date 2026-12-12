import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { join, resolve } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { setTimeout as delay } from 'node:timers/promises';

const build = resolve(process.argv[2] ?? 'release/vela-0.1.1002-preview.1-win-x64');
const browser = process.env.AGENT_BROWSER_BIN ?? 'agent-browser';
const home = mkdtempSync(resolve('release/replay-'));
const session = `vela-replay-${process.pid}`;
const env = { ...process.env, VELA_HOME: home, VELA_NO_BROWSER: '1' };
for (const name of ['VELA_AGENT_COMMAND', 'VELA_CLAUDE_ACP_DIR', 'VELA_MOCK_AGENT', 'VELA_DB_PATH', 'VELA_WEB_DIR', 'VELA_SCHEMA_PATH']) delete env[name];
const probe = createServer().listen(0, '127.0.0.1');
await once(probe, 'listening');
const port = probe.address().port;
probe.close();
await once(probe, 'close');
const base = `http://127.0.0.1:${port}`;
const lockPath = join(home, 'velad.lock.json');
const monitor = join(home, 'observe.js');
writeFileSync(monitor, `
  window.received = [];
  window.synced = 0;
  window.WebSocket = class extends WebSocket {
    constructor(...args) {
      super(...args);
      this.addEventListener('message', ({ data }) => {
        const frame = JSON.parse(data);
        if (frame.type === 'sync.complete') window.synced++;
        if (frame.type === 'event') window.received.push(frame.event.seq);
        if (frame.type === 'events') window.received.push(...frame.events.map(event => event.seq));
      });
    }
  };
`);
const run = (command, ...args) => execFileSync(command, args, { encoding: 'utf8', windowsHide: true, timeout: 20_000 }).trim();
const chrome = (...args) => run(browser, '--session', session, ...args);
const evaluate = (script) => JSON.parse(chrome('eval', '-b', Buffer.from(script).toString('base64')));
const wait = (condition) => chrome('wait', '--fn', condition, '--timeout', '10000');
const repo = join(home, 'repo');
run('git', 'init', '-b', 'main', repo);
run('git', '-C', repo, '-c', 'user.name=Acceptance', '-c', 'user.email=test@localhost', 'commit', '--allow-empty', '-m', 'base');
let daemon;
let token;
let db;
let task;
async function api(path, body) {
  const response = await fetch(`${base}/api/v1${path}`, {
    headers: { 'X-Vela-Token': token, ...(body ? { 'Content-Type': 'application/json' } : {}) },
    method: body ? 'POST' : 'GET', body: body ? JSON.stringify(body) : undefined, signal: AbortSignal.timeout(5000),
  });
  assert(response.ok, `${path} failed: ${response.status}`);
  if (response.status !== 204) return response.json();
}

async function start(unknown = false) {
  const startedAt = performance.now();
  const options = { ...env, VELA_PORT: String(port) };
  if (unknown) {
    options.VELA_AGENT_COMMAND = process.execPath;
    options.VELA_AGENT_ARGS = JSON.stringify(['--version']);
  }
  daemon = spawn(join(build, 'node.exe'), [join(build, 'app/src/vela.cjs'), '--serve'], {
    env: options, windowsHide: true, stdio: ['ignore', 'pipe', 'inherit'],
  });
  const ready = await Promise.race([
    once(daemon.stdout, 'data').then(([data]) => JSON.parse(data.toString('utf8'))),
    once(daemon, 'exit').then(() => null),
    delay(10_000, null, { ref: false }),
  ]);
  assert.equal(ready?.pid, daemon.pid);
  const lock = JSON.parse(readFileSync(lockPath, 'utf8'));
  assert.equal(lock.pid, daemon.pid);
  assert(lock.token && lock.token !== token, 'Expected a rotated token');
  token = lock.token;
  assert.equal((await api('/health')).version, '0.1.1002');
  console.log(`Ready: ${Math.ceil(performance.now() - startedAt)} ms`);
}

async function crash() {
  const stopped = once(daemon, 'exit');
  daemon.kill('SIGKILL');
  await stopped;
}

function compare() {
  const stored = db.prepare('SELECT seq FROM events ORDER BY seq').all().map((row) => row.seq);
  wait(`window.received.length >= ${stored.length}`);
  assert.deepEqual(evaluate('window.received'), stored);
  assert.equal(evaluate('document.querySelectorAll("[data-attention] [tabindex]").length'), 0);
  return stored.at(-1);
}

try {
  await start();
  db = new DatabaseSync(join(home, 'vela.db'), { readOnly: true });
  const { repoId } = await api('/repos', { path: repo });
  task = await api('/tasks', { repoId, title: 'Browser recovery', execMode: 'local' });
  chrome('--init-script', monitor, 'open', base);
  wait('window.synced > 0');
  for (const scenario of ['reload', 'offline', 'restart']) {
    for (let round = 1; round <= 3; round++) {
      chrome('fill', 'textarea', '[delegated-write]');
      chrome('press', 'Control+Enter');
      chrome('wait', '--text', '需要你的批准', '--timeout', '10000');
      const request = db.prepare("SELECT json_extract(payload_json, '$.reqId') AS id FROM events WHERE kind='permission.request' ORDER BY seq DESC LIMIT 1").get();
      const syncs = evaluate('window.synced');
      if (scenario === 'restart') {
        await crash();
        await start();
        wait(`window.synced > ${syncs}`);
      } else {
        if (scenario === 'reload') {
          chrome('reload');
          wait('window.synced > 0');
          chrome('wait', '--text', '需要你的批准', '--timeout', '5000');
          assert.equal(evaluate('document.querySelectorAll("[data-attention] [tabindex]").length'), 1);
        } else {
          chrome('set', 'offline', 'on');
          wait('!navigator.onLine');
        }
        assert.equal((await api('/tasks'))[0].state, 'NEEDS_YOU');
        await api(`/permissions/${request.id}/decide`, { decision: 'deny' });
        for (let attempt = 0; attempt < 60 && (await api('/tasks'))[0].state !== 'READY_FOR_REVIEW'; attempt++) await delay(50);
        assert.equal((await api('/tasks'))[0].state, 'READY_FOR_REVIEW');
        if (scenario === 'offline') {
          chrome('set', 'offline', 'off');
          wait(`window.synced > ${syncs}`);
        }
      }
      const decisions = db.prepare("SELECT payload_json FROM events WHERE kind='permission.decision' AND json_extract(payload_json, '$.reqId')=?").all(request.id);
      assert.equal(decisions.length, 1);
      assert.equal(JSON.parse(decisions[0].payload_json).decision, 'deny');
      assert(!existsSync(join(repo, '写入证明.txt')));
      console.log(`${scenario} ${round}: exact match through seq ${compare()}`);
    }
  }
  await crash();
  await start(true);
  chrome('reload');
  wait('window.synced > 0');
  chrome('find', 'role', 'button', 'click', '--name', '新建任务');
  chrome('find', 'label', '任务标题', 'fill', 'Unverified adapter');
  chrome('find', 'role', 'button', 'click', '--name', '创建任务');
  chrome('wait', '--text', '无法确认该外部 ACP Agent', '--timeout', '5000');
  assert.equal((await api('/tasks')).length, 1);
  console.log('Unverified adapter blocked before task creation; reason visible in Chrome');
} finally {
  db?.close();
  try { chrome('close'); } finally {
    if (daemon && daemon.exitCode == null && daemon.signalCode == null) await crash();
  }
}
