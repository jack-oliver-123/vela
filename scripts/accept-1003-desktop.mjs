import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdtempSync, readFileSync, unlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

const build = resolve(process.env.VELA_BUILD ?? 'release/vela-0.1.1003-preview.1-win-x64');
const run = (command, args, env = process.env) => execFileSync(command, args,
  { encoding: 'utf8', windowsHide: true, timeout: 20_000, env }).trim();

async function freePort() {
  const probe = createServer().listen(0, '127.0.0.1');
  await once(probe, 'listening');
  const port = probe.address().port;
  probe.close();
  await once(probe, 'close');
  return port;
}

async function until(label, check) {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    const value = await check();
    if (value) return value;
    await delay(20);
  }
  throw new Error(`Timeout: ${label}`);
}

async function attach(debug, origin) {
  const page = await until('local WebView2', async () => {
    const response = await fetch(`http://127.0.0.1:${debug}/json/list`).catch(() => null);
    if (response?.ok) return (await response.json()).find((entry) => entry.url === `${origin}/`);
  });
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await once(socket, 'open');
  let serial = 0;
  const call = (method, params) => new Promise((done, fail) => {
    const id = ++serial;
    const timer = setTimeout(() => fail(new Error(`Timeout: ${method}`)), 20_000);
    const listener = ({ data }) => {
      const reply = JSON.parse(data);
      if (reply.id !== id) return;
      clearTimeout(timer);
      socket.removeEventListener('message', listener);
      const error = reply.error?.message ?? reply.result?.exceptionDetails?.exception?.description;
      if (error) fail(new Error(error));
      else done(reply.result);
    };
    socket.addEventListener('message', listener);
    socket.send(JSON.stringify({ method, params, id }));
  });
  const evaluate = async (expression) => (await call('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true })).result.value;
  return { evaluate, call, socket };
}

export async function checkDesktop(fixture) {
  const home = mkdtempSync(resolve('target/desktop-'));
  const port = fixture?.port ?? await freePort();
  const debug = await freePort();
  const origin = `http://127.0.0.1:${port}`;
  const file = join(home, 'velad.lock.json');
  if (fixture) writeFileSync(file, JSON.stringify(fixture));
  const env = { ...process.env, VELA_HOME: home, VELA_PORT: String(port),
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${debug} --remote-debugging-address=127.0.0.1` };
  for (const name of ['VELA_DB_PATH', 'VELA_AGENT_COMMAND', 'VELA_CLAUDE_ACP_DIR', 'VELA_WEB_DIR', 'VELA_MOCK_AGENT', 'VELA_SCHEMA_PATH']) delete env[name];
  const lock = () => JSON.parse(readFileSync(file, 'utf8'));
  const cli = (...args) => run(join(build, 'node.exe'), [join(build, 'app/src/vela.cjs'), ...args], env);
  async function api(path, body) {
    const response = await fetch(`${origin}/api/v1${path}`, {
      method: body ? 'POST' : 'GET', body: body ? JSON.stringify(body) : undefined,
      headers: { 'X-Vela-Token': lock().token, ...(body ? { 'Content-Type': 'application/json' } : {}) },
      redirect: 'error', signal: AbortSignal.timeout(15_000),
    });
    assert(response.ok, `${path}: ${response.status}`);
    if (response.status !== 204) return response.json();
  }
  const start = performance.now();
  const child = spawn(join(build, 'Vela.exe'), [], { env, stdio: ['ignore', 'ignore', 'inherit'], windowsHide: true });
  let view;
  try {
    const health = await until('velad', () => existsSync(file) && api('/health').catch(() => false));
    const ready = performance.now() - start;
    assert.equal(health.version, '0.1.1003');
    view = await attach(debug, origin);
    const { evaluate, call } = view;
    const wait = (condition) => until(condition, () => evaluate(condition));
    await wait(`document.body?.textContent.includes('velad connected')`);
    const interactive = performance.now() - start;
    console.log({ home, ready, interactive, dpi: await evaluate('devicePixelRatio') });
    assert.equal(await evaluate(`document.querySelector('main > header').offsetHeight`), 44);
    await evaluate(`window.velaDesktop('attention')`);
    await evaluate(`window.velaDesktop('clear')`);
    if (fixture) {
      await wait(`document.body.textContent.includes('标记行 0')`);
      const script = readFileSync(new URL('./measure-1002-web.js', import.meta.url), 'utf8');
      const metrics = await evaluate(script);
      console.log(metrics);
      assert(metrics.fps >= 60, 'WebView2 below 60 fps');
      return;
    }
    await delay(3000);
    const memory = JSON.parse(run('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', `
      $all = Get-CimInstance Win32_Process; $ids = @(${child.pid}, ${health.pid});
      do { $more = @($all | Where-Object { $_.ParentProcessId -in $ids -and $_.ProcessId -notin $ids } | Select-Object -ExpandProperty ProcessId); $ids += $more } while ($more.Count);
      $private = ($all | Where-Object ProcessId -in $ids | Measure-Object PrivatePageCount -Sum).Sum;
      $stats = @(Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | Where-Object IDProcess -in $ids);
      if ($stats.Count -ne $ids.Count) { throw 'Incomplete process tree' }
      @{ committedMB=$private/1e6; residentMB=($stats | Measure-Object WorkingSetPrivate -Sum).Sum/1e6; processes=$ids.Count } | ConvertTo-Json` ]));
    console.log(memory);
    for (const deviceScaleFactor of [1, 1.25, 1.5, 2]) {
      await call('Emulation.setDeviceMetricsOverride', { width: 960, height: 640, deviceScaleFactor, mobile: false });
      const layout = await evaluate(`(() => {
        const controls = [...document.querySelectorAll('[aria-label="窗口控制"] button')];
        const header = document.querySelector('main > header');
        return { scale: devicePixelRatio, height: header.offsetHeight, controls: controls.length,
          fits: header.lastElementChild.getBoundingClientRect().right <= controls[0].getBoundingClientRect().left &&
            controls.at(-1).getBoundingClientRect().right <= innerWidth };
      })()`);
      assert.deepEqual(layout, { scale: deviceScaleFactor, height: 44, controls: 3, fits: true });
    }
    await call('Emulation.clearDeviceMetricsOverride', {});
    console.log('WebView2 emulation: 100/125/150/200%');
    assert.deepEqual(JSON.parse(cli('--desktop')), { port, pid: health.pid });
    const repo = join(home, 'repo');
    run('git', ['init', '-b', 'main', repo]);
    run('git', ['-C', repo, '-c', 'user.name=Vela', '-c', 'user.email=vela@example.test', 'commit', '--allow-empty', '-m', 'base']);
    const { repoId } = await api('/repos', { path: repo });
    const task = await api('/tasks', { repoId, title: 'Tray test', execMode: 'local' });
    await call('Page.enable', {});
    await call('Page.addScriptToEvaluateOnNewDocument', { source: `
      window.received = [];
      window.WebSocket = class extends WebSocket {
        constructor(...args) { super(...args); this.addEventListener('message', ({data}) => {
          const frame = JSON.parse(data);
          if (frame.event) received.push(frame.event.seq);
          if (frame.events) received.push(...frame.events.map(event => event.seq));
        }); }
      }` });
    await call('Page.reload', { ignoreCache: true });
    await delay(500);
    await wait(`!!window.received && document.body?.textContent.includes('Tray test') && document.body.textContent.includes('velad connected')`);
    const windowHandle = Number(run('powershell.exe', ['-NoProfile', '-Command', `(Get-Process -Id ${child.pid}).MainWindowHandle.ToInt64()`]));
    assert(windowHandle > 0);
    await evaluate(`window.velaDesktop('hide')`);
    const prompt = api(`/tasks/${task.id}/prompt`, { prompt: '写文件' });
    await until('background approval', async () => (await api('/tasks'))[0].state === 'NEEDS_YOU');
    if (process.argv.includes('--toast')) await evaluate(`window.velaDesktop('toast')`);
    run('powershell.exe', ['-NoProfile', '-Command', `Add-Type -Name Window -Namespace Vela -MemberDefinition '[DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr h, int cmd);'; [Vela.Window]::ShowWindowAsync([IntPtr]${windowHandle},9)`]);
    await wait(`document.querySelectorAll('[data-attention] [tabindex]').length === 1`);
    await evaluate(`document.querySelector('[data-attention] [tabindex]').dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}))`);
    await prompt;
    const stored = (await api(`/tasks/${task.id}/events`)).map((event) => event.seq);
    await wait(`received.length >= ${stored.length}`);
    assert.deepEqual(await evaluate('received'), stored);
    console.log(`Hidden approval and output: ${stored.length} events matched`);
    await api('/system/shutdown', {});
    await until('supervised restart', async () => existsSync(file) && lock().pid !== health.pid && await api('/health').catch(() => false));
    await wait(`document.body.textContent.includes('velad connected')`);
    console.log('Reconnected after daemon restart');
    assert(ready < 1000 && interactive < 1500 && memory.residentMB > 0 && memory.residentMB < 250, 'Desktop performance threshold missed');
  } finally {
    view?.socket.close();
    if (child.exitCode === null && child.signalCode === null) {
      const exited = once(child, 'exit');
      child.kill();
      await exited;
    }
    if (!fixture && existsSync(file)) cli('stop');
    if (fixture && existsSync(file)) unlinkSync(file);
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await checkDesktop();
