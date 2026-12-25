// Run only against a fresh release app on an ephemeral Windows Actions runner.
const assert = require('node:assert/strict');
const { spawn, execFileSync } = require('node:child_process');
const { appendFileSync, mkdtempSync } = require('node:fs');
const net = require('node:net');
const path = require('node:path');
const { setTimeout: delay } = require('node:timers/promises');

// CDP readiness/connectivity problems fall back to Windows UI Automation,
// which exercises the same controls. Anything else (the app exited, or the
// exercise itself failed) is a real failure and must not be masked by UIA.
class CdpUnavailableError extends Error {}

function isVelaUrl(value) {
  try {
    const url = new URL(value);
    return (url.protocol === 'http:' || url.protocol === 'https:')
      && url.hostname === 'tauri.localhost';
  } catch {
    return false;
  }
}

// A page target is only ours when both the document title and the Tauri
// origin match; a foreign process holding the debugging port must never be
// exercised as if it were Vela.
function isVelaTarget(target) {
  return Boolean(target)
    && target.type === 'page'
    && target.title === 'Vela'
    && isVelaUrl(target.url);
}

function describeTargets(targets) {
  if (!Array.isArray(targets) || targets.length === 0) return 'none';
  return targets
    .slice(0, 5)
    .map(t => `${t?.type ?? '?'} ${JSON.stringify(t?.title ?? '')} ${t?.url ?? ''}`)
    .join('; ');
}

// Poll /json/list until Vela's own page target appears. Fetch errors,
// non-JSON bodies and foreign targets are all just "not ready yet"; expiry
// is a CDP-unavailable outcome for the caller to fall back on, not a reason
// to connect anyway.
async function waitForVelaTarget(endpoint, {
  timeoutMs = 25000,
  pollMs = 250,
  fetchImpl = fetch,
  delayImpl = delay,
  isAppAlive = () => true,
} = {}) {
  const deadline = Date.now() + timeoutMs;
  let lastProblem = 'no response from the debugging endpoint';
  let lastTargets = null;
  for (;;) {
    if (!isAppAlive()) {
      throw new Error('Vela exited before WebView2 was ready');
    }
    const remaining = deadline - Date.now();
    if (remaining <= 0) break;
    try {
      const response = await fetchImpl(endpoint + '/json/list', {
        signal: AbortSignal.timeout(Math.min(1500, remaining)),
      });
      if (!response.ok) {
        lastProblem = `debugging endpoint returned HTTP ${response.status}`;
      } else {
        const targets = await response.json();
        if (!Array.isArray(targets)) {
          lastProblem = 'debugging endpoint returned a non-array target list';
        } else {
          lastTargets = targets;
          const target = targets.find(isVelaTarget);
          if (target) return target;
          lastProblem = 'no Vela page target yet';
        }
      }
    } catch (error) {
      lastProblem = error.message;
    }
    const wait = Math.min(pollMs, deadline - Date.now());
    if (wait <= 0) break;
    await delayImpl(wait);
  }
  throw new CdpUnavailableError(
    `WebView2 CDP target not ready within ${timeoutMs}ms: ${lastProblem}; `
    + `seen targets: ${describeTargets(lastTargets)}`);
}

// After connecting, pick Vela's page by origin instead of assuming the
// first page of the first context is ours.
function pickVelaPage(browser) {
  for (const context of browser.contexts()) {
    for (const page of context.pages()) {
      if (isVelaUrl(page.url())) return page;
    }
  }
  return undefined;
}

// A fixed port (9222) can already be held by another runner process, which
// would make WebView2 silently skip its debugging endpoint. Reserve an
// ephemeral port instead; the target check above covers the small race
// between releasing it here and the app binding it.
function reservePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address();
      server.close(error => (error ? reject(error) : resolve(port)));
    });
  });
}

async function exercise(page, home) {
  await page.getByRole('button', { name: '设置', exact: true }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByRole('tab', { name: '关于' }).click();
  await dialog.getByText(home).waitFor();
  await dialog.getByRole('button', { name: '运行环境体检' }).click();
  const report = JSON.parse(await dialog.locator('pre').innerText());
  for (const key of ['acp', 'mcp']) {
    assert.deepEqual(report[key].profiles, []);
    assert.equal(report[key].status, 'unconfigured');
  }
  await dialog.getByRole('button', { name: '关闭', exact: true }).click();
  await dialog.waitFor({ state: 'hidden' });
}

// Resolve { browser, page } for Vela's WebView, or throw
// CdpUnavailableError when CDP cannot be used and UIA should take over.
async function connectCdp(endpoint, app) {
  await waitForVelaTarget(endpoint, { isAppAlive: () => app.exitCode === null });
  let browser;
  try {
    const { chromium } = require(process.env.VELA_PLAYWRIGHT_MODULE || 'playwright');
    browser = await chromium.connectOverCDP(endpoint, { timeout: 10000 });
    const page = pickVelaPage(browser);
    if (!page) {
      throw new CdpUnavailableError(
        'CDP connected but no page with the Vela (tauri.localhost) origin was present');
    }
    return { browser, page };
  } catch (error) {
    await browser?.close().catch(console.error);
    if (error instanceof CdpUnavailableError) throw error;
    throw new CdpUnavailableError(`CDP connection failed: ${error.message}`);
  }
}

async function main() {
  assert.equal(process.platform, 'win32');
  assert.equal(process.env.RUNNER_ENVIRONMENT, 'github-hosted');
  const root = process.env.RUNNER_TEMP;
  const home = mkdtempSync(path.join(root, 'vela-ui-'));
  const port = await reservePort();
  const app = spawn(path.resolve('target/release/vela-desktop.exe'), [], {
    stdio: 'inherit',
    env: {
      ...process.env,
      VELA_HOME: home,
      TAURI_WEBVIEW_AUTOMATION: 'true',
      WEBVIEW2_USER_DATA_FOLDER: path.join(home, 'webview'),
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:
        `--remote-debugging-port=${port} --force-renderer-accessibility --disable-gpu`,
    },
  });
  let browser, page;
  try {
    try {
      ({ browser, page } = await connectCdp(`http://127.0.0.1:${port}`, app));
    } catch (error) {
      if (!(error instanceof CdpUnavailableError)) throw error;
      console.warn('Using Windows UI Automation:', error.message);
      execFileSync('pwsh', ['-NoProfile', '-File', 'tools/test-webview-accessibility.ps1',
        '-AppPid', String(app.pid), '-ProfileDir', home], { stdio: 'inherit', timeout: 90000 });
    }
    if (browser) {
      page.on('pageerror', error => console.error(error.message));
      page.setDefaultTimeout(15000);
      await exercise(page, home);
    }
  } catch (error) {
    if (page) {
      console.error('WebView2 URL', page.url());
      await page.screenshot({ path: path.join(root, 'webview-failure.png') }).catch(console.error);
    }
    throw error;
  } finally {
    await browser?.close().catch(console.error);
    if (app.exitCode === null) execFileSync('taskkill', ['/PID', String(app.pid), '/T', '/F']);
  }
  appendFileSync(process.env.GITHUB_STEP_SUMMARY,
    `PASS WebView2 settings, isolated profile and ACP/MCP diagnostics (${browser ? 'Playwright' : 'UI Automation'})\n`);
}

if (require.main === module) {
  main().catch(error => {
    console.error(error);
    process.exitCode = 1;
  });
}

module.exports = {
  CdpUnavailableError,
  isVelaTarget,
  isVelaUrl,
  pickVelaPage,
  reservePort,
  waitForVelaTarget,
};
