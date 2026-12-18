// Build first. Run with VELA_PLAYWRIGHT_MODULE pointing to an installed Playwright.
const assert = require('node:assert/strict');
const { setTimeout: delay } = require('node:timers/promises');
const path = require('node:path');
const { readFile } = require('node:fs/promises');
const { chromium } = require(process.env.VELA_PLAYWRIGHT_MODULE || 'playwright');

const repo = (id, name) => ({ id, name, root: 'C:/fixture/' + name, trusted: 'hash-' + id });
const repos = [repo('a', 'Alpha'), repo('b', 'Beta')];
const task = (id, repo, state, branch, title) => ({
  id, repo, state, branch, title, path: 'C:/fixture/' + id, base: 'main', slot: null,
  ports: {}, managed: true, engine: 'vela-builtin', updated: 1760000000000,
  accepting_prompts: true, terminal_open: false,
});
const tasks = [
  task('t1', 'a', 'WORKING', 'auth/alpha', '修复登录 Alpha'),
  task('t2', 'b', 'NEEDS_YOU', 'auth/beta', '修复登录 Beta'),
];
const engines = [
  { id: 'vela-builtin', name: 'Vela', status: 'verified', command: null, args: [], protocol: null, version: null, digest: '', reason: '' },
  { id: 'pending', name: 'Unchecked Agent', status: 'unverified', command: 'test', args: [], protocol: null, version: null, digest: '', reason: '' },
  { id: 'extra', name: 'Other Agent', status: 'verified', command: 'test', args: [], protocol: 1, version: null, digest: '', reason: '' },
];
const diff = ['first.ts', 'second.ts'].map((name, i) =>
  `diff --git a/${name} b/${name}\n--- a/${name}\n+++ b/${name}\n@@ -1 +1 @@\n-old\n+unique-change-${i + 1}\n`).join('');

