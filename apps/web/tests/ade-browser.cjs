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
  task('t3', 'a', 'NEEDS_YOU', 'verify/failing', '验收待处理'),
  task('t4', 'b', 'READY_FOR_REVIEW', 'review/ready', '等待审查'),
  task('t5', 'a', 'NEEDS_YOU', 'work/approval', '等待审批'),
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
    let clipboard = null;
    let rejectTaskList = false;
    let approvalDenied = false;
    let liveEngines = [...engines];
    let probeAttempts = 0;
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
        case 'vela_environment': return { home: 'C:/fixture/vela-home', environment: '', distros: [], disconnected: false, version: 'fixture' };
        case 'vela_repositories': return repos;
        case 'vela_tasks':
          if (rejectTaskList) throw new Error('fixture: task list unavailable');
          return liveTasks;
        case 'vela_engines': return liveEngines;
        case 'vela_add_engine':
          liveEngines = [...liveEngines, {...args, id:'saved-engine',status:'unverified',protocol:null,version:null,digest:'',reason:''}];
          return 'saved-engine';
        case 'vela_probe_engine': {
          if (++probeAttempts === 1) throw new Error('fixture: handshake unavailable');
          const index = liveEngines.findIndex((item) => item.id === args.id);
          assert(index >= 0);
          liveEngines[index] = {...liveEngines[index],status:'verified',protocol:1};
          return liveEngines[index];
        }
        case 'vela_memory_enabled': return false;
        case 'vela_memory': return '';
        case 'vela_policies': return [];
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
              { task: 't2', seq: 6, kind: 'task.state_changed', data: {nextState: 'NEEDS_YOU', reason: '等待批准'} },
              ...(approvalDenied ? [{task:'t2', seq:7, kind:'permission.decision', data:{reqId:'fixture-approval'}}] : []),
            ];
          }
          if (args.task === 't3') return [
            {task:'t3', seq:1, kind:'verify.result', data:{runId:'v1',stepIndex:0,stepName:'Fixture failing test',status:'failed'}},
            {task:'t3', seq:2, kind:'task.state_changed', data:{nextState:'NEEDS_YOU',reason:'验收失败'}},
          ];
          if (args.task === 't5') return [
            {task:'t5',seq:1,kind:'permission.request',data:{reqId:'second-approval',target:'approval-fixture-file',ruleName:'fixture',reason:'fixture only'}},
            {task:'t5',seq:2,kind:'task.state_changed',data:{nextState:'NEEDS_YOU',reason:'等待批准'}},
          ];
          return [];
        case 'vela_mcp_servers':
        case 'vela_mcp_templates': return [];
        case 'plugin:event|listen': return args.handler;
        case 'plugin:event|unlisten': return null;
        case 'vela_decide': approvalDenied = true; return null;
        case 'vela_create_task':
          liveTasks = [...liveTasks, task('created', args.repo, 'IDLE', 'main', args.title)];
          return 'created';
        case 'vela_prompt':
          if (failPrompt) { failPrompt = false; throw new Error('fixture: send failed'); }
          return null;
        default: throw new Error('Unexpected IPC ' + cmd);
      }
    });
    await page.exposeFunction('fixtureCopy', (value) => { clipboard = value; });
    await page.addInitScript(() => {
      Object.defineProperty(navigator, 'clipboard', {value: {writeText: window.fixtureCopy}, configurable: true});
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

    await page.getByRole('button', { name: /^修复登录 Alpha/ }).click();
    await page.getByText('alpha-transcript', {exact: true}).waitFor();
    await page.getByText('+alpha-diff', {exact: true}).waitFor();
    await page.getByTitle('刷新 Diff').click();
    const search = page.getByRole('searchbox', { name: '搜索会话' });
    await page.getByRole('combobox', { name: '按仓库筛选会话' }).selectOption('b');
    await search.fill('AUTH 修复');
    await page.getByRole('button', { name: /^修复登录 Beta/ }).waitFor();
    assert.equal(await page.getByRole('button', { name: /^修复登录 Alpha/ }).count(), 0);
    await search.press('Enter');
    await page.getByRole('heading', { name: '修复登录 Beta' }).waitFor();
    assert.equal(await page.getByRole('button', { name: /^修复登录 Beta/ }).getAttribute('aria-current'), 'true');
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
    await page.getByRole('button', { name: /^修复登录 Alpha/ }).waitFor();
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

    await page.getByRole('button', { name: '生成 PR 交付摘要' }).click();
    const summary = page.getByRole('textbox', { name: 'PR 交付摘要' });
    await summary.waitFor();
    const report = await summary.inputValue();
    assert.match(report, /本地改动：2 个文件/);
    assert.match(report, /远端 PR \x2f CI：未查询/);
    assert.doesNotMatch(report, /first\.ts|second\.ts|unique-change|latest-diff|C:\x2f|fixture-approval/);
    await page.getByRole('button', { name: '复制摘要', exact: true }).click();
    await page.getByText('已复制', {exact:true}).waitFor();
    assert.equal(clipboard, report);
    await page.getByRole('button', { name: '关闭摘要', exact: true }).click();
    console.log('PASS PR summary can be copied without raw diff, absolute paths or a claimed CI status');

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
    console.log('PASS launch with chosen project/agent/location and retry without duplicate task');

    await page.getByRole('combobox', {name:'会话分组'}).selectOption('project');
    const sidebar = page.locator('aside').first();
    await sidebar.getByText('需要你', {exact:true}).first().waitFor();
    await sidebar.getByRole('button', {name:'收藏：等待审查', exact:true}).click();
    await sidebar.getByRole('button', {name:'取消收藏：等待审查', exact:true}).waitFor();
    await page.reload();
    await sidebar.getByRole('button', {name:'取消收藏：等待审查', exact:true}).waitFor();
    console.log('PASS project grouping retains urgent sessions and favorites persist across reload');

    const openInbox = () => sidebar.getByRole('button', {name:/待办收件箱/}).click();
    await openInbox();
    const inbox = page.getByRole('dialog', {name:'待办收件箱'});
    await inbox.getByRole('button', {name:/验收待处理.*验收失败/}).click();
    await inbox.waitFor({state:'hidden'});
    await page.getByRole('heading', {name:'验收待处理'}).waitFor();
    assert.equal(await page.getByRole('tab', {name:'验收',exact:true}).getAttribute('aria-selected'), 'true');
    await page.getByText('Fixture failing test', {exact:true}).first().waitFor();

    await openInbox();
    await inbox.getByRole('button', {name:/等待审查.*待审查/}).click();
    await page.getByRole('heading', {name:'等待审查',exact:true}).waitFor();
    assert.equal(await page.getByRole('tab', {name:'审查',exact:true}).getAttribute('aria-selected'), 'true');
    await openInbox();
    await inbox.getByRole('button', {name:/等待审批.*待审批/}).click();
    await page.getByRole('heading', {name:'等待审批',exact:true}).waitFor();
    await page.getByText('approval-fixture-file', {exact:true}).waitFor();
    assert.equal(calls.filter(([cmd]) => cmd === 'vela_decide').length, 1);

    rejectTaskList = true;
    await openInbox();
    await page.evaluate(() => window.velaRefreshFixture());
    await inbox.getByText('暂时无法读取待办。').waitFor();
    assert.equal(await inbox.getByText('当前没有待处理的会话。').count(), 0);
    console.log('PASS inbox routes failed verification and review, never acts for the user or misreports an unavailable list as empty');

    rejectTaskList = false;
    await page.keyboard.press('Escape');
    await inbox.waitFor({state:'hidden'});
    await sidebar.getByRole('button', {name:'设置',exact:true}).click();
    const settings = page.getByRole('dialog',{name:'设置'});
    const executable = String.raw`C:\Program Files\Fixture ACP\agent.exe`;
    const argv = ['--workspace', String.raw`C:\Work Space\project`, '"literal quote"', ''];
    await settings.getByRole('textbox',{name:'引擎名称'}).fill('Fixture Engine');
    await settings.getByRole('textbox',{name:'可执行文件'}).fill(executable);
    for (const [index, arg] of argv.entries()) {
      await settings.getByRole('button',{name:'添加一个参数',exact:true}).click();
      await settings.getByRole('textbox',{name:'参数 '+(index+1),exact:true}).fill(arg);
    }
    await settings.getByRole('button',{name:'添加配置',exact:true}).click();
    const probe = settings.getByRole('button',{name:'探测 Fixture Engine',exact:true});
    await probe.waitFor();
    assert.deepEqual(calls.filter(([cmd]) => cmd === 'vela_add_engine'), [
      ['vela_add_engine', {name:'Fixture Engine',command:executable,args:argv}],
    ]);
    assert.equal(calls.filter(([cmd]) => cmd === 'vela_probe_engine').length, 0);
    await probe.click();
    await settings.getByText(/未收到探测结果/).waitFor();
    await probe.click();
    await settings.getByText('探测通过。',{exact:true}).waitFor();
    assert.deepEqual(calls.filter(([cmd]) => cmd === 'vela_probe_engine'), Array(2).fill(['vela_probe_engine',{id:'saved-engine'}]));
    assert.equal(calls.filter(([cmd]) => cmd === 'vela_add_engine').length, 1);
    console.log('PASS ACP configuration preserves exact Windows argv, and retry probes the existing engine');
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
}
main().catch((error) => {console.error(error); process.exitCode = 1;});
