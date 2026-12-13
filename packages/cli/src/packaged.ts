/**
 * Entry point for packaged builds (portable zip and, later, a single-file exe).
 *
 * The bundle lives next to `web/` and replaces the source layout: there is no
 * `tsx`, no `*.ts` on disk, so velad is started by re-running this same bundle
 * with `--serve` instead of spawning `main.ts`.
 */
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import {
  CLI_VERSION,
  DAEMON_LAUNCH_ENV,
  DAEMON_SERVE_FLAG,
  runCli,
  startDaemon,
} from './index.js';
import { probeLock, readLock, velaHome } from '../../velad/src/lock.js';

const DEFAULT_PORT = 47810;

/** The bundle sits at `app/src/vela.cjs`, assets at `app/web` and `app/mock`. */
function appRoot(): string {
  return join(__dirname, '..');
}

function webBundleDir(): string {
  return join(appRoot(), 'web');
}

function bundledMockAgent(): string | undefined {
  const candidate = join(appRoot(), 'mock/mock-acp-agent.cjs');
  return existsSync(candidate) ? candidate : undefined;
}

function openBrowser(port: number): void {
  const url = `http://127.0.0.1:${port}/`;
  if (process.env.VELA_NO_BROWSER?.trim()) {
    process.stdout.write(`open ${url}\n`);
    return;
  }
  // `start` treats the first quoted argument as the window title, so pass "".
  const child = spawn('cmd.exe', ['/c', 'start', '""', url], {
    detached: true,
    stdio: 'ignore',
    windowsHide: true,
  });
  child.unref();
}

/** Foreground daemon mode; used by the launcher's detached child. */
async function serve(): Promise<void> {
  const bundled = webBundleDir();
  if (!process.env.VELA_WEB_DIR?.trim() && existsSync(join(bundled, 'index.html'))) {
    process.env.VELA_WEB_DIR = bundled;
  }
  const mock = bundledMockAgent();
  if (mock && !process.env.VELA_MOCK_AGENT?.trim()) process.env.VELA_MOCK_AGENT = mock;
  const schema = join(appRoot(), 'sql/001_init.sql');
  if (!process.env.VELA_SCHEMA_PATH?.trim() && existsSync(schema)) {
    process.env.VELA_SCHEMA_PATH = schema;
  }
  await import('../../velad/src/main.js');
}

async function launch(port: number, desktop = false): Promise<number> {
  const existing = readLock();
  if (!desktop && existing && await probeLock(existing)) {
    process.stdout.write(`velad is already running (pid ${existing.pid}, port ${existing.port})\n`);
    openBrowser(existing.port);
    return 0;
  }
  process.env[DAEMON_LAUNCH_ENV] = JSON.stringify([
    process.execPath,
    __filename,
    DAEMON_SERVE_FLAG,
  ]);
  const home = velaHome();
  mkdirSync(home, { recursive: true });
  const result = await startDaemon(port, { logPath: join(home, 'velad.log') });
  if (result.code !== 0) {
    process.stderr.write(result.stderr);
    return result.code;
  }
  const lock = readLock();
  if (desktop) {
    if (!lock || lock.version !== CLI_VERSION || !await probeLock(lock)) {
      throw new Error('velad 版本不匹配或未就绪，请先退出旧版服务。');
    }
    const origin = `http://127.0.0.1:${lock.port}`;
    const page = await fetch(origin, { redirect: 'error', signal: AbortSignal.timeout(1500) });
    if (!page.ok || !(await page.text()).includes('name="vela-bootstrap"')) {
      throw new Error('当前 velad 未提供 Web 产物，请停止旧服务后重试。');
    }
    process.stdout.write(JSON.stringify({ port: lock.port, pid: lock.pid }));
    return 0;
  }
  process.stdout.write(`velad listening on http://127.0.0.1:${lock?.port ?? port}/\n`);
  openBrowser(lock?.port ?? port);
  return 0;
}

const PACKAGED_HELP = `Vela ${CLI_VERSION} (packaged build)

Usage:
  vela                          Start velad in the background and open the browser
  vela start [--port <port>]    Same as above, with an explicit port
  vela stop                     Stop velad
  vela status                   Print daemon health
  vela doctor                   Print environment checks
  vela --serve                  Run velad in the foreground (logs to the terminal)
  vela version                  Print the CLI version

Data and logs live in %USERPROFILE%\\.vela (override with VELA_HOME).
`;

function parsePort(argv: string[]): number {
  const index = argv.indexOf('--port');
  if (index < 0) return DEFAULT_PORT;
  const port = Number(argv[index + 1]);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new Error('Invalid port');
  }
  return port;
}

async function main(): Promise<number> {
  const argv = process.argv.slice(2);
  const [command] = argv;
  if (command === DAEMON_SERVE_FLAG) {
    await serve();
    return 0;
  }
  if (command === undefined) return await launch(DEFAULT_PORT);
  if (command === '--desktop') return await launch(parsePort(argv), true);
  if (command === 'start') return await launch(parsePort(argv));
  if (command === 'help' || command === '--help' || command === '-h') {
    process.stdout.write(PACKAGED_HELP);
    return 0;
  }
  const result = await runCli(argv);
  process.stdout.write(result.stdout);
  process.stderr.write(result.stderr);
  return result.code;
}

main()
  .then((code) => {
    process.exitCode = code;
  })
  .catch((error: unknown) => {
    process.stderr.write(`${(error as Error).message}\n`);
    process.exitCode = 1;
  });
