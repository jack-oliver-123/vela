// Run only against a fresh release app on an ephemeral Windows Actions runner.
const assert = require('node:assert/strict');
const { spawn, execFileSync } = require('node:child_process');
const { appendFileSync, mkdtempSync } = require('node:fs');
const path = require('node:path');
const { setTimeout: delay } = require('node:timers/promises');
const { chromium } = require(process.env.VELA_PLAYWRIGHT_MODULE || 'playwright');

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

async function main() {
  assert.equal(process.platform, 'win32');
  assert.equal(process.env.RUNNER_ENVIRONMENT, 'github-hosted');
  const root = process.env.RUNNER_TEMP;
  const home = mkdtempSync(path.join(root, 'vela-ui-'));
  const app = spawn(path.resolve('target/release/vela-desktop.exe'), [], {
    stdio: 'inherit',
    env: {
      ...process.env,
      VELA_HOME: home,
      TAURI_WEBVIEW_AUTOMATION: 'true',
      WEBVIEW2_USER_DATA_FOLDER: path.join(home, 'webview'),
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: '--remote-debugging-port=9222 --force-renderer-accessibility --disable-gpu',
    },
  });
  let browser, page;
  try {
    const endpoint = 'http://127.0.0.1:9222';
    const deadline = Date.now() + 25000;
    while (Date.now() < deadline) {
      assert.equal(app.exitCode, null, 'Vela exited before WebView2 was ready');
      const response = await fetch(endpoint + '/json/list', { signal: AbortSignal.timeout(1500) })
        .catch(() => null);
      if (response?.ok && (await response.json()).some(t => t.type === 'page')) break;
      await delay(250);
    }
    try {
      browser = await chromium.connectOverCDP(endpoint, { timeout: 10000 });
    } catch (error) {
      console.warn('Using Windows UI Automation:', error.message);
      execFileSync('pwsh', ['-NoProfile', '-File', 'tools/test-webview-accessibility.ps1',
        '-AppPid', String(app.pid), '-ProfileDir', home], { stdio: 'inherit', timeout: 90000 });
    }
    if (browser) {
      page = browser.contexts()[0].pages()[0];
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

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