async function main() {
  const browser = await chromium.launch({
    executablePath: process.env.VELA_CHROMIUM_EXECUTABLE,
    headless: true,
    args: process.env.VELA_CHROMIUM_EXECUTABLE ? ['--disable-dev-shm-usage', '--no-sandbox'] : [],
  });
  try {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    page.setDefaultTimeout(7000);
    const calls = [];
    const errors = [];
    page.on('pageerror', (error) => errors.push(error.message));
    let liveTasks = [...tasks];
    let failPrompt = true;
    let alphaDiffCalls = 0;
    let betaEventCalls = 0;
    let betaDiffRace = false;
    let betaRaceCalls = 0;
    const staleBetaDiff = Promise.withResolvers();
    const staleAlphaDiff = Promise.withResolvers();
    const staleBetaEvents = Promise.withResolvers();
    const event = (task, seq, chunk) => ({task, seq, kind: 'message.delta', data: {role: 'agent', chunk}});
    await page.exposeFunction('fixtureInvoke', (cmd, args) => {
      calls.push([cmd, args]);
      switch (cmd) {
        case 'vela_environment': return { environment: '', distros: [], disconnected: false, version: 'fixture' };
        case 'vela_repositories': return repos;
        case 'vela_tasks': return liveTasks;
        case 'vela_engines': return engines;
        case 'vela_preview': return ['hash-' + args.repo, '{}'];
        case 'vela_diff':
          if (args.task === 't2' && betaDiffRace) {
            return ++betaRaceCalls === 1 ? staleBetaDiff.promise : diff.replace('unique-change-1', 'latest-diff');
          }
          if (args.task !== 't1') return diff;
          if (++alphaDiffCalls > 1) return staleAlphaDiff.promise;
          return diff.replace('unique-change-1', 'alpha-diff');
        case 'vela_revision': return 1;
        case 'vela_events':
          if (args.cursor !== 0) return [];
          if (args.task === 't1') return [event('t1', 100, 'alpha-transcript')];
          if (args.task === 't2') {
            return ++betaEventCalls === 1 ? staleBetaEvents.promise : [
              event('t2', 4, 'beta-transcript'),
              { task: 't2', seq: 5, kind: 'permission.request',
                data: {reqId: 'fixture-approval', target: 'README.md', ruleName: 'fixture', reason: 'fixture approval', allowSessionOption: false} },
            ];
          }
          return [];
        case 'vela_mcp_servers':
        case 'vela_mcp_templates': return [];
        case 'plugin:event|listen': return args.handler;
        case 'plugin:event|unlisten':
        case 'vela_decide': return null;
        case 'vela_create_task':
          liveTasks = [...liveTasks, task('created', args.repo, 'IDLE', 'main', args.title)];
          return 'created';
        case 'vela_prompt':
          if (failPrompt) { failPrompt = false; throw new Error('fixture: send failed'); }
          return null;
        default: throw new Error('Unexpected IPC ' + cmd);
      }
    });
    await page.addInitScript(() => {
      const listeners = new Map();
      let nextId = 0;
      window.__TAURI_INTERNALS__ = {
        invoke: window.fixtureInvoke,
        transformCallback: (handler) => { listeners.set(++nextId, handler); return nextId; },
      };
      window.velaRefreshFixture = () => listeners.forEach((handler) =>
        handler({ event: 'vela://changed', id: 0, payload: 2 }));
      window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
    });
    const origin = 'http://vela-fixture.test';
    const dist = path.resolve(__dirname, '../dist');
    await page.route('**/*', async (route) => {
      const url = new URL(route.request().url());
      if (url.origin !== origin) return route.abort();
      const target = path.resolve(dist, '.' + (url.pathname === '/' ? '/index.html' : url.pathname));
      if (!target.startsWith(dist + path.sep)) return route.abort();
      try {
        await readFile(target);
        await route.fulfill({ path: target });
      } catch {
        await route.fulfill({ status: 404, body: 'fixture asset not found' });
      }
    });
    await page.goto(origin);

    await page.getByRole('button', { name: /修复登录 Alpha/ }).click();
    await page.getByText('alpha-transcript', {exact: true}).waitFor();
    await page.getByText('+alpha-diff', {exact: true}).waitFor();
    await page.getByTitle('刷新 Diff').click();
    const search = page.getByRole('searchbox', { name: '搜索会话' });
    await page.getByRole('combobox', { name: '按仓库筛选会话' }).selectOption('b');
    await search.fill('AUTH 修复');
    await page.getByRole('button', { name: /修复登录 Beta/ }).waitFor();
    assert.equal(await page.getByRole('button', { name: /修复登录 Alpha/ }).count(), 0);
    await search.press('Enter');
    await page.getByRole('heading', { name: '修复登录 Beta' }).waitFor();
    assert.equal(await page.getByRole('button', { name: /修复登录 Beta/ }).getAttribute('aria-current'), 'true');
    assert.equal(await page.getByText('alpha-transcript', {exact: true}).count(), 0);
    assert.equal(await page.getByText('+alpha-diff', {exact: true}).count(), 0);
    for (let i = 0; i < 60 && betaEventCalls === 0; i++) await delay(20);
    assert(betaEventCalls >= 1, 'the first Beta transcript request used cursor 0');
    await page.evaluate(() => window.velaRefreshFixture());
    await page.getByText('beta-transcript', {exact: true}).waitFor();
    assert.deepEqual(calls.filter(([cmd, args]) => cmd === 'vela_events' && args.task === 't2')
      .slice(0, 2).map(([, args]) => args.cursor), [0, 0]);
    staleBetaEvents.resolve([event('t2', 99, 'discarded-beta-response')]);
    staleAlphaDiff.resolve(diff.replace('unique-change-1', 'discarded-alpha-diff'));
    await page.getByText('+unique-change-1', {exact: true}).waitFor();
    assert.equal(await page.getByText('discarded-beta-response', {exact: true}).count(), 0);
    assert.equal(await page.getByText('+discarded-alpha-diff', {exact: true}).count(), 0);
    console.log('PASS fast session switch isolates transcript cursor and late diff');
    await search.fill('does-not-exist');
    await page.getByText('没有匹配的会话').waitFor();
    await page.getByRole('button', { name: '清除筛选' }).click();
    await page.getByRole('button', { name: /修复登录 Alpha/ }).waitFor();
    await page.getByRole('heading', { name: '修复登录 Beta' }).waitFor();
    console.log('PASS session search, keyboard selection and empty-state reset');

    await page.getByRole('button', { name: '拒绝', exact: true }).press('Enter');
    assert.deepEqual(calls.filter(([cmd]) => cmd === 'vela_decide'), [
      ['vela_decide', { request: 'fixture-approval', choice: 'deny' }],
    ]);
    console.log('PASS keyboard activates the focused Deny button');

    const select = page.getByRole('combobox', { name: '跳转到改动文件' });
    await page.getByText('+unique-change-1', { exact: true }).waitFor();
    const diffSearch = page.getByRole('textbox', { name: '筛选改动文件' });
    await diffSearch.fill('second');
    await select.selectOption({ label: 'second.ts' });
    assert.equal(await page.getByText('+unique-change-1', { exact: true }).count(), 0);
    await page.getByText('+unique-change-2', { exact: true }).waitFor();
    await select.selectOption('');
    await page.getByText('+unique-change-1', { exact: true }).waitFor();
    await diffSearch.fill('absent');
    await page.getByText('没有匹配的文件', { exact: false }).waitFor();
    console.log('PASS Git diff file navigation, reset and empty state');

    betaDiffRace = true;
    await page.getByTitle('刷新 Diff').click();
    for (let i = 0; i < 60 && betaRaceCalls === 0; i++) await delay(20);
    assert.equal(betaRaceCalls, 1);
    await page.getByTitle('刷新 Diff').click();
    await page.getByText('+latest-diff', { exact: true }).waitFor();
    staleBetaDiff.resolve(diff.replace('unique-change-1', 'stale-diff'));
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    assert.equal(await page.getByText('+stale-diff', { exact: true }).count(), 0);
    await page.getByText('+latest-diff', { exact: true }).waitFor();
    console.log('PASS latest Git diff wins when two refreshes finish out of order');

    await page.getByRole('button', { name: '新建会话' }).click();
    await page.getByRole('combobox', { name: '项目', exact: true }).selectOption('b');
    const agent = page.getByRole('combobox', { name: 'Agent', exact: true });
    const launch = page.getByRole('button', { name: '开始会话' });
    await agent.selectOption('pending');
    await page.getByRole('textbox', { name: '任务描述' }).fill('启动验收任务');
    assert(await launch.isDisabled());
    assert.equal(calls.filter(([cmd]) => cmd === 'vela_create_task').length, 0);
    await agent.selectOption('extra');
    await page.getByRole('combobox', { name: '工作位置' }).selectOption('project');
    await page.getByRole('textbox', { name: '任务描述' }).fill('启动验收任务');
    await page.getByRole('button', { name: '开始会话' }).click();
    await page.getByRole('button', { name: '重试发送' }).click();
    await page.getByRole('heading', { name: '启动验收任务' }).waitFor();
    assert.deepEqual(calls.filter(([cmd]) => cmd === 'vela_create_task'), [
      ['vela_create_task', {repo: 'b', title: '启动验收任务', managed: false, engine: 'extra'}],
    ]);
    assert.deepEqual(calls.filter(([cmd]) => cmd === 'vela_prompt').map(([, args]) => args),
      Array(2).fill({task: 'created', text: '启动验收任务'}));
    assert.deepEqual(errors, []);
    console.log('PASS launch with chosen project/agent/location and retry without duplicate task');
  } finally {
    await browser.close();
  }
}
main().catch((error) => {console.error(error); process.exitCode = 1;});
