// Build first. Run with VELA_PLAYWRIGHT_MODULE pointing to an installed Playwright.
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { setTimeout: delay } = require('node:timers/promises');
const path = require('node:path');
const { readFile } = require('node:fs/promises');
const evidenceImages = require('../src/lib/evidence-preview.fixtures.json');
const historicalArtifacts = ['old.txt','safe.html',...Object.keys(evidenceImages).map((ext) => 'fixture.' + ext),'bad.png'];
const { chromium } = require(process.env.VELA_PLAYWRIGHT_MODULE || 'playwright');

const repo = (id, name) => ({ id, name, root: 'C:/fixture/' + name, trusted: 'hash-' + id, isGit: true });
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

const personalReads = ['vela_memory_enabled','vela_memory_status','vela_memory','vela_memory_candidate',
  'vela_skills','vela_preview_skill','vela_preview_skill_install'];

function personalFixture() {
  const events = new Map();
  const emit = (task,kind,data) => {
    if (!events.has(task)) events.set(task,[]);
    const rows = events.get(task);
    return rows.push({task,seq:rows.length+1,kind,data});
  };
  const memory = {personal:'个人偏好',a:'项目甲',b:'项目乙',p1:'项目甲'};
  const layer = ({task,project}) => project ? task : 'personal';
  const enabled = new Set();
  const candidates = new Map();
  events.set('p1',[]);
  const suggest = (task,turnId,text) => {
    candidates.set(task+':'+turnId,text);
    emit(task,'memory.suggested',{turnId});
  };
  const store = (task,project,expected,content) => {
    const key = layer({task,project});
    if (!enabled.has(task)) throw '当前会话记忆已关闭';
    if (memory[key] !== expected) throw '记忆已在别处修改，请重新加载';
    if (Buffer.byteLength(content)>16384) throw '记忆索引不能超过 16 KiB';
    memory[key] = content;
  };
  const skills = [];
  const review = {name:'review',description:'审查改动',version:'2.1',source:'local',
    path:'skills/review/SKILL.md',valid:true,globalEnabled:true,externalOnly:false,disableModelInvocation:false};
  const preview = {name:'review',source:'local',version:'2.1',digest:'ab'.repeat(32),
    files:['SKILL.md','references/check.md']};
  const installPreview = (target,name='review') => ({...preview,name,target,
    destination:`C:/Users/${'long-profile-'.repeat(12)}/.${target}/skills/${name}`});
  const overrides = new Map();
  const trusted = new Set();
  const installed = new Set();
  const held = new Map();
  const failures = new Map();
  const key = (cmd,args) => cmd+':'+String(args?.task ?? 'null')+':'+String(args?.target ?? args?.name ?? '');
  const wait = async (cmd,args) => {
    const entry = held.get(key(cmd,args));
    if (!entry) return;
    held.delete(key(cmd,args));
    entry.requested.resolve();
    await entry.release.promise;
  };
  const ipc = {
    vela_memory_enabled: ({task}) => enabled.has(task),
    vela_set_memory: ({task,enabled:on}) => {
      if (on) enabled.add(task);
      else {
        enabled.delete(task);
        for (const key of candidates.keys()) if (key.startsWith(task+':')) candidates.delete(key);
      }
      emit(task,'memory.switch',{enabled:on});
    },
    vela_memory_status: (args) => {
      const text = memory[layer(args)] ?? '';
      const bytes = Buffer.byteLength(text);
      const location = (args.project ? `projects/${args.task}/` : '')+'memory/INDEX.md';
      return {location,bytes,entries:bytes>16384 ? null : text.split('\n').filter(line=>line.trim()).length,
        warning:bytes>=12288,oversized:bytes>16384};
    },
    vela_memory: (args) => {
      const text = memory[layer(args)] ?? '';
      if (Buffer.byteLength(text)>16384) throw '记忆超过 16 KiB';
      return text;
    },
    vela_save_memory: ({task,project,expected,content}) => store(task,project,expected,content),
    vela_memory_candidate: ({task,turn}) => candidates.get(task+':'+turn) ?? null,
    vela_resolve_memory_candidate: ({task,turn,save}) => {
      const key = task+':'+turn;
      if (!candidates.has(key)) throw '记忆建议已失效';
      if (save) store(task,save.project,save.expected,save.expected+'\n'+save.text);
      candidates.delete(key);
      emit(task,'memory.resolved',{turnId:turn,saved:!!save});
    },
    vela_skills: ({task}) => skills.map((item) => {
      const overrideEnabled = overrides.get(task) ?? null;
      const rows = events.get(task) ?? [];
      const activations = rows.filter(row=>row.kind==='skill.activated' && row.data.name===item.name);
      const activationSeqs = new Set(activations.map(row=>row.seq));
      const feedback = rows.filter(row=>row.kind==='skill.feedback' && activationSeqs.has(row.data.activation));
      return {...item,overrideEnabled,enabled:overrideEnabled ?? item.globalEnabled,
        trusted:item.valid && !item.externalOnly && trusted.has(task),
        reason:item.reason ?? (item.externalOnly || (item.valid && trusted.has(task)) ? null : '当前仓库未信任此技能'),
        triggers:activations.length,feedbackCount:feedback.length,
        usefulCount:feedback.filter(row=>row.data.useful).length};
    }),
    vela_generate_skill: () => {
      if (!skills.some(item=>item.name==='vela')) {
        skills.push({...review,name:'vela',path:'skills/vela/SKILL.md',externalOnly:true});
      }
    },
    vela_set_skill_enabled: ({task,name,enabled}) => {
      if (task === null) skills.find(item=>item.name===name).globalEnabled = enabled;
      else overrides.set(task,enabled);
    },
    vela_preview_skill: () => preview,
    vela_trust_skill: ({task,digest}) => {
      if (digest === null) trusted.delete(task);
      else if (digest === preview.digest) trusted.add(task);
      else throw '技能内容已变化，请重新预览';
    },
    vela_preview_skill_install: ({name,target}) => installPreview(target,name),
    vela_install_skill: ({task,preview:confirmed}) => {
      const item = skills.find(candidate=>candidate.name===confirmed.name);
      assert(item && (item.externalOnly || trusted.has(task)));
      assert.deepEqual(confirmed,installPreview(confirmed.target,confirmed.name));
      if (installed.has(confirmed.target)) return 'alreadyInstalled';
      installed.add(confirmed.target);
      return 'installed';
    },
    vela_skill_feedback: ({task,activation,useful}) => {
      const rows = events.get(task);
      assert(rows.some(row=>row.seq===activation && row.kind==='skill.activated'));
      if (rows.some(row=>row.kind==='skill.feedback' && row.data.activation===activation)) throw '已经反馈过';
      emit(task,'skill.feedback',{activation,useful});
    },
  };
  const invoke = async (cmd,args) => {
    const failure = failures.get(key(cmd,args));
    if (failure) {
      failures.delete(key(cmd,args));
      throw failure;
    }
    await wait(cmd,args);
    return ipc[cmd](args);
  };
  return {ipc,invoke,events,emit,memory,suggest,skills,review,preview,installPreview,enabled,
    hold: (cmd,task,extra='') => {
      const entry = {requested:Promise.withResolvers(),release:Promise.withResolvers()};
      held.set(cmd+':'+String(task)+':'+extra,entry);
      return entry;
    },
    fail: (cmd,task,message,extra='') => failures.set(cmd+':'+String(task)+':'+extra,message)};
}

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
    const personal = personalFixture();
    const errors = [];
    page.on('pageerror', (error) => errors.push(error.message));
    const overviewRows = Array.from({length: 1000}, (_, i) => ({task:'overview-0', seq:i+1, kind:'tool.call', data:{}}));
    overviewRows.push({task:'overview-0', seq:1010, kind:'kernel.usage', data:{input:123, output:0}});
    const firstOverview = Promise.withResolvers();
    let holdOverview = true;
    let liveTasks = Array.from({length: 13}, (_, i) => task('overview-'+i, 'a', 'WORKING', 'main', '概览测试 '+i));
    let checkpointFixture = null;
    const integrationPreflightReplies = [];
    let lifecycleReply = null;
    let lifecycleTaskRead = null;
    let alphaQueueEvents = null;
    let holdAlphaQueueReply = null;
    let failPrompt = true;
    let clipboard = null;
    let environmentHome = 'C:/fixture/vela-home';
    let activeEnvironment = '';
    let portCopyFailure = false;
    let holdPortCopy = false;
    const oldPortCopy = Promise.withResolvers();
    const oldGraphReply = Promise.withResolvers();
    let holdGraphReply = false;
    const testGraph = (nodes) => {
      if (process.env.VELA_GRAPH_CHECKER) {
        const result = JSON.parse(execFileSync(process.env.VELA_GRAPH_CHECKER, [], {
          input: JSON.stringify(nodes), encoding: 'utf8', timeout: 5000,
        }));
        if (result.error) throw result.error;
        return result.preview;
      }
      // The JS fallback is an IPC fixture; CI requires the Rust adapter.
      assert.deepEqual(nodes.map((node) => node.id), ['task-1','task-2','task-3']);
      assert.deepEqual(nodes[1].dependsOn, ['task-1']);
      if (nodes[0].dependsOn.includes('task-2')) throw '任务依赖存在循环';
      return {layers:[['task-1','task-3'],['task-2']]};
    };
    let delayedRecovery = null;
    let failedRecovery = false;
    const recoveryCommand = 'vela_preview_scheduler_recovery';
    const statusRows = (...entries) => entries.map(([id, status]) => ({id,status}));
    const expectedRecovery = {
      interruptedNode: 'task-1',
      beforeRestart: statusRows(['task-1','running'],['task-2','awaiting_dependencies'],['task-3','ready']),
      afterRestart: statusRows(['task-1','unreconciled'],['task-2','blocked'],['task-3','ready']),
      readyAfterRestart: ['task-3'],
    };
    const testRecovery = (nodes) => {
      assert.deepEqual(nodes.map(({id, dependsOn}) => [id,dependsOn]), [
        ['task-1',[]],['task-2',['task-1']],['task-3',[]],
      ]);
      if (!process.env.VELA_GRAPH_CHECKER) return expectedRecovery;
      const result = JSON.parse(execFileSync(process.env.VELA_GRAPH_CHECKER, ['scheduler-recovery'], {
        input: JSON.stringify(nodes), encoding: 'utf8', timeout: 5000,
      }));
      if (result.error) throw result.error;
      assert.equal(result.preview.interruptedNode,expectedRecovery.interruptedNode);
      assert.deepEqual(result.preview.readyAfterRestart,expectedRecovery.readyAfterRestart);
      for (const when of ['beforeRestart','afterRestart']) {
        assert.deepEqual([...result.preview[when]].sort((a,b) => a.id.localeCompare(b.id)),expectedRecovery[when]);
      }
      return result.preview;
    };
    let rejectTaskList = false;
    let environmentDisconnected = false;
    let approvalDenied = false;
    let decideKernel;
    let liveEngines = [...engines];
    let probeAttempts = 0;
    let terminalTask = null;
    let changeInlineFixture = false;
    let terminalFrame = 0;
    let useLegacyTerminal = false;
    let batch = null;
    let createAttempts = 0;
    let failNextCreate = false;
    let failNextEffort = false;
    const slowOldEvidence = Promise.withResolvers();
    let holdOldEvidence = true;
    const livePr = 'https://github.com/jack-oliver-123/vela/pull/25';
    const emptyPr = 'https://github.com/jack-oliver-123/vela/pull/26';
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
      if ((cmd === 'vela_events' || cmd === 'vela_events_tail') && args.task.startsWith('overview-')) {
        if (args.task !== 'overview-0') return [];
        const rows = overviewRows.filter(row => row.seq > args.cursor);
        const page = cmd === 'vela_events' ? rows.slice(0, args.limit) : rows.slice(-args.limit);
        return holdOverview ? firstOverview.promise.then(() => page) : page;
      }
      if (Object.hasOwn(personal.ipc,cmd)) return personal.invoke(cmd,args);
      switch (cmd) {
        case 'vela_environment': return { home: environmentHome, environment: activeEnvironment, generation: 0, distros: [], disconnected: environmentDisconnected, version: 'fixture' };
        case 'vela_verification_batch': {
          const action = args.action;
          if (action.kind === 'read') return batch;
          if (action.kind === 'start') {
            assert.equal(action.parallel, 2);
            assert.deepEqual(action.nodes.map(n => [n.id, n.dependsOn]), [['batch-a', []], ['batch-b', ['batch-a']]]);
            batch = {runId:'run',revision:3,phase:'settled',steps:[['batch-a','failed'],['batch-b','blocked']]};
          } else {
            assert.deepEqual(action, {kind:'retry',run:'run',revision:3,node:'batch-a'});
            batch = {runId:'run',revision:8,phase:'settled',steps:[['batch-a','succeeded'],['batch-b','succeeded']]};
          }
          return batch;
        }
        case 'vela_snapshot': {
          if (rejectTaskList) throw new Error('fixture: task list unavailable');
          const snapshot = {
            environment: { home: environmentHome, environment: activeEnvironment, generation: 0, distros: [], disconnected: environmentDisconnected, version: 'fixture' },
            repositories: repos,
            tasks: liveTasks.map((item) => ({...item, terminal_open: item.id === terminalTask})),
            engines: liveEngines,
            mcpServers: [],
            mcpTemplates: [],
          };
          if (!lifecycleTaskRead) return snapshot;
          const pending = lifecycleTaskRead;
          lifecycleTaskRead = null;
          pending.requested.resolve();
          return pending.release.promise.then(({error} = {}) => {
            if (error) throw new Error(error);
            return snapshot;
          });
        }
        case 'vela_repositories': return repos;
        case 'vela_tasks': {
          if (rejectTaskList) throw new Error('fixture: task list unavailable');
          const snapshot = liveTasks.map((item) => ({...item, terminal_open: item.id === terminalTask}));
          if (!lifecycleTaskRead) return snapshot;
          const pending = lifecycleTaskRead;
          lifecycleTaskRead = null;
          pending.requested.resolve();
          return pending.release.promise.then(({error} = {}) => {
            if (error) throw new Error(error);
            return snapshot;
          });
        }
        case 'vela_sleep':
        case 'vela_wake': {
          assert(lifecycleReply,'unexpected extra lifecycle command');
          const pending = lifecycleReply;
          lifecycleReply = null;
          assert.equal(cmd,pending.command);
          assert.deepEqual(args,{task:'t4'});
          pending.requested.resolve();
          return pending.release.promise.then(({error,state,slot}) => {
            if (error) throw new Error(error);
            liveTasks = liveTasks.map((item) => item.id === args.task ? {...item,state,slot} : item);
            return null;
          });
        }
        case 'vela_engines': return liveEngines;
        case 'vela_providers': return [];
        case 'vela_default_model':
        case 'vela_task_model': return null;
        case 'vela_set_default_model':
        case 'vela_set_task_model':
        case 'vela_set_task_reasoning_effort':
          if (failNextEffort) { failNextEffort = false; throw new Error('fixture: effort save failed'); }
          return null;
        case 'vela_set_provider_api_key':
        case 'vela_save_provider':
        case 'vela_delete_provider':
        case 'vela_create_preset_provider':
        case 'vela_test_provider':
        case 'vela_sync_providers': return null;
        case 'vela_task_reasoning_effort': return null;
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
        case 'vela_policies': return [];
        case 'vela_merge_queue': return {
          repo: args.repo, target: 'main', targetHead: '1234567', merging: null,
          targetCommits: [{sha:'1111111',subject:'init'},{sha:'1234567',subject:'base'}],
          entries: [
            {task:'t1',title:'修复登录 Alpha',active:true,branch:'auth/alpha',head:'a'.repeat(40),
             base:'1234567',baseIndex:1,commits:[{sha:'aaaaaaa',subject:'修复登录'}],
             commitCount:1,additions:12,deletions:3,status:'queued',conflictFiles:[],position:1,lane:1},
            {task:null,title:null,active:false,branch:'auth/archive',head:'b'.repeat(40),
             base:'1111111',baseIndex:0,commits:[{sha:'bbbbbbb',subject:'归档提交'}],
             commitCount:1,additions:4,deletions:1,status:'merged',conflictFiles:[],position:null,lane:2},
          ],
          message: null,
        };
        case 'vela_merge_queue_enqueue':
        case 'vela_merge_queue_dequeue':
        case 'vela_merge_queue_run': return null;
        case 'vela_preview': return ['hash-' + args.repo, '{}'];
        case 'vela_local_branch_refs': return ['refs/heads/main','refs/heads/release'];
        case 'vela_preview_task_graph':
          if (holdGraphReply) { holdGraphReply = false; return oldGraphReply.promise.then(() => testGraph(args.nodes)); }
          return testGraph(args.nodes);
        case recoveryCommand: {
          if (failedRecovery) { failedRecovery = false; throw '演练测试：恢复失败'; }
          if (!delayedRecovery) return testRecovery(args.nodes);
          const reply = delayedRecovery;
          delayedRecovery = null;
          reply.requested.resolve();
          return reply.resume.promise.then(() => testRecovery(args.nodes));
        }
        case 'vela_preview_commit': {
          if (!checkpointFixture || args.task !== 't4') return {task:args.task,diff,head:'a'.repeat(40),tree:'b'.repeat(40)};
          const next = checkpointFixture.previews.shift();
          assert(next,'unexpected t4 commit preview');
          if (next.wait) {
            next.wait.requested.resolve();
            return next.wait.release.promise.then(() => next.value);
          }
          return next.value;
        }
        case 'vela_checkpoint': {
          assert(checkpointFixture && args.task === 't4');
          if (!args.restore) {
            checkpointFixture.working = checkpointFixture.afterCreate;
            return 'checkpoint-created';
          }
          if (checkpointFixture.rejectRestore) {
            checkpointFixture.rejectRestore = false;
            throw new Error('fixture: 检查点恢复被拒绝');
          }
          checkpointFixture.working = checkpointFixture.afterRestore;
          return 'checkpoint-restored';
        }
        case 'vela_commit': {
          assert(checkpointFixture);
          assert.deepEqual(args,{preview:checkpointFixture.freshPreview,message:'验收提交草稿'});
          checkpointFixture.working = '';
          return 'f'.repeat(40);
        }
        case 'vela_diff':
          if (args.task==='t4' && checkpointFixture) {
            const held = checkpointFixture.holdDiff;
            const value = checkpointFixture.working;
            if (!held) return value;
            checkpointFixture.holdDiff = null;
            held.requested.resolve();
            return held.release.promise.then(() => value);
          }
          if (args.task==='t4' && changeInlineFixture) return diff.replace('unique-change-1','refreshed-unique');
          if (args.task === 't2' && betaDiffRace) {
            return ++betaRaceCalls === 1 ? staleBetaDiff.promise : diff.replace('unique-change-1', 'latest-diff');
          }
          if (args.task !== 't1') return diff;
          if (++alphaDiffCalls > 1) return staleAlphaDiff.promise;
          return diff.replace('unique-change-1', 'alpha-diff');
        case 'vela_revision': return 1;
        case 'vela_integration_preflight': {
          assert.deepEqual(args,{task:'t4'});
          const reply = integrationPreflightReplies.shift();
          assert(reply,'no explicit integration preflight reply expected');
          const result = () => {
            if (reply.error) throw new Error(reply.error);
            return reply.value;
          };
          if (!reply.wait) return result();
          reply.wait.requested.resolve();
          return reply.wait.release.promise.then(result);
        }
        case 'vela_github_pr_checks':
          if (args.url === livePr) return {
            number:25,title:'Published fixture',state:'merged',head:'e9a5b72241a6c06cc8d03b6ed129b62e6a92681a',
            checks:[{name:'native-windows',state:'success'}],truncated:false,
          };
          if (args.url === emptyPr) return {
            number:26,title:'Awaiting checks',state:'open',head:'a'.repeat(40),checks:[],truncated:false,
          };
          throw '未找到公开记录；请确认链接和仓库可见性。';
        case 'vela_terminal_open': terminalTask = args.task; terminalFrame = 0; return 123;
        case 'vela_terminal_close': terminalTask = null; return true;
        case 'vela_terminal_write': return null;
        case 'vela_terminal_resize': return null;
        case 'vela_terminal_frame':
          if (useLegacyTerminal) throw 'Command vela_terminal_frame not found';
          if (++terminalFrame >= 2 && terminalFrame <= 4) throw new Error('fixture: temporary terminal snapshot error');
          return {version:1,rows:[[{text:terminalFrame===1?'frame one':'frame two',fg:[12,34,56],bold:true}]]};
        case 'vela_terminal_snapshot': return 'legacy screen';
        case 'vela_events':
          if (personal.events.has(args.task)) return personal.events.get(args.task).filter(item=>item.seq>args.cursor).slice(0, args.limit ?? 1000);
          if (args.task === 't1' && alphaQueueEvents !== null) {
            const rows = alphaQueueEvents.filter((item) => item.seq > args.cursor).slice(0, args.limit ?? 1000);
            if (holdAlphaQueueReply) {
              const held = holdAlphaQueueReply;
              holdAlphaQueueReply = null;
              held.requested.resolve();
              return held.release.promise.then(() => rows);
            }
            return rows;
          }
          if (args.task === 'mru-failed') throw new Error('fixture: recent session transcript unavailable');
          if (args.cursor !== 0) return [];
          if (args.task === 'mru-first' || args.task === 'mru-second') {
            return [event(args.task, 1, 'transcript ' + args.task)];
          }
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
            {task:'t3',seq:1,kind:'verify.result',data:{runId:'old',stepIndex:0,stepName:'Historical result',status:'passed',artifactPaths:historicalArtifacts}},
            {task:'t3',seq:2,kind:'verify.result',data:{runId:'v1',stepIndex:0,stepName:'Fixture failing test',status:'timeout'}},
            {task:'t3',seq:3,kind:'verify.result',data:{runId:'v1',stepIndex:1,stepName:'Fixture missing file',status:'passed',artifactPaths:['missing.txt']}},
            {task:'t3',seq:4,kind:'task.state_changed',data:{nextState:'NEEDS_YOU',reason:'验收失败'}},
          ];
          if (args.task === 't5') return [
            {task:'t5',seq:1,kind:'permission.request',data:{reqId:'second-approval',target:'approval-fixture-file',ruleName:'fixture',reason:'fixture only'}},
            {task:'t5',seq:2,kind:'task.state_changed',data:{nextState:'NEEDS_YOU',reason:'等待批准'}},
          ];
          return [];
        case 'vela_evidence_index': {
          const names = args.runId === 'old' ? historicalArtifacts : ['missing.txt'];
          const entries = names.map((name) => ({
            run:args.runId,step:args.step,name,size:1,
            kind:name.endsWith('.txt')?'log':name.endsWith('.html')?'report':'image',
          }));
          if (args.runId === 'old' && holdOldEvidence) {
            holdOldEvidence = false;
            return slowOldEvidence.promise.then(() => entries);
          }
          return entries;
        }
        case 'vela_evidence':
          if (args.name === 'missing.txt') throw '已登记文件不存在';
          if (args.name === 'bad.png') return Buffer.from([137,80,78,71,13,10,26,10,1]).toString('base64');
          if (args.name === 'old.txt') return Buffer.from('historical-file-body 中文','utf8').toString('base64');
          if (args.name === 'safe.html') return Buffer.from('<script>window.evidenceFixtureExecuted=true</script>').toString('base64');
          return evidenceImages[args.name.split('.').at(-1)];
        case 'vela_mcp_servers':
        case 'vela_mcp_templates': return [];
        case 'plugin:event|listen': return args.handler;
        case 'plugin:event|unlisten': return null;
        case 'vela_pending_approval': return null;
        case 'vela_decide':
          if (decideKernel) return decideKernel(args);
          approvalDenied = true;
          return null;
        case 'vela_decide_builtin_chat': return decideKernel(args);
        case 'vela_create_task': {
          if (failNextCreate) { failNextCreate = false; throw '创建暂时失败'; }
          const id = ++createAttempts === 1 ? 'created' : 'created-' + createAttempts;
          liveTasks = [...liveTasks, task(id, args.repo, 'IDLE', 'main', args.title)];
          return id;
        }
        case 'vela_queue': return null;
        case 'vela_steer': return null;
        case 'vela_stop': return null;
        case 'vela_prompt':
          if (failPrompt) { failPrompt = false; throw new Error('fixture: send failed'); }
          return null;
        default: throw new Error('Unexpected IPC ' + cmd);
      }
    });
    await page.exposeFunction('fixtureCopy', (value) => {
      if (portCopyFailure) throw new Error('clipboard unavailable');
      clipboard = value;
      if (holdPortCopy) return oldPortCopy.promise;
    });
    await page.addInitScript((personalReads) => {
      window.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
        supportsFiber: true,
        inject: () => 1,
        onCommitFiberRoot(_id, root) {
          const counts = window.velaRenderCounts;
          if (!counts) return;
          function visit(fiber) {
            for (let node = fiber; node; node = node.sibling) {
              if (node.type === 'aside' && node.memoizedProps['aria-label'] === '会话列表') {
                if (counts.lastSidebar !== node.memoizedProps) counts.sidebar++;
                counts.lastSidebar = node.memoizedProps;
              }
              if (node.type === 'textarea' && node.memoizedProps['aria-label'] === '消息草稿') {
                if (counts.lastComposer !== node.memoizedProps) counts.composer++;
                counts.lastComposer = node.memoizedProps;
              }
              visit(node.child);
            }
          }
          visit(root.current.child);
        },
      };
      window.velaPersonalReplies = {};
      Object.defineProperty(navigator, 'clipboard', {value: {writeText: window.fixtureCopy}, configurable: true});
      const listeners = new Map();
      let nextId = 0;
      window.__TAURI_INTERNALS__ = {
        invoke: async (cmd, args) => {
          try {
            return await window.fixtureInvoke(cmd, args);
          } finally {
            if (personalReads.includes(cmd)) {
              const key = cmd+':'+args.task;
              window.velaPersonalReplies[key] = (window.velaPersonalReplies[key] || 0) + 1;
            }
            if (cmd === 'vela_preview_scheduler_recovery') {
              window.velaRecoveryFixtureReplies = (window.velaRecoveryFixtureReplies || 0) + 1;
            }
            if (cmd === 'vela_events' && args.task === 't1') {
              window.velaAlphaEventReplies = (window.velaAlphaEventReplies || 0) + 1;
            }
            if (cmd === 'vela_integration_preflight') {
              window.velaIntegrationFixtureReplies = (window.velaIntegrationFixtureReplies || 0) + 1;
            }
            if (cmd === 'vela_preview_commit' && args.task === 't4') {
              window.velaCheckpointPreviewReplies = (window.velaCheckpointPreviewReplies || 0) + 1;
            }
            if (cmd === 'vela_sleep' || cmd === 'vela_wake') {
              window.velaLifecycleReplies = (window.velaLifecycleReplies || 0) + 1;
            }
          }
        },
        transformCallback: (handler) => { listeners.set(++nextId, handler); return nextId; },
      };
      window.velaRefreshFixture = () => listeners.forEach((handler) =>
        handler({ event: 'vela://changed', id: 0, payload: 2 }));
      window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
    },personalReads);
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

    // Helpers aligned with the current single-sidebar shell.
    const sidebar = page.locator('aside[aria-label="会话列表"]');
    const ensureSidebarOpen = async () => {
      const expand = page.getByRole('button', { name: '展开侧栏', exact: true });
      if (await expand.isVisible().catch(() => false)) {
        await expand.click();
        await page.waitForFunction(() => document.querySelector('aside[aria-label="会话列表"]')?.getAttribute('data-collapsed') === 'false');
      }
    };
    const ensureReviewOpen = async () => {
      const toggle = page.getByRole('button', { name: '审查面板', exact: true });
      if ((await toggle.getAttribute('aria-expanded')) === 'false') {
        await toggle.click();
        await page.getByRole('tab', { name: 'Diff', exact: true }).waitFor();
      }
    };
    const openReviewAction = async (name) => {
      await ensureReviewOpen();
      await page.getByRole('button', { name: '更多审查操作', exact: true }).click();
      await page.getByRole('dialog', { name: '审查操作' }).getByRole('button', { name, exact: true }).click();
    };
    const selectHomeRepoAndBranch = async ({ repoName, managed = true, branchLabel }) => {
      await page.getByRole('button', { name: '仓库与分支', exact: true }).click();
      const pop = page.getByRole('dialog', { name: '仓库与分支' });
      await pop.getByRole('tab', { name: managed ? '隔离工作树' : '项目目录', exact: true }).click();
      if (repoName) {
        await pop.getByRole('button', { name: repoName, exact: true }).click();
      }
      if (managed && branchLabel) {
        if (!(await pop.isVisible().catch(() => false))) {
          await page.getByRole('button', { name: '仓库与分支', exact: true }).click();
        }
        await pop.getByRole('button', { name: branchLabel, exact: true }).click();
      }
      if (await pop.isVisible().catch(() => false)) {
        await page.keyboard.press('Escape');
        await pop.waitFor({ state: 'hidden' });
      }
    };
    const selectHomeEngine = async (engineLabel) => {
      await page.getByRole('button', { name: '选择引擎', exact: true }).click();
      await page.getByRole('dialog', { name: '选择引擎' }).getByRole('button', { name: engineLabel, exact: true }).click();
    };
    const openHomePlusAction = async (label) => {
      await page.getByRole('button', { name: '更多操作', exact: true }).click();
      await page.getByRole('dialog', { name: '更多操作' }).getByRole('button', { name: label, exact: true }).click();
    };
    const clickSession = async (nameRe) => {
      await ensureSidebarOpen();
      await sidebar.getByRole('button', { name: nameRe }).click();
    };
    const openSettingsFromSidebar = async () => {
      await ensureSidebarOpen();
      await sidebar.getByRole('button', { name: '设置', exact: true }).click();
    };
    const opener = page.locator('header').first().getByRole('button', { name: '快速切换', exact: true });
    const palette = page.getByRole('dialog', { name: '快速切换' });
    const quick = palette.getByRole('combobox', { name: '查找会话或操作' });

    await sidebar.getByText('概览测试 0', {exact:true}).waitFor();
    await page.getByRole('button', {name:'运行概览', exact:true}).click({force:true});
    const overview = page.getByRole('complementary', {name:'运行概览'});
    const overviewCursors = () => calls.filter(([,args]) => args?.task === 'overview-0').map(([,args]) => args.cursor);
    for (let i = 0; i < 5; i++) {
      await page.evaluate(() => window.velaRefreshFixture());
      await delay(50);
    }
    const pendingCursors = overviewCursors();
    holdOverview = false;
    firstOverview.resolve();
    await overview.getByText('载入中…').waitFor({state:'hidden'});
    assert.deepEqual({pendingCursors, latest: (await overview.innerText()).includes('123 token')},
      {pendingCursors:[0], latest:true});
    await overview.getByText('已统计 12 / 13 个会话').waitFor();
    await overview.getByText(/仅统计最近 1000 条记录/).waitFor();
    overviewRows.push({task:'overview-0', seq:1020, kind:'kernel.usage', data:{input:1, output:0}});
    await page.evaluate(() => window.velaRefreshFixture());
    await overview.getByText('124 token', {exact:true}).first().waitFor();
    assert(overviewCursors().slice(1).every(cursor => cursor >= 1010));
    await page.keyboard.press('Escape');
    await overview.waitFor({state:'hidden'});
    liveTasks = [...tasks];
    await page.evaluate(() => window.velaRefreshFixture());
    console.log('PASS overview shows latest usage, discloses sampling and coalesces refreshes');

    await clickSession(/^修复登录 Alpha/);
    await page.getByText('alpha-transcript', {exact: true}).waitFor();
    await ensureReviewOpen();
    await page.getByText('+alpha-diff', {exact: true}).waitFor();
    await page.getByRole('button', { name: '刷新 Diff', exact: true }).click();

    await opener.click();
    await palette.waitFor();
    await palette.getByRole('button', { name: '需要你', exact: true }).click();
    await quick.fill('AUTH 修复');
    await palette.getByRole('listbox', { name: '快速切换结果' }).getByRole('option').filter({ hasText: '修复登录 Beta' }).waitFor();
    assert.equal(await palette.getByRole('listbox', { name: '快速切换结果' }).getByRole('option').filter({ hasText: '修复登录 Alpha' }).count(), 0);
    await quick.press('Enter');
    await palette.waitFor({ state: 'hidden' });
    await page.getByRole('heading', { name: '修复登录 Beta' }).waitFor();
    await ensureSidebarOpen();
    assert.equal(await sidebar.getByRole('button', { name: /^修复登录 Beta/ }).getAttribute('aria-current'), 'true');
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

    await clickSession(/^等待审查/);
    const effortSelect = page.getByRole('combobox', { name: '思考强度' });
    await effortSelect.waitFor();
    assert.equal(await effortSelect.inputValue(), '');
    failNextEffort = true;
    await effortSelect.selectOption('high');
    await page.getByText('思考强度未保存', {exact: true}).waitFor();
    assert.equal(await effortSelect.inputValue(), '');
    assert.deepEqual(errors, []);
    await clickSession(/^修复登录 Beta/);
    console.log('PASS reasoning effort save failure rolls back visibly without throwing');

    await opener.click();
    await palette.waitFor();
    await quick.fill('does-not-exist');
    await palette.getByText('无匹配结果').waitFor();
    await page.keyboard.press('Escape');
    await palette.waitFor({ state: 'hidden' });
    await page.getByRole('heading', { name: '修复登录 Beta' }).waitFor();
    console.log('PASS session search, keyboard selection and empty-state reset');

    await page.getByRole('button', { name: '拒绝', exact: true }).press('Enter');
    assert.deepEqual(calls.filter(([cmd]) => cmd === 'vela_decide'), [
      ['vela_decide', { request: 'fixture-approval', choice: 'deny' }],
    ]);
    console.log('PASS keyboard activates the focused Deny button');

    await ensureReviewOpen();
    await page.getByText('+unique-change-1', { exact: true }).waitFor();
    const fileBtn = page.getByRole('button', { name: '切换改动文件', exact: true });
    const filePop = page.getByRole('dialog', { name: '改动文件' });
    const diffSearch = filePop.getByRole('textbox', { name: '筛选改动文件' });
    await fileBtn.click();
    await diffSearch.fill('second');
    await filePop.getByRole('button', { name: /second\.ts/ }).click();
    await filePop.waitFor({ state: 'hidden' });
    assert.equal(await page.getByText('+unique-change-1', { exact: true }).count(), 0);
    await page.getByText('+unique-change-2', { exact: true }).waitFor();
    await fileBtn.click();
    await diffSearch.fill('');
    await filePop.getByRole('button', { name: /^全部文件/ }).click();
    await page.getByText('+unique-change-1', { exact: true }).waitFor();
    await fileBtn.click();
    await diffSearch.fill('absent');
    await filePop.getByText('没有匹配的文件', { exact: false }).waitFor();
    await page.keyboard.press('Escape');
    await filePop.waitFor({ state: 'hidden' });
    console.log('PASS Git diff file navigation, reset and empty state');

    betaDiffRace = true;
    await page.getByRole('button', { name: '刷新 Diff', exact: true }).click();
    for (let i = 0; i < 60 && betaRaceCalls === 0; i++) await delay(20);
    assert.equal(betaRaceCalls, 1);
    await page.getByRole('button', { name: '刷新 Diff', exact: true }).click();
    await page.getByText('+latest-diff', { exact: true }).waitFor();
    staleBetaDiff.resolve(diff.replace('unique-change-1', 'stale-diff'));
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    assert.equal(await page.getByText('+stale-diff', { exact: true }).count(), 0);
    await page.getByText('+latest-diff', { exact: true }).waitFor();
    console.log('PASS latest Git diff wins when two refreshes finish out of order');

    await openReviewAction('PR 交付摘要');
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
    await openReviewAction('PR 交付摘要');
    console.log('PASS PR summary can be copied without raw diff, absolute paths or a claimed CI status');

    await page.getByRole('button', { name: '新建会话', exact: true }).click();
    await selectHomeRepoAndBranch({ repoName: 'Beta', managed: false });
    const launch = page.getByRole('button', { name: '开始会话', exact: true });
    await selectHomeEngine('Unchecked Agent');
    await page.getByRole('textbox', { name: '任务描述' }).fill('启动验收任务');
    assert(await launch.isDisabled());
    assert.equal(calls.filter(([cmd]) => cmd === 'vela_create_task').length, 0);
    await selectHomeEngine('Other Agent');
    await page.getByRole('textbox', { name: '任务描述' }).fill('启动验收任务');
    await launch.click();
    await page.getByRole('button', { name: '重试发送' }).click();
    await page.getByRole('heading', { name: '启动验收任务' }).waitFor();
    assert.deepEqual(calls.filter(([cmd]) => cmd === 'vela_create_task'), [
      ['vela_create_task', {repo: 'b', title: '启动验收任务', managed: false, engine: 'extra'}],
    ]);
    assert.deepEqual(calls.filter(([cmd]) => cmd === 'vela_prompt').map(([, args]) => args),
      Array(2).fill({task: 'created', text: '启动验收任务'}));
    console.log('PASS launch with chosen project/agent/location and retry without duplicate task');

    await ensureSidebarOpen();
    await sidebar.getByText('需要你', {exact:true}).first().waitFor();
    await sidebar.getByRole('button', {name:'收藏：等待审查', exact:true}).click();
    await sidebar.getByRole('button', {name:'取消收藏：等待审查', exact:true}).waitFor();
    await page.reload();
    await sidebar.getByRole('button', {name:'取消收藏：等待审查', exact:true}).waitFor();
    console.log('PASS project grouping retains urgent sessions and favorites persist across reload');

    // Agents 模式的「需要你」「收藏」常驻挂载：分组从空变为非空不得改变 hook 数量。
    await sidebar.getByRole('tab', { name: 'Agents' }).click();
    await sidebar.getByRole('button', {name:'取消收藏：等待审查', exact:true}).click();
    await sidebar.getByRole('button', {name:'收藏：等待审查', exact:true}).waitFor();
    await sidebar.getByRole('button', {name:'收藏：等待审查', exact:true}).click();
    await sidebar.getByRole('button', {name:'取消收藏：等待审查', exact:true}).waitFor();
    assert.deepEqual(errors, []);
    await sidebar.getByRole('tab', { name: 'Vela' }).click();
    console.log('PASS Agents sidebar survives empty-to-nonempty group transitions');

    const openInbox = async () => {
      await ensureSidebarOpen();
      await sidebar.getByRole('button', {name:/待办收件箱/}).click();
    };
    await openInbox();
    const inbox = page.getByRole('dialog', {name:'待办收件箱'});
    await inbox.getByRole('button', {name:/验收待处理.*验收失败/}).click();
    await inbox.waitFor({state:'hidden'});
    await page.getByRole('heading', {name:'验收待处理'}).waitFor();
    assert.equal(await page.getByRole('tab', {name:/^Verify/}).getAttribute('aria-selected'), 'true');
    await page.getByText('Fixture failing test', {exact:true}).first().waitFor();
    const verification = page.getByRole('tabpanel',{name:/^Verify/});
    const oldRunBtn = verification.getByRole('button',{name:/#1 · /});
    const latestRunBtn = verification.getByRole('button',{name:/#2 · /});
    await oldRunBtn.waitFor();
    await verification.getByText('超时',{exact:true}).waitFor().catch(() => {});
    assert.equal(await verification.getByText('Historical result',{exact:true}).count(),0);
    assert.equal(await verification.getByRole('button',{name:'查看 1 项证据',exact:true}).count(),1);
    assert.equal(calls.filter(([cmd]) => cmd.startsWith('vela_evidence')).length,0);
    await oldRunBtn.click();
    await verification.getByRole('button',{name:`查看 ${historicalArtifacts.length} 项证据`,exact:true}).click();
    for (let i=0; i<60 && !calls.some(([cmd,args]) => cmd==='vela_evidence_index' && args.runId==='old'); i++) await delay(20);
    await latestRunBtn.click();
    slowOldEvidence.resolve();
    await verification.getByRole('button',{name:'查看 1 项证据',exact:true}).click();
    const evidence = verification.getByRole('region',{name:'验收证据',exact:true});
    await evidence.getByRole('button',{name:'missing.txt',exact:true}).click();
    await evidence.getByRole('alert').getByText(/已登记文件不存在/).waitFor();
    assert.equal(await evidence.getByRole('button',{name:'old.txt',exact:true}).count(),0);
    await oldRunBtn.click();
    await verification.getByRole('button',{name:`查看 ${historicalArtifacts.length} 项证据`,exact:true}).click();
    await evidence.getByRole('button',{name:'old.txt',exact:true}).click();
    await evidence.getByText('historical-file-body 中文',{exact:true}).waitFor();
    for (const ext of Object.keys(evidenceImages)) {
      const name = 'fixture.' + ext;
      await evidence.getByRole('button',{name,exact:true}).click();
      await evidence.getByRole('img',{name,exact:true}).waitFor();
      await page.waitForFunction((alt)=>Array.from(document.images).some(
        (img)=>img.alt===alt && img.complete && img.naturalWidth===2),name);
    }
    await evidence.getByRole('button',{name:'safe.html',exact:true}).click();
    await evidence.getByText('<script>window.evidenceFixtureExecuted=true</script>',{exact:true}).waitFor();
    assert.equal(await page.evaluate(() => window.evidenceFixtureExecuted),undefined);
    await evidence.getByRole('button',{name:'bad.png',exact:true}).click();
    await evidence.getByText('图片无法解码。',{exact:true}).waitFor();
    console.log('PASS real base64 payload decodes UTF-8 and five raster formats, keeps HTML inert and reports a corrupt image');
    console.log('PASS Verify history separates runs, ignores delayed results and reports missing files without querying empty steps');

    await openInbox();
    await inbox.getByRole('button', {name:/等待审查.*待审查/}).click();
    await page.getByRole('heading', {name:'等待审查',exact:true}).waitFor();
    assert.equal(await page.getByRole('tab', {name:'Diff',exact:true}).getAttribute('aria-selected'), 'true');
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
    await openSettingsFromSidebar();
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

    await settings.getByRole('tab',{name:'引擎'}).focus();
    await page.keyboard.press('Control+k');
    assert.equal(await palette.count(), 0);
    await page.keyboard.press('Escape');
    await settings.waitFor({state:'hidden'});

    const approvalButton = page.getByRole('button',{name:'拒绝',exact:true});
    await approvalButton.focus();
    await page.keyboard.press('Control+k');
    assert.equal(await palette.count(), 0);

    await opener.focus();
    await page.keyboard.press('Control+k');
    await palette.waitFor();
    assert(await quick.evaluate((input) => document.activeElement === input));
    assert.equal(await palette.getByRole('listbox',{name:'快速切换结果'}).getByRole('option',{selected:true}).textContent().then(v=>v.includes('当前')), true, 'current session is the default selection');
    await quick.fill('auth');
    assert.equal(await palette.getByRole('listbox',{name:'快速切换结果'}).getByRole('option',{selected:true}).textContent().then(v=>v.includes('Beta')), true);
    await quick.press('ArrowDown');
    assert.equal(await palette.getByRole('listbox',{name:'快速切换结果'}).getByRole('option',{selected:true}).textContent().then(v=>v.includes('Alpha')), true);
    await palette.getByRole('button',{name:'需要你',exact:true}).click();
    assert.equal(await palette.getByRole('listbox',{name:'快速切换结果'}).getByRole('option').count(), 1);
    assert(await quick.evaluate((input) => document.activeElement === input), 'state filters keep keyboard focus in the search box');
    await quick.dispatchEvent('keydown',{key:'Enter',bubbles:true,isComposing:true});
    assert(await palette.isVisible());
    await quick.press('Escape');
    await palette.waitFor({state:'hidden'});
    await page.waitForFunction(() => document.activeElement?.getAttribute('aria-label') === '快速切换');

    await opener.click();
    await quick.fill('Alpha verify');
    await quick.press('Enter');
    await palette.waitFor({state:'hidden'});
    await page.getByRole('heading',{name:'验收待处理',exact:true}).waitFor();
    assert.equal(calls.filter(([cmd]) => cmd === 'vela_decide').length, 1);
    console.log('PASS quick switch global shortcut, state filtering, focus return, IME protection and task routing');
    await ensureReviewOpen();
    await page.getByRole('tab',{name:'Diff',exact:true}).click();
    await openReviewAction('PR 交付摘要');
    await page.getByText('GitHub PR / CI',{exact:true}).click();
    const prInput = page.getByRole('textbox',{name:'GitHub PR 链接'});
    await prInput.fill(livePr);
    assert.equal(calls.filter(([cmd]) => cmd === 'vela_github_pr_checks').length, 0);
    await page.getByRole('button',{name:'查询 PR / CI',exact:true}).click();
    await page.getByLabel('GitHub 查询结果').getByText('native-windows · 通过',{exact:true}).waitFor();
    await prInput.fill(emptyPr);
    await page.getByRole('button',{name:'查询 PR / CI',exact:true}).click();
    await page.getByText('暂无 CI 检查',{exact:true}).waitFor();
    const missingPr = livePr.replace('/25','/999');
    await prInput.fill(missingPr);
    await page.getByRole('button',{name:'查询 PR / CI',exact:true}).click();
    await page.getByText('未找到公开记录；请确认链接和仓库可见性。',{exact:true}).waitFor();
    assert.deepEqual(calls.filter(([cmd]) => cmd === 'vela_github_pr_checks').map(([, args]) => args),
      [{url:livePr},{url:emptyPr},{url:missingPr}]);
    await openReviewAction('PR 交付摘要');
    console.log('PASS explicit read-only GitHub PR/CI action distinguishes results, empty checks and failure');

    await page.getByRole('tab',{name:'Shell',exact:true}).click();
    await page.getByRole('button',{name:'打开终端',exact:true}).click();
    const terminal = page.getByRole('textbox',{name:'终端输入'});
    await terminal.waitFor();
    await page.getByRole('status').filter({hasText:'fixture: temporary terminal snapshot error'}).waitFor();
    await terminal.focus();
    await page.keyboard.type('echo');
    await page.keyboard.press('ArrowUp');
    await page.keyboard.press('Control+c');
    await page.keyboard.press('Enter');
    const cdp = await page.context().newCDPSession(page);
    await cdp.send('Input.imeSetComposition',{text:'测',selectionStart:1,selectionEnd:1});
    await cdp.send('Input.insertText',{text:'测试'});
    await cdp.detach();
    const paste = (text) => terminal.evaluate((el, value) => {
      const clipboardData = new DataTransfer();
      clipboardData.setData('text/plain',value);
      el.dispatchEvent(new ClipboardEvent('paste',{clipboardData,bubbles:true,cancelable:true}));
    },text);
    await paste(' single line');
    for (let i = 0; i < 60 && calls.filter(([cmd]) => cmd === 'vela_terminal_write').length < 9; i++) await delay(20);
    await paste('first\nsecond');
    await page.getByText('终端不会直接发送多行内容，请逐行粘贴或输入。',{exact:true}).waitFor();
    const drop = (text) => terminal.evaluate((el, value) => {
      const dataTransfer = new DataTransfer();
      dataTransfer.setData('text/plain',value);
      el.dispatchEvent(new DragEvent('dragover',{dataTransfer,bubbles:true,cancelable:true}));
      el.dispatchEvent(new DragEvent('drop',{dataTransfer,bubbles:true,cancelable:true}));
    },text);
    await drop('dragged\nlines');
    await page.getByText('终端不会直接发送多行内容，请逐行粘贴或输入。',{exact:true}).waitFor();
    await drop(' dropped');
    for (let i = 0; i < 60 && calls.filter(([cmd]) => cmd === 'vela_terminal_write').length < 10; i++) await delay(20);
    const styledFrame = page.getByTestId('terminal-snapshot').getByText('frame two',{exact:true});
    await styledFrame.waitFor();
    assert.equal(await styledFrame.evaluate((span) => getComputedStyle(span).color),'rgb(12, 34, 56)');
    assert.equal(await styledFrame.evaluate((span) => getComputedStyle(span).fontWeight),'700');
    assert.equal(calls.filter(([cmd])=>cmd==='vela_terminal_snapshot').length,0,
      'a real read error should remain visible, not be hidden by plain fallback');
    await page.getByRole('tab',{name:/^Verify/}).click();
    assert.equal(calls.filter(([cmd]) => cmd==='vela_terminal_close').length,0);
    useLegacyTerminal = true;
    await page.getByRole('tab',{name:'Shell',exact:true}).click();
    await page.getByTestId('terminal-snapshot').getByText('legacy screen',{exact:true}).waitFor();
    assert(calls.some(([cmd])=>cmd==='vela_terminal_snapshot'));
    console.log('PASS structured terminal color and fallback for an older shell, distinct from real frame errors');
    await page.getByRole('button',{name:'关闭终端',exact:true}).click();
    await page.getByRole('button',{name:'打开终端',exact:true}).waitFor();
    {
      const opens = calls.filter(([cmd])=>cmd==='vela_terminal_open');
      assert.equal(opens.length,1);
      assert.equal(opens[0][1].task,'t3');
      assert(Number.isInteger(opens[0][1].rows) && opens[0][1].rows >= 2 && opens[0][1].rows <= 500);
      assert(Number.isInteger(opens[0][1].cols) && opens[0][1].cols >= 2 && opens[0][1].cols <= 500);
      // The pane is far narrower than 120 columns; the measured size must
      // reach ConPTY through resize instead of staying at the old 30x120.
      const resizes = calls.filter(([cmd])=>cmd==='vela_terminal_resize');
      assert(resizes.length >= 1,'terminal size should sync to the container');
      assert(resizes.every(([,x])=>x.task==='t3' && x.cols >= 2 && x.cols < 120 && x.rows >= 2));
    }
    assert.deepEqual(calls.filter(([cmd])=>cmd==='vela_terminal_write').map(([,x])=>x.data),
      ['e','c','h','o','\x1b[A','\x03','\r','测试',' single line',' dropped']);
    assert.deepEqual(calls.filter(([cmd])=>cmd==='vela_terminal_close'),[['vela_terminal_close',{task:'t3',reason:'用户关闭'}]]);
    console.log('PASS terminal forwards realtime input and IME exactly once, recovers snapshots, and explicitly closes');
    {
      await page.getByRole('button',{name:'新建会话',exact:true}).click();
      await selectHomeRepoAndBranch({ managed: true, branchLabel: 'release' });
      await page.getByRole('textbox',{name:'任务描述',exact:true}).fill('从发布分支开始');
      await page.getByRole('button',{name:'开始会话',exact:true}).click();
      await page.getByRole('heading',{name:'从发布分支开始',exact:true}).waitFor();
      assert.equal(calls.filter(([cmd]) => cmd === 'vela_local_branch_refs').length >= 1, true);
      const [, basePayload] = calls.filter(([cmd]) => cmd === 'vela_create_task').at(-1);
      assert.equal(basePayload.baseRef, 'refs/heads/release');
      assert.equal(basePayload.managed, true);
      assert(!calls.some(([cmd]) => cmd === 'vela_review_action'));
      console.log('PASS Git base reaches managed-task IPC unchanged');
    }
    const reviewSession = sidebar.getByRole('button',{name:/^等待审查/});
    await clickSession(/^等待审查/);
    await page.getByRole('heading',{name:'等待审查', exact:true}).waitFor();
    await ensureReviewOpen();
    const reviewReads = new Set([
      'vela_snapshot','vela_environment','vela_repositories','vela_tasks','vela_engines','vela_revision',
      'vela_events','vela_diff','vela_preview_commit',...personalReads,'vela_policies','vela_pending_approval',
      'vela_mcp_servers','vela_mcp_templates','plugin:event|listen','plugin:event|unlisten',
      'vela_providers','vela_default_model','vela_task_model','vela_task_reasoning_effort',
    ]);
    const reviewCallsBefore = calls.length;
    const reviewComposer = page.getByRole('textbox',{name:'消息草稿',exact:true});
    await reviewComposer.fill('原有审查消息草稿');
    const dialog = page.getByRole('dialog',{name:'行审查草稿'});
    const comment = dialog.getByRole('textbox',{name:'审查评论'});
    const save = dialog.getByRole('button',{name:'保存评论',exact:true});
    const drafts = () => openReviewAction('审查草稿');
    const closeDrafts = async () => { await page.keyboard.press('Escape'); await dialog.waitFor({state:'hidden'}); };
    await page.getByRole('button',{name:'评论 first.ts 旧行 1',exact:true}).waitFor();
    await page.getByRole('button',{name:'评论 first.ts 新行 1',exact:true}).click();
    await comment.fill('第一行建议');
    await save.click();
    await dialog.getByText('已保存草稿。').waitFor();
    await dialog.getByRole('button',{name:'编辑评论',exact:true}).click();
    await comment.fill('更新了建议');
    await save.click();
    await dialog.getByRole('button',{name:'复制审查反馈',exact:true}).click();
    await dialog.getByText('已复制审查反馈。').waitFor();
    assert.equal(clipboard, 'first.ts 新行 1\n  更新了建议');
    assert(!clipboard.includes('unique-change-1'));

    const prepareReviewMessage = dialog.getByRole('button',{name:'预览到消息草稿',exact:true});
    const reviewMessagePreview = dialog.getByRole('textbox',{name:'审查消息预览',exact:true});
    const applyReviewMessage = dialog.getByRole('button',{name:'放入当前消息草稿',exact:true});
    const expectedReviewMessage = '行审查反馈\n\nfirst.ts 新行 1\n  更新了建议';
    const previewReviewMessage = async () => {
      await prepareReviewMessage.click();
      await reviewMessagePreview.waitFor();
      assert.equal(await reviewMessagePreview.inputValue(),expectedReviewMessage);
      assert(await reviewMessagePreview.evaluate((el) => el.readOnly));
    };
    await previewReviewMessage();
    assert(await applyReviewMessage.isDisabled(),'an existing message draft needs explicit append');
    await closeDrafts();
    assert.equal(await reviewComposer.inputValue(),'原有审查消息草稿');

    await drafts();
    await previewReviewMessage();
    await dialog.getByRole('button',{name:'编辑评论',exact:true}).click();
    await comment.fill('再次调整');
    await save.click();
    await dialog.getByText('审查草稿或消息已变化，请重新预览。',{exact:true}).waitFor();
    assert.equal(await reviewMessagePreview.count(),0,'editing feedback invalidates the prior preview');
    assert(await applyReviewMessage.count() === 0 || await applyReviewMessage.isDisabled());
    await dialog.getByRole('button',{name:'编辑评论',exact:true}).click();
    await comment.fill('更新了建议');
    await save.click();
    await previewReviewMessage();
    await dialog.getByRole('checkbox',{name:'追加到现有消息草稿',exact:true}).check();
    await applyReviewMessage.click();
    await dialog.waitFor({state:'hidden'});
    assert.match(await reviewComposer.inputValue(),/^原有审查消息草稿\n+行审查反馈\n\nfirst\.ts 新行 1\n  更新了建议$/);
    await page.getByText('已加入审查反馈，尚未发送。',{exact:true}).waitFor();
    const undoReview = page.getByRole('button',{name:'撤销审查附加',exact:true});
    await undoReview.click();
    assert.equal(await reviewComposer.inputValue(),'原有审查消息草稿');
    await drafts();
    await previewReviewMessage();
    await dialog.getByRole('checkbox',{name:'追加到现有消息草稿',exact:true}).check();
    await applyReviewMessage.click();
    await dialog.waitFor({state:'hidden'});
    await undoReview.waitFor();
    await reviewComposer.fill('原有审查消息草稿：新的手动编辑');
    await undoReview.waitFor({state:'hidden'});
    assert.equal(await reviewComposer.inputValue(),'原有审查消息草稿：新的手动编辑');
    await reviewComposer.fill('原有审查消息草稿');
    await openReviewAction('预览提交');
    await page.getByPlaceholder('提交说明').waitFor();
    assert.equal(await page.getByRole('button',{name:/发送给 Agent/}).count(),0);
    await page.getByRole('button',{name:'取消',exact:true}).click();
    await page.getByRole('button',{name:/发送给 Agent/}).waitFor();

    await clickSession(/^验收待处理/);
    await page.getByRole('heading',{name:'验收待处理',exact:true}).waitFor();
    assert.equal(await reviewComposer.inputValue(),'');
    await reviewComposer.fill('另一任务的原稿');
    await drafts();
    await dialog.getByText('还没有草稿。可从差异中的某一行开始。').waitFor();
    await closeDrafts();
    await clickSession(/^等待审查/);
    await page.getByRole('heading',{name:'等待审查',exact:true}).waitFor();
    assert.equal(await reviewComposer.inputValue(),'原有审查消息草稿');
    changeInlineFixture = true;
    await page.getByRole('button',{name:'刷新 Diff',exact:true}).click();
    await page.getByText('+refreshed-unique',{exact:true}).waitFor();
    await drafts();
    await dialog.getByText('锚点已过期',{exact:true}).waitFor();
    assert(await dialog.getByRole('button',{name:'复制审查反馈',exact:true}).isDisabled());
    assert(await prepareReviewMessage.isDisabled(),'an outdated anchor cannot prepare an Agent message');
    await dialog.getByRole('button',{name:'删除评论',exact:true}).click();
    await dialog.getByText('已删除草稿。').waitFor();
    console.log('PASS inline working diff review draft, edit, clipboard, task and preview isolation, stale anchor and delete');
    await closeDrafts();
    assert.equal(await reviewComposer.inputValue(),'原有审查消息草稿');
    await clickSession(/^验收待处理/);
    await page.getByRole('heading',{name:'验收待处理',exact:true}).waitFor();
    assert.equal(await reviewComposer.inputValue(),'另一任务的原稿');
    assert.deepEqual(calls.slice(reviewCallsBefore).filter(([name]) => !reviewReads.has(name)),[],
      'staging review feedback must not prompt/queue/steer an Agent or trigger any delivery mutation');
    console.log('PASS inline review message requires a current preview and explicit append, cancels/undoes safely, isolates composers and never sends');
    await page.getByRole('button',{name:'新建会话',exact:true}).click();
    const normalDraft = page.getByRole('textbox',{name:'任务描述',exact:true});
    await normalDraft.fill('原草稿');
    await selectHomeRepoAndBranch({ managed: true, branchLabel: 'release' });
    const priorStarts = calls.filter(([name]) => ['vela_create_task','vela_prompt'].includes(name)).length;
    const planStarts = () => calls.filter(([name]) => ['vela_create_task','vela_prompt'].includes(name)).slice(priorStarts);
    await openHomePlusAction('任务计划');
    await page.getByRole('textbox',{name:'执行步骤'}).fill('未应用草稿');
    await page.getByRole('textbox',{name:'执行步骤'}).press('Enter');
    await page.keyboard.press('Escape');
    assert.equal(await normalDraft.inputValue(),'原草稿');
    assert.deepEqual(planStarts(),[]);
    const expectedPlan = '修复导出\n\n执行步骤：\n1. 检查报错\n2. 跑测试\n\n验收条件：\n- CSV 可下载';
    const editPlan = async () => {
      await openHomePlusAction('任务计划');
      await page.getByRole('textbox',{name:'任务目标'}).fill('修复导出');
      await page.getByRole('textbox',{name:'执行步骤'}).fill('检查报错\n跑测试');
      await page.getByRole('textbox',{name:'验收条件'}).fill('CSV 可下载');
      await page.getByRole('button',{name:'审阅计划'}).click();
      assert.equal(await page.getByLabel('完整计划消息').textContent(),expectedPlan);
      await page.getByRole('button',{name:'应用计划'}).click();
      await page.getByText('已应用任务计划').waitFor();
    };
    await editPlan();
    assert.deepEqual(planStarts(),[]);
    await page.getByRole('button',{name:'移除',exact:true}).click();
    assert.equal(await normalDraft.inputValue(),'原草稿');
    await editPlan();
    failNextCreate = true;
    await page.getByRole('button',{name:'开始会话',exact:true}).click();
    await page.getByText('创建暂时失败',{exact:false}).waitFor();
    assert.equal(await page.getByLabel('待发送的任务计划').textContent(),expectedPlan);
    assert.equal(planStarts().length,1);
    await page.getByRole('button',{name:'开始会话',exact:true}).click();
    await page.getByRole('heading',{name:/^修复导出/}).waitFor();
    const applied = planStarts();
    assert.equal(applied.length,3);
    assert.equal(applied[1][1].baseRef,'refs/heads/release');
    assert.equal(applied[2][0],'vela_prompt');
    assert.equal(applied[2][1].text,expectedPlan);
    console.log('PASS plan review and cancel send nothing, creation failure preserves it, explicit launch sends exactly what was reviewed');
    const runCallsBeforeGraph = calls.filter(([name]) => ['vela_create_task','vela_prompt','vela_decide'].includes(name)).length;
    await page.getByRole('button',{name:'新建会话',exact:true}).click();
    const openGraph = () => openHomePlusAction('多 Agent 任务图');
    const originalProjectLabel = (await page.getByRole('button', { name: '仓库与分支', exact: true }).textContent()).includes('Beta') ? 'Beta' : 'Alpha';
    const otherProjectLabel = originalProjectLabel === 'Alpha' ? 'Beta' : 'Alpha';
    await openGraph();
    const graph = page.getByRole('dialog',{name:'团队依赖计划',exact:true});
    const graphTitle = (n) => graph.getByRole('textbox',{name:'任务 '+n+' 标题',exact:true});
    const graphRole = (n) => graph.getByRole('textbox',{name:'任务 '+n+' 角色',exact:true});
    const addNode = graph.getByRole('button',{name:'添加任务',exact:true});
    const validateGraph = graph.getByRole('button',{name:'校验计划',exact:true});
    const copyGraph = graph.getByRole('button',{name:'复制已校验计划',exact:true});
    const layers = graph.getByRole('region',{name:'执行分层',exact:true});
    await graphTitle(1).fill('实现仓库接口');
    await graphRole(1).fill('开发');
    await addNode.click();
    await graphTitle(2).fill('接口验收');
    await graphRole(2).fill('验收');
    await addNode.click();
    await graphTitle(3).fill('整理发布说明');
    await graph.getByLabel('选择任务 2 的依赖').click();
    await graph.getByRole('checkbox',{name:'任务 2 依赖任务 1',exact:true}).check();
    assert(await copyGraph.isDisabled());
    const recovery = graph.getByRole('button',{name:'演练调度恢复',exact:true});
    const recoveryRegion = graph.getByRole('region',{name:'离线调度恢复演练',exact:true});
    const recovered = recoveryRegion.getByText(/^模拟中断：/);
    assert.equal(await recovery.count() === 0 || await recovery.isDisabled(),true,'unverified drafts cannot rehearse');
    assert.equal(await recovered.count(),0);
    const graphReadOnlyStart = calls.length;

    holdGraphReply = true;
    await validateGraph.click();
    await graphRole(1).fill('实现者');
    oldGraphReply.resolve();
    assert.equal(await layers.count(),0);
    assert(await copyGraph.isDisabled());
    await validateGraph.click();
    await layers.getByText('第 1 层 · 可并行安排',{exact:true}).waitFor();
    await layers.getByText('第 2 层',{exact:true}).waitFor();
    await layers.getByText('等待：实现仓库接口',{exact:true}).waitFor();

    const beginDelayedRehearsal = async () => {
      const completed = await page.evaluate(() => window.velaRecoveryFixtureReplies || 0);
      const reply = {requested:Promise.withResolvers(),resume:Promise.withResolvers()};
      delayedRecovery = reply;
      await recovery.click();
      await Promise.race([
        reply.requested.promise,
        delay(5000, null, {ref:false}).then(() => { throw new Error('rehearsal IPC did not arrive'); }),
      ]);
      assert(await recoveryRegion.getByRole('button',{name:'正在演练…',exact:true}).isDisabled());
      return async () => {
        reply.resume.resolve();
        await page.waitForFunction((n) => window.velaRecoveryFixtureReplies > n,completed);
        // Allow the IPC Promise continuation and the following React commit to run.
        await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
      };
    };
    const replyAfterEdit = await beginDelayedRehearsal();
    await graphRole(1).fill('实现者（改稿）');
    assert.equal(await recovered.count(),0);
    assert.equal(await recovery.count() === 0 || await recovery.isDisabled(),true);
    await graphRole(1).fill('实现者');
    await validateGraph.click();
    await layers.getByText('第 2 层',{exact:true}).waitFor();
    // Deliver the old response after the new graph passes validation, when it
    // would be visibly rendered if the generation guard were missing.
    await replyAfterEdit();
    assert.equal(await recovered.count(),0);

    failedRecovery = true;
    await recovery.click();
    await graph.getByRole('alert').filter({hasText:/演练测试：恢复失败/}).waitFor();
    assert.equal(await recovered.count(),0);
    await recovery.click();
    await recoveryRegion.getByRole('heading',{name:'离线调度恢复演练',exact:true}).waitFor();
    await recoveryRegion.getByText('模拟中断：实现仓库接口',{exact:true}).waitFor();
    await recoveryRegion.getByText('实现仓库接口：运行中（模拟） → 待对账（模拟）',{exact:true}).waitFor();
    await recoveryRegion.getByText('接口验收：等待依赖 → 已阻塞',{exact:true}).waitFor();
    await recoveryRegion.getByText('整理发布说明：可安排',{exact:true}).waitFor();
    await recoveryRegion.getByText('恢复后可安排（模拟）：整理发布说明',{exact:true}).waitFor();
    await recoveryRegion.getByText(/不会启动 Agent 或真实任务/).waitFor();
    const replyAfterSwitch = await beginDelayedRehearsal();
    await graph.getByRole('button',{name:'保存本地草稿',exact:true}).click();
    await graph.getByText('草稿已保存到此设备。',{exact:true}).waitFor();
    await page.keyboard.press('Escape');
    await graph.waitFor({state:'hidden'});
    await selectHomeRepoAndBranch({ repoName: otherProjectLabel, managed: true });
    await openGraph();
    await replyAfterSwitch();
    assert.equal(await recovered.count(),0);
    assert.equal(await graphTitle(1).inputValue(),'');
    await page.keyboard.press('Escape');
    await graph.waitFor({state:'hidden'});
    await selectHomeRepoAndBranch({ repoName: originalProjectLabel, managed: true });
    await openGraph();
    assert.equal(await graphTitle(1).inputValue(),'实现仓库接口');
    assert.equal(await recovered.count(),0);
    await validateGraph.click();
    await layers.getByText('第 2 层',{exact:true}).waitFor();
    const readOnlyCommands = new Set([
      'vela_snapshot','vela_environment','vela_repositories','vela_tasks','vela_engines',...personalReads,
      'vela_policies','vela_revision','vela_preview','vela_local_branch_refs','vela_preview_task_graph',
      recoveryCommand,'plugin:event|listen','plugin:event|unlisten',
      'vela_providers','vela_default_model','vela_task_model','vela_task_reasoning_effort',
    ]);
    assert.deepEqual(calls.slice(graphReadOnlyStart).filter(([cmd]) => !readOnlyCommands.has(cmd)),[],
      'the rehearsal does not create a task/worktree, prompt an agent, or otherwise mutate Vela state');
    console.log('PASS offline recovery rehearsal uses ' + (process.env.VELA_GRAPH_CHECKER?'real Rust/SQLite':'IPC fixture')
      + ', handles errors, ignores stale results, isolates projects and sends no mutation IPC');

    await copyGraph.click();
    await graph.getByText('已复制校验后的计划。',{exact:true}).waitFor();
    assert.match(clipboard,/接口验收/);
    assert.match(clipboard,/实现者/);
    const openTransfer = () => graph.getByText('导入 / 导出 JSON',{exact:true}).click();
    const transferInput = graph.getByRole('textbox',{name:'待导入的草稿 JSON',exact:true});
    const transferPreview = graph.getByRole('button',{name:'预览导入',exact:true});
    await openTransfer();
    await graph.getByRole('button',{name:'导出草稿 JSON',exact:true}).click();
    const transfer = JSON.parse(await graph.getByRole('textbox',{name:'导出的草稿 JSON',exact:true}).inputValue());
    assert.equal(transfer.version,1);
    assert.deepEqual(transfer.nodes[1].dependsOn,['task-1']);
    await transferInput.fill('{broken');
    await transferPreview.click();
    await graph.getByRole('alert').getByText(/不是有效的 JSON/).waitFor();
    assert.equal(await graphTitle(2).inputValue(),'接口验收');
    assert(await copyGraph.isEnabled());

    await graph.getByLabel('选择任务 1 的依赖').click();
    await graph.getByRole('checkbox',{name:'任务 1 依赖任务 2',exact:true}).check();
    assert(await copyGraph.isDisabled());
    await validateGraph.click();
    await graph.getByRole('alert').filter({hasText:/循环/}).waitFor();
    await graph.getByRole('checkbox',{name:'任务 1 依赖任务 2',exact:true}).uncheck();
    await graph.getByRole('button',{name:'保存本地草稿',exact:true}).click();
    await graph.getByText('草稿已保存到此设备。',{exact:true}).waitFor();
    await page.reload();
    await openGraph();
    assert.equal(await graphTitle(2).inputValue(),'接口验收');
    await graph.getByLabel('选择任务 2 的依赖').click();
    assert(await graph.getByRole('checkbox',{name:'任务 2 依赖任务 1',exact:true}).isChecked());
    assert(await copyGraph.isDisabled());
    await openTransfer();
    const graphReadsBeforeImport = calls.filter(([name]) => name === 'vela_preview_task_graph').length;
    transfer.nodes[1].title = '从其他工作区导入';
    await transferInput.fill(JSON.stringify(transfer));
    await transferPreview.click();
    await graph.getByRole('region',{name:'导入预览',exact:true}).getByText('从其他工作区导入',{exact:false}).waitFor();
    assert.equal(await graphTitle(2).inputValue(),'接口验收');
    await graph.getByRole('button',{name:'替换当前草稿',exact:true}).click();
    assert.equal(await graphTitle(2).inputValue(),'从其他工作区导入');
    assert(await copyGraph.isDisabled());
    assert.equal(calls.filter(([name]) => name === 'vela_preview_task_graph').length,graphReadsBeforeImport);
    await page.reload();
    await openGraph();
    assert.equal(await graphTitle(2).inputValue(),'接口验收');
    console.log('PASS versioned graph JSON round trip, bad input leaves validation intact and explicit replacement does not auto-save or validate');
    environmentHome = 'C:/fixture/another-vela-home';
    await page.reload();
    await openGraph();
    assert.equal(await graphTitle(1).inputValue(),'');
    assert.equal(calls.filter(([name]) => ['vela_create_task','vela_prompt','vela_decide'].includes(name)).length,runCallsBeforeGraph);
    console.log('PASS team graph uses ' + (process.env.VELA_GRAPH_CHECKER?'real Rust':'IPC fixture') + ' to check order and cycles, ignores stale validation, isolates saved drafts and never launches tasks');
    await page.keyboard.press('Escape');
    await graph.waitFor({state:'hidden'});
    const targetHandoff = sidebar.getByRole('button',{name:/^修复登录 Beta/});
    const sourceHandoff = sidebar.getByRole('button',{name:/^等待审查/});
    const composer = page.getByRole('textbox',{name:'消息草稿',exact:true});
    await clickSession(/^修复登录 Beta/);
    await composer.fill('保留目标草稿');
    await clickSession(/^等待审查/);
    const handoff = page.getByRole('dialog',{name:'会话交接',exact:true});
    const startHandoff = async () => {
      await page.getByRole('button',{name:'交接',exact:true}).click();
      const selector = handoff.getByRole('combobox',{name:'目标会话',exact:true});
      assert.equal(await selector.locator('option[value="t1"]').count(),0);
      await selector.selectOption('t2');
      await handoff.getByRole('textbox',{name:'交接内容',exact:true}).fill('请检查测试覆盖，不执行其他操作。');
      await handoff.getByRole('button',{name:'预览交接',exact:true}).click();
      await handoff.getByLabel('交接预览',{exact:true}).waitFor();
    };
    await startHandoff();
    await page.keyboard.press('Escape');
    await handoff.waitFor({state:'hidden'});
    await targetHandoff.click();
    assert.equal(await composer.inputValue(),'保留目标草稿');
    await sourceHandoff.click();
    await startHandoff();
    const applyHandoff = handoff.getByRole('button',{name:'放入目标草稿',exact:true});
    assert(await applyHandoff.isDisabled());
    await handoff.getByRole('checkbox',{name:'追加到现有草稿',exact:true}).check();
    await applyHandoff.click();
    await handoff.waitFor({state:'hidden'});
    await page.getByRole('heading',{name:'修复登录 Beta',exact:true}).waitFor();
    assert.match(await composer.inputValue(),/^保留目标草稿[\s\S]*请检查测试覆盖，不执行其他操作。$/);
    await page.getByText('已加入交接草稿，尚未发送。',{exact:true}).waitFor();
    await page.getByRole('button',{name:'撤销交接',exact:true}).click();
    assert.equal(await composer.inputValue(),'保留目标草稿');
    assert.equal(calls.filter(([name]) => ['vela_create_task','vela_prompt','vela_decide'].includes(name)).length,runCallsBeforeGraph);
    console.log('PASS handoff scopes to an existing task, preserves its draft, supports explicit append/undo and never sends');
    {
      const backlogStart = calls.length;
      const refresh = () => page.evaluate(() => window.velaRefreshFixture());
      const savedTasks = liveTasks;
      const nonReview = savedTasks.filter(({state}) => state !== 'READY_FOR_REVIEW');
      const reviewTasks = [1, 2, 3, 4].map((id) =>
        task('queue-' + id, 'a', 'READY_FOR_REVIEW', 'review/queue-' + id, '审查积压 ' + id));
      const hint = sidebar.getByText('有 4 个会话待审查，可以先处理已有改动。',{exact:true});
      liveTasks = [...nonReview, ...reviewTasks.slice(0,3)];
      await refresh();
      await sidebar.getByRole('button',{name:/^审查积压 3/}).waitFor();
      assert.equal(await hint.count(),0);

      liveTasks = [...nonReview, ...reviewTasks];
      await refresh();
      await hint.waitFor();
      const hintId = await hint.getAttribute('id');
      const inboxEntry = sidebar.getByRole('button',{name:/^待办收件箱/});
      assert.equal(await inboxEntry.getAttribute('aria-describedby'),hintId);
      await page.getByRole('button',{name:'收起侧栏',exact:true}).click();
      await page.getByRole('button',{name:'展开侧栏',exact:true}).click();

      environmentDisconnected = true;
      await refresh();
      await hint.waitFor({state:'hidden'});
      assert.equal(await inboxEntry.getAttribute('aria-describedby'),null);
      environmentDisconnected = false;
      await refresh();
      await hint.waitFor();
      rejectTaskList = true;
      await refresh();
      await hint.waitFor({state:'hidden'});
      assert.equal(await inboxEntry.getAttribute('aria-describedby'),null);
      rejectTaskList = false;
      liveTasks = savedTasks;
      await refresh();
      await sidebar.getByRole('button',{name:/^等待审查/}).waitFor();
      assert(!calls.slice(backlogStart).some(([cmd]) =>
        ['vela_create_task','vela_prompt','vela_decide','vela_review_action'].includes(cmd)));
      console.log('PASS review backlog nudges only above three fresh review tasks, never acts, and hides on disconnect or failed refresh');
    }
    {
      const portCallsStart = calls.length;
      const unexpectedNetwork = [];
      page.on('request', (request) => {
        if (new URL(request.url()).origin !== origin) unexpectedNetwork.push(request.url());
      });
      const putPorts = (id, properties) => {
        liveTasks = liveTasks.map((item) => item.id === id ? {...item, ...properties} : item);
      };
      const refreshPorts = () => page.evaluate(() => window.velaRefreshFixture());
      const portsSummary = page.getByText('工作树端口',{exact:true});
      const openPorts = async () => {
        await ensureReviewOpen();
        await page.getByRole('tab',{name:'Shell',exact:true}).click();
        if (!await portsSummary.evaluate((summary) => summary.parentElement.open)) await portsSummary.click();
      };
      const openAlpha = () => clickSession(/^修复登录 Alpha/);

      putPorts('t1', {slot:1, ports:{WEB_PORT:49321, invalid:65536}});
      putPorts('t2', {slot:2, ports:{WEB_PORT:49322}});
      await refreshPorts();
      await openInbox();
      await inbox.getByRole('button', { name: '工作树', exact: true }).click();
      const alphaTree = inbox.getByRole('button', { name: /修复登录 Alpha.*C:\/fixture\/t1.*WEB_PORT 49321/ });
      await alphaTree.waitFor();
      assert.equal(await inbox.getByRole('button', { name: /修复登录 Beta.*WEB_PORT 49322/ }).count(), 1);
      assert.equal(await inbox.getByText(/65536/).count(), 0);
      await alphaTree.click();
      await page.getByRole('heading', { name: '修复登录 Alpha' }).waitFor();
      await openPorts();
      const oldAddress = page.getByRole('button',{name:'复制 WEB_PORT 127.0.0.1:49321',exact:true});
      await oldAddress.waitFor();
      assert.equal(await page.getByText(/invalid:/).count(),0);
      assert.equal(await page.getByRole('link',{name:'127.0.0.1:49321',exact:true}).count(),0);
      portCopyFailure = true;
      await oldAddress.click();
      await page.getByText('复制失败，请选中文本手动复制。',{exact:true}).waitFor();
      portCopyFailure = false;
      holdPortCopy = true;
      await oldAddress.click();
      assert.equal(clipboard,'127.0.0.1:49321');
      await ensureSidebarOpen();
      await targetHandoff.click();
      await openPorts();
      await page.getByRole('button',{name:'复制 WEB_PORT 127.0.0.1:49322',exact:true}).waitFor();
      holdPortCopy = false;
      oldPortCopy.resolve();
      assert.equal(await oldAddress.count(),0);
      assert.equal(await page.getByText('已复制 127.0.0.1:49321',{exact:true}).count(),0);

      putPorts('t2', {slot:null, ports:{}});
      await refreshPorts();
      await page.waitForFunction(() => !document.body.textContent.includes('49322'));
      await openPorts();
      await page.getByText('当前工作树没有分配端口。',{exact:true}).waitFor();

      activeEnvironment = 'Ubuntu';
      await refreshPorts();
      await openAlpha();
      await openPorts();
      const remotePort = page.getByRole('button',{name:'复制 WEB_PORT 49321',exact:true});
      await remotePort.click();
      await page.getByText('已复制 49321',{exact:true}).waitFor();
      assert.equal(clipboard,'49321');
      assert.equal(await oldAddress.count(),0);

      rejectTaskList = true;
      await refreshPorts();
      await page.waitForFunction(() => !document.body.textContent.includes('49321'));
      await openPorts();
      await page.getByText('暂时无法读取工作树端口。',{exact:true}).waitFor();
      assert.deepEqual(unexpectedNetwork,[]);
      assert(!calls.slice(portCallsStart).some(([cmd]) =>
        ['vela_terminal_open','vela_terminal_write','vela_create_task','vela_prompt','vela_decide'].includes(cmd)));
      console.log('PASS worktree allocation view copies scoped ports, clears stale and unavailable values, and never probes or starts a service');
    }
    {
      rejectTaskList = false;
      activeEnvironment = '';
      await page.evaluate(() => window.velaRefreshFixture());
      const previousTasks = liveTasks;
      liveTasks = [...liveTasks, ...['a','b'].map((name,slot) =>
        ({...task('batch-' + name, 'a', 'READY_FOR_REVIEW', 'batch/' + name, 'Batch ' + name), slot}))];
      await openInbox();
      await inbox.getByRole('button',{name:'批量验收', exact:true}).click();
      await inbox.getByRole('checkbox',{name:/Batch a/}).check();
      await inbox.getByRole('checkbox',{name:/Batch b/}).check();
      await inbox.getByLabel('Batch b 的前置任务').selectOption('batch-a');
      assert.equal(batch, null);
      await inbox.getByRole('button',{name:'开始验收'}).click();
      await inbox.getByText('已阻塞',{exact:true}).waitFor();
      await inbox.getByRole('button',{name:'重试',exact:true}).click();
      await inbox.getByText('通过',{exact:true}).nth(1).waitFor();
      await inbox.getByRole('button',{name:'关闭',exact:true}).click();
      liveTasks = previousTasks;
      await page.evaluate(() => window.velaRefreshFixture());
      console.log('PASS managed batch starts explicitly with dependencies and retries the exact failed step');
      const divider = page.getByRole('separator',{name:'审查区宽度',exact:true});
      const width = async () => Number(await divider.getAttribute('aria-valuenow'));
      const reviewTab = page.getByRole('tab',{name:'Shell',exact:true});
      await ensureReviewOpen();
      await reviewTab.click();
      const openCountBefore = calls.filter(([cmd]) => cmd === 'vela_terminal_open').length;
      const closeCountBefore = calls.filter(([cmd]) => cmd === 'vela_terminal_close').length;
      await page.getByRole('button',{name:'打开终端',exact:true}).click();
      const terminalInput = page.getByRole('textbox',{name:'终端输入',exact:true});
      const terminalBefore = await terminalInput.elementHandle();
      await divider.waitFor();
      assert.equal(await divider.getAttribute('tabindex'),'0');
      const controlledId = await divider.getAttribute('aria-controls');
      const panel = page.locator('[id=' + JSON.stringify(controlledId) + ']');
      const chat = page.getByRole('heading',{name:'修复登录 Alpha',exact:true}).locator('xpath=ancestor::section[1]');
      const actualWidth = async () => Math.round((await panel.boundingBox()).width);
      const initial = await width();
      assert.equal(await actualWidth(), initial);
      await divider.focus();
      await page.keyboard.press('ArrowLeft');
      assert.equal(await width(), initial + 24);
      await page.keyboard.press('ArrowRight');
      assert.equal(await width(), initial);
      await page.keyboard.press('Home');
      assert.equal(await width(), 260);
      await page.keyboard.press('End');
      assert.equal(await width(), Number(await divider.getAttribute('aria-valuemax')));

      // Pointer capture keeps dragging when the cursor leaves the thin handle.
      await page.keyboard.press('Home');
      const center = await divider.boundingBox();
      const x = center.x + center.width / 2;
      const y = center.y + center.height / 2;
      await page.mouse.move(x, y);
      await page.mouse.down();
      await page.mouse.move(x - 128, y, {steps: 3});
      await page.mouse.up();
      const preferred = await width();
      assert.equal(preferred, 388);
      assert.equal(await actualWidth(), preferred);
      assert.equal(await reviewTab.getAttribute('aria-selected'),'true');

      await ensureSidebarOpen();
      await page.setViewportSize({width:840,height:900});
      await page.waitForFunction(() => {
        const el = document.querySelector('[aria-label="审查区宽度"]');
        return el && Number(el.getAttribute('aria-valuenow')) < 388;
      });
      const clampedAt840 = await width();
      assert(clampedAt840 >= 260 && clampedAt840 < 388);
      assert((await chat.boundingBox()).width >= 280);
      assert.equal(await actualWidth(), clampedAt840);
      assert.equal(await reviewTab.getAttribute('aria-selected'),'true');
      await divider.press('ArrowLeft'); // A no-op at the bound must preserve the wider preference.
      await page.getByRole('button',{name:'收起侧栏',exact:true}).click();
      await page.waitForFunction(() => document.querySelector('[aria-label="审查区宽度"]')?.getAttribute('aria-valuenow') === '388');
      await page.getByRole('button',{name:'展开侧栏',exact:true}).click();
      await page.waitForFunction((expected) => document.querySelector('[aria-label="审查区宽度"]')?.getAttribute('aria-valuenow') === String(expected), clampedAt840);

      // Below the desktop's minimum, keep both panes available by stacking.
      await page.setViewportSize({width:700,height:900});
      await divider.waitFor({state:'hidden'});
      const chatBox = await chat.boundingBox();
      const panelBox = await panel.boundingBox();
      assert(chatBox.width >= 280 && chatBox.height > 0);
      assert.equal(panelBox.x, chatBox.x);
      assert(panelBox.y >= chatBox.y + chatBox.height - 1);
      assert.equal(await reviewTab.getAttribute('aria-selected'),'true');

      await page.setViewportSize({width:1440,height:900});
      await divider.waitFor();
      assert.equal(await width(), preferred);
      assert(await terminalBefore.evaluate((input) => input.isConnected));
      assert.equal(calls.filter(([cmd]) => cmd === 'vela_terminal_open').length,openCountBefore + 1);
      assert.equal(calls.filter(([cmd]) => cmd === 'vela_terminal_close').length,closeCountBefore);
      const toggle = page.getByRole('button',{name:'审查面板',exact:true});
      await toggle.click();
      await divider.waitFor({state:'hidden'});
      await toggle.click();
      await divider.waitFor();
      assert.equal(await width(), preferred);
      assert.equal(calls.filter(([cmd]) => cmd === 'vela_terminal_open').length,openCountBefore + 1);
      assert.equal(calls.filter(([cmd]) => cmd === 'vela_terminal_close').length,closeCountBefore);
      console.log('PASS keyboard and pointer resize the review pane, preserve chat at minimum size, stack narrowly, and restore the chosen width');
    }
    {
      const mruNetwork = [];
      page.on('request', (request) => {
        if (new URL(request.url()).origin !== origin) mruNetwork.push(request.url());
      });
      const mruCallStart = calls.length;
      const firstMru = '最近测试 Alpha 首个';
      const secondMru = '最近测试 Alpha 次个';
      const failedMru = '最近测试 Beta 读取失败';
      liveTasks = [
        ...liveTasks,
        task('mru-first','a','READY_FOR_REVIEW','mru/older',firstMru),
        task('mru-second','a','READY_FOR_REVIEW','mru/newer',secondMru),
        task('mru-failed','b','READY_FOR_REVIEW','mru/failed',failedMru),
      ];
      const sidebarSession = (title) => ({
        click: async () => { await ensureSidebarOpen(); return sidebar.getByRole('button',{name:new RegExp('^' + title)}).click(); },
        waitFor: (opts) => sidebar.getByRole('button',{name:new RegExp('^' + title)}).waitFor(opts),
      });
      const refreshMru = () => page.evaluate(() => window.velaRefreshFixture());
      await refreshMru();
      await sidebarSession(firstMru).click();
      await page.getByText('transcript mru-first',{exact:true}).waitFor();
      await sidebarSession(secondMru).click();
      await page.getByText('transcript mru-second',{exact:true}).waitFor();
      const mruOptions = palette.getByRole('listbox',{name:'快速切换结果'}).getByRole('option');
      const row = (title) => mruOptions.filter({has:page.getByText(title,{exact:true})});
      const marked = (title) => row(title).getByText('最近打开',{exact:true});
      const paletteOpen = async () => { await opener.click(); await palette.waitFor(); };
      const paletteClose = async () => { await page.keyboard.press('Escape'); await palette.waitFor({state:'hidden'}); };
      await paletteOpen();
      await marked(firstMru).waitFor();
      await marked(secondMru).waitFor();
      assert.equal(await marked(failedMru).count(),0);
      const ordered = await mruOptions.allTextContents();
      const position = (title) => ordered.findIndex((text) => text.includes(title));
      assert(position(secondMru) < position(firstMru),'most recent successful open must win within the regular group');
      for (const title of ['验收待处理','修复登录 Alpha']) {
        assert(position(title) >= 0 && position(title) < position(secondMru),'urgent and running tasks carry their existing priority');
      }
      await paletteClose();
      await sidebarSession(failedMru).click();
      await page.getByText(/fixture: recent session transcript unavailable/).waitFor();
      await paletteOpen();
      await row(failedMru).waitFor();
      assert.equal(await marked(failedMru).count(),0,'the failed Beta visit was never recorded');
      assert.equal(await marked(firstMru).count(),0,'Alpha history is not shown in Beta');
      assert.equal(await marked(secondMru).count(),0,'Alpha history is not shown in Beta');
      await paletteClose();
      await sidebarSession(secondMru).click();
      await page.getByText('transcript mru-second',{exact:true}).waitFor();
      await paletteOpen();
      await marked(secondMru).waitFor();
      await quick.fill('最近测试');
      await row(secondMru).waitFor();
      assert.equal(await palette.getByText('最近打开',{exact:true}).count(),0);
      await quick.clear();
      await marked(secondMru).waitFor();
      const stateBtn = (label) => palette.getByRole('button',{name:label,exact:true});
      await stateBtn('待审查').click();
      await row(secondMru).waitFor();
      assert.equal(await palette.getByText('最近打开',{exact:true}).count(),0);
      await stateBtn('全部').click();
      await marked(secondMru).waitFor();
      await paletteClose();

      rejectTaskList = true;
      await refreshMru();
      await page.getByText(/fixture: task list unavailable/).waitFor();
      await paletteOpen();
      assert.equal(await palette.getByText('最近打开',{exact:true}).count(),0);
      await paletteClose();

      rejectTaskList = false;
      activeEnvironment = 'mru-fixture-ubuntu';
      liveTasks = liveTasks.filter((item) => item.id !== 'mru-first');
      await refreshMru();
      await sidebarSession(firstMru).waitFor({state:'hidden'});
      await paletteOpen();
      await row(secondMru).waitFor();
      assert.equal(await row(firstMru).count(),0);
      assert.equal(await palette.getByText('最近打开',{exact:true}).count(),0);
      await paletteClose();
      assert.deepEqual(mruNetwork,[]);
      const mruReads = new Set([
        'vela_snapshot','vela_environment','vela_repositories','vela_tasks','vela_engines','vela_mcp_servers',
        'vela_mcp_templates','vela_revision','vela_events','vela_diff',...personalReads,
        'vela_policies','vela_terminal_frame','vela_terminal_snapshot',
        'plugin:event|listen','plugin:event|unlisten',
        'vela_providers','vela_default_model','vela_task_model','vela_task_reasoning_effort',
      ]);
      assert.deepEqual(calls.slice(mruCallStart).filter(([cmd]) => !mruReads.has(cmd)),[]);
      console.log('PASS quick switch records only successfully opened sessions, preserves priority, hides recent badges when filtered or unavailable, and isolates environments');
    }
    {
      const alpha = sidebar.getByRole('button',{name:/^修复登录 Alpha/});
      const queueButton = page.getByRole('button',{name:'排队',exact:true});
      const alphaEvent = (kind,data) => alphaQueueEvents.push({task:'t1',seq:100+alphaQueueEvents.length,kind,data});
      const refreshQueue = () => page.evaluate(() => window.velaRefreshFixture());
      const exactText = (text) => page.getByText(text,{exact:true});
      const beginQueueCalls = calls.length;
      alphaQueueEvents = [event('t1', 100, 'alpha-transcript')];
      await ensureSidebarOpen();
      await alpha.click();
      await exactText('alpha-transcript').waitFor();
      const clickQueue = async (text) => {
        await composer.fill(text);
        await queueButton.click();
        await page.waitForFunction(() => document.querySelector('[aria-label="消息草稿"]')?.value === '');
        assert.equal(await exactText(text).count(),0,'an accepted queue IPC is not proof of message delivery');
      };
      const delivered = '排队验收：成功送达';
      await clickQueue(delivered);
      alphaEvent('prompt.queued',{queueId:'q-delivered',text:delivered});
      await refreshQueue();
      await exactText('已排队 · '+delivered).waitFor();
      assert.equal(await exactText(delivered).count(),0);
      alphaEvent('prompt.dispatching',{queueId:'q-delivered',text:delivered});
      await refreshQueue();
      await exactText('交接中 · '+delivered).waitFor();
      assert.equal(await exactText('已排队 · '+delivered).count(),0);
      assert.equal(await exactText(delivered).count(),0);
      alphaEvent('message.delta',{role:'user',chunk:delivered,turnId:'q-delivered',queueId:'q-delivered',queued:true});
      await refreshQueue();
      await exactText(delivered).waitFor();
      assert.equal(await exactText('交接中 · '+delivered).count(),0);
      assert.equal(await exactText(delivered).count(),1);

      const unknown = '排队验收：送达未知';
      await clickQueue(unknown);
      alphaEvent('prompt.queued',{queueId:'q-unknown',text:unknown});
      await refreshQueue();
      await exactText('已排队 · '+unknown).waitFor();
      alphaEvent('prompt.dispatching',{queueId:'q-unknown',text:unknown});
      await refreshQueue();
      await exactText('交接中 · '+unknown).waitFor();
      alphaEvent('prompt.delivery_unknown',{queueId:'q-unknown',text:unknown,reason:'测试连接中断'});
      await refreshQueue();
      await exactText('无法确认追问是否送达，未自动重发：'+unknown+' · 测试连接中断').waitFor();
      assert.equal(await exactText(unknown).count(),0);
      assert.equal(await exactText('交接中 · '+unknown).count(),0);

      const cancelled = '排队验收：已取消';
      await clickQueue(cancelled);
      alphaEvent('prompt.queued',{queueId:'q-cancelled',text:cancelled});
      await refreshQueue();
      await exactText('已排队 · '+cancelled).waitFor();
      alphaEvent('prompt.cancelled',{queueId:'q-cancelled',text:cancelled,reason:'测试停止后取消'});
      await refreshQueue();
      await exactText('排队消息未发送：'+cancelled+' · 测试停止后取消').waitFor();
      assert.equal(await exactText(cancelled).count(),0);
      assert.equal(await exactText('已排队 · '+cancelled).count(),0);

      const alphaReplies = await page.evaluate(() => window.velaAlphaEventReplies || 0);
      const lateAlpha = {requested:Promise.withResolvers(),release:Promise.withResolvers()};
      holdAlphaQueueReply = lateAlpha;
      alphaEvent('message.delta',{role:'agent',chunk:'陈旧 Alpha 回包'});
      await refreshQueue();
      await Promise.race([lateAlpha.requested.promise,delay(5000,null,{ref:false}).then(() => {
        throw new Error('Alpha did not request its late events');
      })]);
      await ensureSidebarOpen();
      await targetHandoff.click();
      await exactText('beta-transcript').waitFor();
      const currentBetaDraft = await composer.inputValue();
      lateAlpha.release.resolve();
      await page.waitForFunction((n) => window.velaAlphaEventReplies > n,alphaReplies);
      await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
      assert.equal(await composer.inputValue(),currentBetaDraft);
      assert.equal(await exactText('陈旧 Alpha 回包').count(),0);
      assert.equal(await exactText(delivered).count(),0);
      assert.equal(await exactText('排队消息未发送：'+cancelled+' · 测试停止后取消').count(),0);
      assert.deepEqual(calls.slice(beginQueueCalls).filter(([cmd])=>['vela_prompt','vela_queue','vela_steer'].includes(cmd)),[
        ['vela_queue',{task:'t1',text:delivered}],
        ['vela_queue',{task:'t1',text:unknown}],
        ['vela_queue',{task:'t1',text:cancelled}],
      ]);
      console.log('PASS queue uses explicit queue IPC only, distinguishes confirmed delivery, unknown and cancellation, and rejects late Alpha events in Beta');
    }
    {
      const lifecycleStart = calls.length;
      const lifecycleReads = () => calls.slice(lifecycleStart).filter(([cmd]) => ['vela_sleep','vela_wake'].includes(cmd));
      const preciseSnapshot = (state,slot) => liveTasks = liveTasks.map((item) =>
        item.id === 't4' ? {...item,state,slot} : item);
      const scopedChat = (title) => page.getByRole('heading',{name:title,exact:true}).locator('xpath=ancestor::section[1]');
      const reviewChat = scopedChat('等待审查');
      const betaChat = scopedChat('修复登录 Beta');
      const badge = (scope,label) => scope.locator('header').getByText(label,{exact:true});
      const sleep = reviewChat.getByRole('button',{name:'休眠任务',exact:true});
      const wake = reviewChat.getByRole('button',{name:'唤醒任务',exact:true});
      const waitForRequest = (pending) => Promise.race([
        pending.requested.promise,
        delay(5000,null,{ref:false}).then(() => { throw new Error('lifecycle IPC did not arrive'); }),
      ]);
      const beginLifecycle = async (command,control) => {
        const request = {command,requested:Promise.withResolvers(),release:Promise.withResolvers()};
        lifecycleReply = request;
        const replies = await page.evaluate(() => window.velaLifecycleReplies || 0);
        await control.click();
        await waitForRequest(request);
        assert(await control.isDisabled(),'lifecycle action must be disabled while awaiting its response');
        const afterFirst = lifecycleReads().length;
        await control.evaluate((button) => button.click());
        assert.equal(lifecycleReads().length,afterFirst,'a disabled control cannot queue a duplicate command');
        return async (result) => {
          request.release.resolve(result);
          await page.waitForFunction((n) => window.velaLifecycleReplies > n,replies);
          await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
        };
      };
      const completeAndHoldSnapshot = async (resolve,result) => {
        const read = {requested:Promise.withResolvers(),release:Promise.withResolvers()};
        lifecycleTaskRead = read;
        await resolve(result);
        await waitForRequest(read);
        return (result) => read.release.resolve(result);
      };
      preciseSnapshot('READY_FOR_REVIEW',4);
      await page.evaluate(() => window.velaRefreshFixture());
      await ensureSidebarOpen();
      await reviewSession.click();
      await badge(reviewChat,'待审查').waitFor();
      await sleep.waitFor();

      const sleepRejected = 'fixture: 休眠拒绝：仍有工作区进程';
      let resolve = await beginLifecycle('vela_sleep',sleep);
      assert(await badge(reviewChat,'待审查').isVisible());
      assert.equal(await wake.count(),0);
      await resolve({error:sleepRejected});
      await reviewChat.getByRole('alert').filter({hasText:sleepRejected}).waitFor();
      assert(await sleep.isEnabled());
      assert(await badge(reviewChat,'待审查').isVisible());

      resolve = await beginLifecycle('vela_sleep',sleep);
      const releaseSleepSnapshot = await completeAndHoldSnapshot(resolve,{state:'SLEEPING_DONE',slot:null});
      assert(await badge(reviewChat,'待审查').isVisible(),'IPC success must wait for the refreshed state');
      assert.equal(await wake.count(),0);
      releaseSleepSnapshot();
      await badge(reviewChat,'已休眠').waitFor();
      await wake.waitFor();
      assert.equal(await reviewChat.getByText(sleepRejected,{exact:false}).count(),0);

      const wakeRejected = 'fixture: 唤醒拒绝：没有可用槽位';
      resolve = await beginLifecycle('vela_wake',wake);
      assert(await badge(reviewChat,'已休眠').isVisible());
      await resolve({error:wakeRejected});
      await reviewChat.getByRole('alert').filter({hasText:wakeRejected}).waitFor();
      assert(await wake.isEnabled());
      assert(await badge(reviewChat,'已休眠').isVisible());

      resolve = await beginLifecycle('vela_wake',wake);
      const releaseWakeSnapshot = await completeAndHoldSnapshot(resolve,{state:'READY_FOR_REVIEW',slot:4});
      assert(await badge(reviewChat,'已休眠').isVisible());
      assert.equal(await sleep.count(),0);
      releaseWakeSnapshot({error:'fixture: wake succeeded but task snapshot is unavailable'});
      await reviewChat.getByRole('alert').filter({hasText:'暂时无法确认任务状态。请重新读取任务。'}).waitFor();
      assert(await wake.isDisabled(),'unknown snapshot cannot safely offer another wake');
      assert(await badge(reviewChat,'已休眠').isVisible());
      const lastCommands = lifecycleReads().length;
      await reviewChat.getByRole('button',{name:'重新读取任务',exact:true}).click();
      await badge(reviewChat,'待审查').waitFor();
      await sleep.waitFor();
      assert.equal(lifecycleReads().length,lastCommands,'retry reads task status rather than repeating a successful wake');

      resolve = await beginLifecycle('vela_sleep',sleep);
      await ensureSidebarOpen();
      await targetHandoff.click();
      await badge(betaChat,'需要你').waitFor();
      const lateFailure = 'fixture: 迟到休眠失败';
      await resolve({error:lateFailure});
      assert(await badge(betaChat,'需要你').isVisible());
      assert.equal(await page.getByText(lateFailure,{exact:false}).count(),0);
      assert.equal(await betaChat.getByRole('alert').filter({hasText:wakeRejected}).count(),0);
      assert.deepEqual(lifecycleReads(),[
        ['vela_sleep',{task:'t4'}],['vela_sleep',{task:'t4'}],
        ['vela_wake',{task:'t4'}],['vela_wake',{task:'t4'}],['vela_sleep',{task:'t4'}],
      ]);
      assert.deepEqual(calls.slice(lifecycleStart).filter(([cmd]) =>
        ['vela_prompt','vela_queue','vela_steer','vela_create_task'].includes(cmd)),[]);
      console.log('PASS sleep and wake wait for refreshed state, preserve state on refusal, suppress duplicates, and isolate late operation errors');
    }
    {
      const makeDiff = (marker) => diff.replace('unique-change-1',marker);
      const makePreview = (sha,marker) => ({task:'t4',diff:makeDiff(marker),head:sha.repeat(40),tree:'c'.repeat(40)});
      const oldPreview = makePreview('a','stale-commit-snapshot');
      const freshPreview = makePreview('b','fresh-commit-snapshot');
      checkpointFixture = {
        working:makeDiff('working-before-checkpoint'),
        afterCreate:makeDiff('working-after-checkpoint'),
        afterRestore:makeDiff('working-from-checkpoint'),
        previews:[{value:oldPreview},{value:freshPreview}],
        freshPreview,holdDiff:null,rejectRestore:false,
      };
      const checkpointStart = calls.length;
      const operations = () => calls.slice(checkpointStart).filter(([cmd])=>['vela_checkpoint','vela_commit'].includes(cmd));
      const reviewTab = page.getByRole('tab',{name:'Diff',exact:true});
      const reviewPanel = page.getByRole('tabpanel',{name:'Diff',exact:true});
      const openPreview = () => openReviewAction('预览提交');
      const commit = reviewPanel.getByRole('button',{name:'提交',exact:true});
      const commitDraft = reviewPanel.getByPlaceholder('提交说明');
      const refreshDiff = page.getByRole('button',{name:'刷新 Diff',exact:true});
      const line = (text) => reviewPanel.getByText('+'+text,{exact:true});
      const barrier = () => ({requested:Promise.withResolvers(),release:Promise.withResolvers()});
      const waitRequested = (gate) => Promise.race([
        gate.requested.promise,
        delay(5000,null,{ref:false}).then(() => { throw new Error('expected review IPC did not arrive'); }),
      ]);
      await clickSession(/^等待审查/);
      await page.getByRole('heading',{name:'等待审查',exact:true}).waitFor();
      await ensureReviewOpen();
      await reviewTab.click();
      await line('working-before-checkpoint').waitFor();
      await openPreview();
      await line('stale-commit-snapshot').waitFor();
      await commitDraft.fill('验收提交草稿');

      const heldDiff = barrier();
      checkpointFixture.holdDiff = heldDiff;
      await refreshDiff.click();
      await waitRequested(heldDiff);
      // Issue #146: refreshing the working diff must not discard the
      // commit preview (or its draft) the user is reading.
      assert.equal(await commit.count(),1,'manual Diff refresh must keep a rendered commit preview');
      assert.equal(await line('stale-commit-snapshot').count(),1);
      assert.equal(await commitDraft.inputValue(),'验收提交草稿');
      assert.deepEqual(operations(),[]);
      heldDiff.release.resolve();
      await delay(100);
      assert.equal(await commit.count(),1,'preview survives the background diff refresh');
      await reviewPanel.getByRole('button',{name:'取消',exact:true}).click();
      await line('working-before-checkpoint').waitFor();
      assert.equal(await commit.count(),0);
      await openReviewAction('创建检查点');
      await line('working-after-checkpoint').waitFor();
      assert.deepEqual(operations(),[['vela_checkpoint',{task:'t4',restore:false}]]);
      async function confirmRestore(accept) {
        const dialog = Promise.withResolvers();
        page.once('dialog', async (surface) => {
          dialog.resolve({type:surface.type(),message:surface.message()});
          await (accept ? surface.accept() : surface.dismiss());
        });
        await openReviewAction('回退检查点');
        const confirm = await dialog.promise;
        assert.equal(confirm.type,'confirm');
        assert.match(confirm.message,/回退到最近检查点.*当前未提交改动会被覆盖/);
      }

      await confirmRestore(false);
      assert.deepEqual(operations(),[['vela_checkpoint',{task:'t4',restore:false}]]);
      assert(await line('working-after-checkpoint').isVisible());

      checkpointFixture.rejectRestore = true;
      await confirmRestore(true);
      await page.getByText(/fixture: 检查点恢复被拒绝/).waitFor();
      assert(await line('working-after-checkpoint').isVisible());
      assert.equal(await line('working-from-checkpoint').count(),0);

      await confirmRestore(true);
      await line('working-from-checkpoint').waitFor();
      assert.deepEqual(operations(),[
        ['vela_checkpoint',{task:'t4',restore:false}],
        ['vela_checkpoint',{task:'t4',restore:true}],
        ['vela_checkpoint',{task:'t4',restore:true}],
      ]);
      await openPreview();
      await line('fresh-commit-snapshot').waitFor();
      assert.equal(operations().length,3,'fresh preview itself cannot submit');
      if (await commitDraft.inputValue() === '') await commitDraft.fill('验收提交草稿');
      await commit.click();
      await reviewPanel.getByText('当前没有未提交改动',{exact:true}).waitFor();
      assert.deepEqual(operations().at(-1),['vela_commit',{preview:freshPreview,message:'验收提交草稿'}]);

      checkpointFixture.working = makeDiff('working-before-late-preview');
      await refreshDiff.click();
      await line('working-before-late-preview').waitFor();
      const latePreview = barrier();
      checkpointFixture.previews.push({value:makePreview('d','late-t4-commit-snapshot'),wait:latePreview});
      const replyCount = await page.evaluate(() => window.velaCheckpointPreviewReplies || 0);
      await openPreview();
      await waitRequested(latePreview);
      await ensureSidebarOpen();
      await targetHandoff.click();
      await page.getByRole('heading',{name:'修复登录 Beta',exact:true}).waitFor();
      await reviewTab.click();
      latePreview.release.resolve();
      await page.waitForFunction((n) => window.velaCheckpointPreviewReplies > n,replyCount);
      await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
      assert.equal(await commit.count(),0);
      assert.equal(await line('late-t4-commit-snapshot').count(),0);
      assert.equal(operations().length,4);
      assert.deepEqual(calls.slice(checkpointStart).filter(([cmd]) => ['vela_prompt','vela_queue','vela_steer','vela_create_task'].includes(cmd)),[]);
      console.log('PASS Diff refresh revokes stale commits, checkpoint restore requires confirmation, and stale previews never cross tasks');
    }
    {
      const preflightNetwork = [];
      page.on('request',(request) => {
        if (new URL(request.url()).origin !== origin) preflightNetwork.push(request.url());
      });
      const preflightStart = calls.length;
      const reviewPanel = page.getByRole('tabpanel',{name:'Diff',exact:true});
      const reviewTab = page.getByRole('tab',{name:'Diff',exact:true});
      const check = reviewPanel.getByRole('button',{name:'检查本地集成条件',exact:true});
      const readyText = reviewPanel.getByText('条件齐备，未执行集成。',{exact:true});
      const notReadyText = reviewPanel.getByText('条件未齐备，未执行集成。',{exact:true});
      const readError = reviewPanel.getByText('暂无法读取本地集成条件。',{exact:false});
      const preflightCalls = () => calls.slice(preflightStart).filter(([cmd]) => cmd === 'vela_integration_preflight');
      const barrier = () => ({requested:Promise.withResolvers(),release:Promise.withResolvers()});
      const waitRequested = (gate) => Promise.race([
        gate.requested.promise,
        delay(5000,null,{ref:false}).then(() => { throw new Error('explicit preflight IPC did not arrive'); }),
      ]);
      const readyResult = {
        task:'t4',worktreeBranch:'vela/task-t4',targetBranch:'main',workingTree:'clean',
        independentCommits:true,verificationConfigured:true,ready:true,
      };
      const unknownResult = {...readyResult,targetBranch:null,workingTree:'unknown',workingTreeReason:'filter_configuration',
        independentCommits:null,verificationConfigured:false,ready:false};
      await clickSession(/^等待审查/);
      await page.getByRole('heading',{name:'等待审查',exact:true}).waitFor();
      await ensureReviewOpen();
      await reviewTab.click();
      if (!(await reviewPanel.getByRole('region',{name:'本地集成预检',exact:true}).isVisible().catch(() => false))) {
        await openReviewAction('本地集成预检');
      }
      await reviewPanel.getByRole('region',{name:'本地集成预检',exact:true}).waitFor();
      await check.waitFor();
      assert.deepEqual(preflightCalls(),[],'opening review must not contact Git preflight');
      integrationPreflightReplies.push({value:readyResult});
      await check.click();
      await readyText.waitFor();
      await reviewPanel.getByText('vela/task-t4',{exact:true}).waitFor();
      await reviewPanel.getByText('main',{exact:true}).waitFor();
      for (const text of ['任务分支','集成目标','工作树状态','独立提交','验证配置','干净','有',
        '已配置 build / test','这不是执行授权。']) {
        await reviewPanel.getByText(text,{exact:true}).waitFor();
      }

      const unknown = barrier();
      integrationPreflightReplies.push({value:unknownResult,wait:unknown});
      await check.click();
      await waitRequested(unknown);
      assert.equal(await readyText.count(),0,'a new check must hide old readiness');
      unknown.release.resolve();
      await notReadyText.waitFor();
      assert.equal(await readyText.count(),0);
      assert.equal(await reviewPanel.getByText('未确认',{exact:true}).count(),3);
      await reviewPanel.getByText('检测到 Git 过滤器配置（可能来自全局设置）。为避免执行过滤命令，未读取工作树状态。',{exact:true}).waitFor();
      await reviewPanel.getByText('缺少有效的 build / test',{exact:true}).waitFor();
      await reviewPanel.getByText('这不是执行授权。',{exact:true}).waitFor();

      integrationPreflightReplies.push({error:'fixture: local branch metadata unavailable'});
      await check.click();
      await readError.waitFor();
      assert.equal(await readyText.count(),0);
      assert.equal(await notReadyText.count(),0);

      integrationPreflightReplies.push({value:readyResult});
      await check.click();
      await readyText.waitFor();
      const changedDiff = barrier();
      checkpointFixture.holdDiff = changedDiff;
      await page.getByRole('button',{name:'刷新 Diff',exact:true}).click();
      await waitRequested(changedDiff);
      assert.equal(await readyText.count(),0,'refreshing Diff invalidates a previously ready preflight');
      changedDiff.release.resolve();

      const late = barrier();
      const replyCounter = await page.evaluate(() => window.velaIntegrationFixtureReplies || 0);
      integrationPreflightReplies.push({error:'fixture: late t4 preflight failure',wait:late});
      await check.click();
      await waitRequested(late);
      await clickSession(/^修复登录 Beta/);
      await page.getByRole('heading',{name:'修复登录 Beta',exact:true}).waitFor();
      await reviewTab.click();
      late.release.resolve();
      await page.waitForFunction((n) => window.velaIntegrationFixtureReplies > n,replyCounter);
      await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
      assert.equal(await readError.count(),0);
      assert.equal(await readyText.count(),0);
      assert.equal(await page.getByText(/late t4 preflight failure/).count(),0);

      await clickSession(/^等待审查/);
      await page.getByRole('heading',{name:'等待审查',exact:true}).waitFor();
      await reviewTab.click();
      if (!(await reviewPanel.getByRole('region',{name:'本地集成预检',exact:true}).isVisible().catch(() => false))) {
        await openReviewAction('本地集成预检');
      }
      integrationPreflightReplies.push({value:readyResult});
      await check.click();
      await readyText.waitFor();
      environmentDisconnected = true;
      await page.evaluate(() => window.velaRefreshFixture());
      await page.waitForFunction(() => document.querySelector('header')?.textContent?.includes('已断开'));
      if (!(await reviewPanel.getByRole('region',{name:'本地集成预检',exact:true}).isVisible().catch(() => false))) {
        await openReviewAction('本地集成预检');
      }
      await page.waitForFunction(() => {
        const control = [...document.querySelectorAll('button')].find((el) => el.textContent.trim() === '检查本地集成条件');
        return Boolean(control && control.disabled);
      });
      assert.equal(await readyText.count(),0,'a disconnected snapshot cannot present cached readiness');
      await readError.waitFor();
      environmentDisconnected = false;
      await page.evaluate(() => window.velaRefreshFixture());
      await page.waitForFunction(() => !document.querySelector('header')?.textContent?.includes('已断开'));
      if (!(await reviewPanel.getByRole('region',{name:'本地集成预检',exact:true}).isVisible().catch(() => false))) {
        await openReviewAction('本地集成预检');
      }
      await page.waitForFunction(() => {
        const control = [...document.querySelectorAll('button')].find((el) => el.textContent.trim() === '检查本地集成条件');
        return Boolean(control && !control.disabled);
      });
      assert.equal(await readyText.count(),0,'reconnecting does not revive readiness without a new check');
      assert.deepEqual(preflightCalls(),Array.from({length:6},() => ['vela_integration_preflight',{task:'t4'}]));
      assert.deepEqual(preflightNetwork,[]);
      const safeReads = new Set([
        'vela_snapshot','vela_environment','vela_repositories','vela_tasks','vela_engines','vela_mcp_servers',
        'vela_mcp_templates','vela_revision','vela_events','vela_diff',...personalReads,
        'vela_policies','vela_integration_preflight','vela_terminal_frame',
        'vela_terminal_snapshot','plugin:event|listen','plugin:event|unlisten',
        'vela_providers','vela_default_model','vela_task_model','vela_task_reasoning_effort',
      ]);
      assert.deepEqual(calls.slice(preflightStart).filter(([cmd]) => !safeReads.has(cmd)),[],
        'preflight cannot request review, start integration, prompt an agent or send writes');
      console.log('PASS local integration preflight is explicit and read-only, invalidates unknown or stale results, and scopes failures');
    }
    {
      const alpha = sidebar.getByRole('button',{name:/^修复登录 Alpha/});
      const other = sidebar.getByRole('button',{name:/^等待审批/});
      const card = page.getByRole('group',{name:'需要你的批准',exact:true});
      const button = (name) => page.getByRole('button',{name,exact:true});
      const refresh = () => page.evaluate(() => window.velaRefreshFixture());
      const capture = async (name) => {
        if (process.env.VELA_APPROVAL_SCREENSHOTS) {
          await page.screenshot({path:path.join(process.env.VELA_APPROVAL_SCREENSHOTS, name+'.png')});
        }
      };
      const begin = calls.length;
      const decisions = () => calls.slice(begin).filter(([cmd]) =>
        ['vela_prompt','vela_queue','vela_steer','vela_decide','vela_decide_builtin_chat'].includes(cmd));
      const chat = (id,text) => ['vela_decide_builtin_chat',{task:'t1',turn:'turn-'+id,request:'kernel-'+id,text}];
      const gui = (id,choice) => ['vela_decide',{request:'kernel-'+id,choice}];
      alphaQueueEvents = [event('t1',100,'请创建一个任务。')];
      const emit = (kind,data) => alphaQueueEvents.push({task:'t1',seq:100+alphaQueueEvents.length,kind,data});
      const ask = (id,session=true) => {
        const ids = {turnId:'turn-'+id,callId:id};
        emit('tool.call',{...ids,summaryLabel:'vela_create'});
        emit('permission.request',{...ids,reqId:'kernel-'+id,ruleName:'NATIVE_APPROVAL',
          reason:'请确认创建任务 '+id,allowSessionOption:session,
          target:'kernel:vela_create:'+JSON.stringify(['repo:a','vela-builtin','修复："登录"'])});
      };
      const denial = '审批拒绝：NATIVE_APPROVAL · 用户拒绝';
      decideKernel = ({request,text,choice}) => {
        if (request === 'kernel-expired') throw new Error('审批已失效');
        const id = request.slice('kernel-'.length);
        const ids = {turnId:'turn-'+id,callId:id};
        emit('permission.decision',{reqId:request});
        const denied = text==='拒绝' || choice==='deny';
        emit('tool.result',{...ids,status:denied?'failed':'completed',durationMs:12,
          ...(denied && {denial:{rule:'NATIVE_APPROVAL',reason:'用户拒绝'}}),
          outputPreview:denied?denial:'hidden-success-output'});
        if (denied) {
          emit('message.delta',{role:'agent',turnId:ids.turnId,chunk:'已保留原文件。'});
          liveTasks = liveTasks.map((item) => item.id==='t1'?{...item,state:'READY_FOR_REVIEW'}:item);
        }
        return null;
      };
      const waitCard = (id) => card.getByText('请确认创建任务 '+id,{exact:true}).waitFor();
      const next = async (id,session) => {
        liveTasks = liveTasks.map((item) => item.id==='t1'?{...item,state:'NEEDS_YOU'}:item);
        ask(id,session);
        await refresh();
        await waitCard(id);
      };
      const cleared = async () => {
        await card.waitFor({state:'hidden'});
        await page.waitForFunction(() => document.querySelector('[aria-label="消息草稿"]')?.value === '');
      };
      ask('once',false);
      await ensureSidebarOpen();
      await alpha.click();
      await waitCard('once');
      assert.match(await card.innerText(),/创建任务：修复："登录"\s+仓库：repo:a\s+引擎：vela-builtin/);
      for (const text of ['不允许这一次','“拒绝”']) {
        await composer.fill(text);
        await button('排队').click();
        await page.waitForFunction(() => document.querySelector('[aria-label="消息草稿"]')?.value === '');
      }
      const expected = ['不允许这一次','“拒绝”'].map((text) => ['vela_queue',{task:'t1',text}]);
      await composer.fill('会话允许');
      await composer.press('Enter');
      await page.getByText('此操作不允许会话授权',{exact:true}).waitFor();
      assert.equal(await composer.inputValue(),'会话允许');
      await composer.fill('允许这一次');
      await composer.dispatchEvent('keydown',{key:'Enter',isComposing:true});
      await composer.press('Shift+Enter');
      assert.equal(await composer.inputValue(),'允许这一次\n');
      assert.deepEqual(decisions(),expected);
      await button('允许这一次').waitFor();
      assert(await button('停止').isEnabled());
      assert.equal(await button('排队').count(),0);
      assert.equal(await button('插话').count(),0);
      await capture('approval-create');
      await composer.press('Enter');
      await cleared();
      expected.push(chat('once','允许这一次\n'));
      assert.deepEqual(decisions(),expected);

      await next('session');
      await composer.fill('会话允许');
      await button('会话允许').click();
      await cleared();
      expected.push(chat('session','会话允许'));
      await next('old');
      await composer.fill('允许这一次');
      decideKernel({request:'kernel-old'});
      await next('changed');
      const expired = page.getByRole('alert').filter({hasText:'审批已失效'});
      const cardChanged = page.getByRole('alert').filter({hasText:'审批已变更，请清空后重新输入'});
      await cardChanged.waitFor();
      await composer.press('Enter');
      // 换卡后增删尾随空格不得改绑新卡（issue #203）。
      await composer.press('Space');
      await cardChanged.waitFor();
      await composer.press('Enter');
      assert.equal(await composer.inputValue(),'允许这一次 ');
      assert.deepEqual(decisions(),expected);
      // 清空重输后才绑定新卡。
      await composer.fill('');
      await composer.fill('会话允许');
      await button('会话允许').waitFor();
      await ensureSidebarOpen();
      await other.click();
      await card.getByText('approval-fixture-file',{exact:true}).waitFor();
      await composer.fill('允许这一次');
      await button('排队').waitFor();
      assert.equal(await button('允许这一次').count(),0,'legacy approval remains button-only');
      await ensureSidebarOpen();
      await alpha.click();
      await waitCard('changed');
      await expired.waitFor();
      await composer.press('Enter');
      assert.equal(await composer.inputValue(),'会话允许');

      await composer.fill('允许这一次');
      await ensureSidebarOpen();
      await other.click();
      await card.getByText('approval-fixture-file',{exact:true}).waitFor();
      await button('交接').click();
      await handoff.getByRole('combobox',{name:'目标会话'}).selectOption('t1');
      await handoff.getByRole('textbox',{name:'交接内容'}).fill('请继续检查');
      await handoff.getByRole('button',{name:'预览交接'}).click();
      await handoff.getByRole('checkbox',{name:'追加到现有草稿'}).check();
      await applyHandoff.click();
      await waitCard('changed');
      assert.equal(await composer.inputValue(),'允许这一次\n\n请继续检查');
      await button('撤销交接').click();
      await expired.waitFor();
      await composer.press('Enter');
      assert.deepEqual(decisions(),expected);

      await composer.fill('');
      await card.press('Enter');
      await cleared();
      expected.push(gui('changed','allow_once'));
      await next('escape');
      await card.press('Escape');
      await cleared();
      expected.push(gui('escape','deny'));
      // 打字中途换卡：敲完最后一个字不得改绑新卡（issue #203）。
      await next('typing');
      await composer.fill('允许这一');
      decideKernel({request:'kernel-typing'});
      await next('typing-changed');
      await composer.focus();
      await page.keyboard.type('次');
      assert.equal(await composer.inputValue(),'允许这一次');
      await cardChanged.waitFor();
      await composer.press('Enter');
      assert.deepEqual(decisions(),expected);
      await composer.fill('');
      await card.press('Enter');
      await cleared();
      expected.push(gui('typing-changed','allow_once'));
      await next('expired');
      await composer.fill('拒绝');
      await composer.press('Enter');
      await page.getByText(/审批已失效/).waitFor();
      assert.equal(await composer.inputValue(),'拒绝');
      expected.push(chat('expired','拒绝'));
      emit('permission.decision',{reqId:'kernel-expired'});
      emit('tool.result',{turnId:'turn-expired',callId:'expired',status:'failed',durationMs:12,
        outputPreview:'审批已失效'});
      await next('deny');
      await cardChanged.waitFor();
      await composer.fill('');
      await composer.fill('拒绝');
      await composer.press('Enter');
      await cleared();
      expected.push(chat('deny','拒绝'));
      await ensureSidebarOpen();
      await targetHandoff.click();
      await page.getByText('beta-transcript',{exact:true}).waitFor();
      await ensureSidebarOpen();
      await alpha.click();
      const reason = page.getByText(denial,{exact:false});
      await reason.last().waitFor();
      await button('发送').waitFor();
      assert.equal(await reason.count(),2,'one reason per GUI and chat denial');
      assert.equal(await page.getByText('已保留原文件。',{exact:true}).count(),2);
      assert.equal(await page.getByText(/模型中断/).count(),0);
      assert.equal(await page.getByText(/vela_create.*运行中/).count(),0);
      assert.equal(await page.getByText('hidden-success-output').count(),0);
      assert.equal(await card.count(),0);
      assert.deepEqual(decisions(),expected);
      await capture('approval-denied-replay');
      console.log('PASS bound builtin replies, stale drafts, GUI shortcuts, IME, denial replay and exact IPC separation');
    }
    {
      // v0.1.1011: memory editing, skill trust/feedback and explicit external install.
      activeEnvironment = '';
      environmentHome = 'C:/fixture/vela-home';
      failPrompt = false;
      const personalTask = task('p1', 'a', 'READY_FOR_REVIEW', 'memory/skills', '记忆与技能验收');
      liveTasks = [...liveTasks.filter((item) => item.id !== 'p1'), personalTask];
      await page.evaluate(() => window.velaRefreshFixture());
      await ensureSidebarOpen();
      const personalSession = sidebar.getByRole('button', { name: /^记忆与技能验收/ });
      await personalSession.click();
      await page.getByRole('heading', { name: '记忆与技能验收', exact: true }).waitFor();
      const refresh = () => page.evaluate(() => window.velaRefreshFixture());
      const waitUntil = async (predicate, message) => {
        for (let i = 0; i < 120; i += 1) {
          if (await predicate()) return;
          await delay(25);
        }
        assert.fail(message);
      };
      const waitEnabled = (locator) => waitUntil(() => locator.isEnabled(), 'control did not become enabled');
      const personalCalls = (cmd) => calls.filter(([name]) => name === cmd);
      const settings = page.getByRole('dialog', { name: '设置' });
      const openSettings = async () => {
        if (!(await settings.isVisible())) await sidebar.getByRole('button', { name: '设置', exact: true }).click();
        await settings.waitFor();
      };
      const closeSettings = async () => {
        await page.keyboard.press('Escape');
        await settings.waitFor({ state: 'hidden' });
      };
      const tab = (name) => settings.getByRole('tab', { name, exact: true });

      // Memory: status, scoped draft preservation, warnings, conflict reload and stale layers.
      await openSettings();
      await tab('记忆').click();
      const memoryText = settings.getByRole('textbox', { name: '记忆内容', exact: true });
      const saveMemory = settings.getByRole('button', { name: '保存记忆', exact: true });
      const reloadMemory = settings.getByRole('button', { name: '重新加载', exact: true });
      const enableMemory = settings.getByRole('checkbox', { name: '为此会话启用记忆注入', exact: true });
      const projectMemory = settings.getByRole('checkbox', { name: '编辑项目记忆', exact: true });
      await memoryText.waitFor();
      await settings.getByTestId('memory-location').filter({ hasText: 'memory/INDEX.md' }).waitFor();
      assert.match(await settings.getByTestId('memory-stats').innerText(), /字节数：12 · 非空行：1/);
      assert.equal(await memoryText.inputValue(), '个人偏好');
      assert.equal(await enableMemory.isChecked(), false);
      assert(await saveMemory.isDisabled());
      await settings.getByText('记忆已关闭，开启后可保存。', { exact: true }).waitFor();

      await projectMemory.click();
      await waitUntil(() => projectMemory.isChecked(), 'project memory checkbox did not switch on');
      await settings.getByTestId('memory-location').filter({ hasText: 'projects/p1/memory/INDEX.md' }).waitFor();
      await waitUntil(async () => await memoryText.inputValue() === '项目甲', 'project memory did not load');
      await projectMemory.click();
      await waitUntil(async () => !(await projectMemory.isChecked()), 'project memory checkbox did not switch off');
      await settings.getByTestId('memory-location').filter({ hasText: 'memory/INDEX.md' }).waitFor();
      await waitUntil(async () => await memoryText.inputValue() === '个人偏好', 'personal memory did not load');

      personal.fail('vela_set_memory', 'p1', '切换失败');
      await enableMemory.click();
      await settings.getByRole('alert').filter({ hasText: '切换失败' }).waitFor();
      assert.equal(await enableMemory.isChecked(), false, 'failed toggle must keep the Core state');
      await enableMemory.click();
      await waitUntil(() => enableMemory.isChecked(), 'memory toggle did not become checked');
      await settings.getByText('记忆已关闭，开启后可保存。', { exact: true }).waitFor({ state: 'hidden' });

      await memoryText.fill('草稿保留');
      const snapshotReadsBefore = personalCalls('vela_snapshot').length;
      await refresh();
      await waitUntil(() => personalCalls('vela_snapshot').length > snapshotReadsBefore, 'refresh did not run');
      await delay(60);
      assert.equal(await memoryText.inputValue(), '草稿保留', 'background refresh must not overwrite an unsaved draft');

      personal.memory.personal = 'a'.repeat(12288);
      await reloadMemory.click();
      await settings.getByTestId('memory-warning').filter({ hasText: '记忆接近 16 KiB 上限，请整理' }).waitFor();
      assert.match(await settings.getByTestId('memory-stats').innerText(), /字节数：12288/);
      await memoryText.fill('x'.repeat(16385));
      await settings.getByTestId('memory-warning').filter({ hasText: '记忆超过 16 KiB，无法保存' }).waitFor();
      assert(await saveMemory.isDisabled(), 'draft over 16 KiB must not be saveable');

      await memoryText.fill('我的草稿');
      personal.memory.personal = '别处内容';
      await saveMemory.click();
      await settings.getByRole('alert').filter({ hasText: '记忆已在别处修改，请重新加载' }).waitFor();
      assert.equal(await memoryText.inputValue(), '我的草稿', 'conflict must preserve the draft');
      assert(await saveMemory.isDisabled(), 'conflict must require an explicit reload');
      await reloadMemory.click();
      await waitUntil(async () => await memoryText.inputValue() === '别处内容', 'reload did not show the new baseline');
      assert.equal(await settings.getByRole('alert').filter({ hasText: '记忆已在别处修改，请重新加载' }).count(), 0);
      assert.equal(personal.memory.personal, '别处内容', 'reload must not auto-save');
      await memoryText.fill('重新确认');
      await saveMemory.click();
      await settings.getByRole('status').filter({ hasText: '已保存' }).waitFor();
      assert.equal(personal.memory.personal, '重新确认');

      personal.memory.personal = 'x'.repeat(16385);
      await reloadMemory.click();
      await settings.getByTestId('memory-oversized').filter({ hasText: '记忆超过 16 KiB，请在文件中整理后重新加载' }).waitFor();
      assert.equal(await memoryText.count(), 0, 'oversized memory must hide the editor');
      assert.match(await settings.getByTestId('memory-location').innerText(), /来源：\s*memory\/INDEX\.md/);
      personal.memory.personal = '恢复内容';
      await reloadMemory.click();
      await memoryText.waitFor();
      await waitUntil(async () => await memoryText.inputValue() === '恢复内容', 'restored memory did not reload');

      delete personal.memory.personal;
      await reloadMemory.click();
      await settings.getByTestId('memory-stats').filter({ hasText: '字节数：0 · 非空行：0' }).waitFor();
      assert.equal(await memoryText.inputValue(), '');
      personal.memory.personal = '个人旧';
      personal.memory.p1 = '项目新';
      await reloadMemory.click();
      await memoryText.waitFor();
      const staleLayer = personal.hold('vela_memory_status', 'p1');
      await reloadMemory.click();
      await staleLayer.requested.promise;
      await projectMemory.click();
      await waitUntil(() => projectMemory.isChecked(), 'project memory checkbox did not switch on during reload');
      await settings.getByTestId('memory-location').filter({ hasText: 'projects/p1/memory/INDEX.md' }).waitFor();
      staleLayer.release.resolve();
      await delay(80);
      assert.match(await settings.getByTestId('memory-location').innerText(), /来源：\s*projects\/p1\/memory\/INDEX\.md/);
      assert.equal(await memoryText.inputValue(), '项目新', 'late personal status must not overwrite the selected project layer');
      await projectMemory.click();
      await waitUntil(async () => !(await projectMemory.isChecked()), 'project memory checkbox did not switch off after reload');
      await settings.getByTestId('memory-location').filter({ hasText: 'memory/INDEX.md' }).waitFor();
      await memoryText.waitFor();
      await closeSettings();
      console.log('PASS memory status, warnings, conflict draft reload, scoped layer switch and stale response isolation');

      // Skills: empty state, generation, trust preview, trust/untrust, toggles and stale task results.
      await openSettings();
      await tab('技能').click();
      await settings.getByText('还没有技能。', { exact: true }).waitFor();
      await settings.getByRole('button', { name: '生成内置技能', exact: true }).click();
      await settings.getByRole('status').filter({ hasText: '已生成内置技能' }).waitFor();
      const velaRow = settings.locator('[data-testid="skill-row"][data-skill-name="vela"]');
      await velaRow.waitFor();
      assert.match(await velaRow.innerText(), /仅供外部安装/);
      assert.equal(await velaRow.getByRole('checkbox').count(), 0);
      assert.equal(await velaRow.getByRole('button', { name: /信任/ }).count(), 0);
      assert.equal(personalCalls('vela_generate_skill').length, 1);

      personal.skills.push({ ...personal.review });
      await settings.getByRole('button', { name: '刷新', exact: true }).click();
      const reviewRow = settings.locator('[data-testid="skill-row"][data-skill-name="review"]');
      await reviewRow.waitFor();
      assert.match(await reviewRow.innerText(), /未信任/);
      await reviewRow.getByRole('button', { name: '展开 review', exact: true }).click();
      await reviewRow.getByText('审查改动', { exact: true }).waitFor();
      assert.match(await reviewRow.innerText(), /来源：local/);
      assert.match(await reviewRow.innerText(), /触发 0 次 · 暂无反馈/);
      assert.equal(await reviewRow.getByRole('checkbox', { name: '启用技能 review', exact: true }).isChecked(), true);

      await reviewRow.getByRole('button', { name: '信任技能 review', exact: true }).click();
      await reviewRow.getByText('授权预览', { exact: true }).waitFor();
      assert.match(await reviewRow.innerText(), new RegExp('摘要：' + personal.preview.digest));
      assert.match(await reviewRow.innerText(), /SKILL\.md/);
      assert.match(await reviewRow.innerText(), /references\/check\.md/);
      assert.match(await reviewRow.innerText(), /仅包含以上文件，其他文件不会读取或安装/);
      assert.equal(personalCalls('vela_trust_skill').length, 0);
      await reviewRow.getByRole('button', { name: '取消信任 review', exact: true }).click();
      assert.equal(await reviewRow.getByText('授权预览', { exact: true }).count(), 0);
      assert.equal(personalCalls('vela_trust_skill').length, 0);

      await reviewRow.getByRole('button', { name: '信任技能 review', exact: true }).click();
      await reviewRow.getByRole('button', { name: '确认信任', exact: true }).click();
      await settings.getByRole('status').filter({ hasText: '已信任' }).waitFor();
      assert.deepEqual(personalCalls('vela_trust_skill').at(-1), [
        'vela_trust_skill', { task: 'p1', name: 'review', digest: personal.preview.digest },
      ]);
      await reviewRow.getByRole('button', { name: '撤销信任 review', exact: true }).waitFor();
      assert.match(await reviewRow.innerText(), /已信任/);
      await reviewRow.getByRole('button', { name: '撤销信任 review', exact: true }).click();
      await settings.getByRole('status').filter({ hasText: '已撤销信任' }).waitFor();
      assert.deepEqual(personalCalls('vela_trust_skill').at(-1), [
        'vela_trust_skill', { task: 'p1', name: 'review', digest: null },
      ]);
      await reviewRow.getByRole('button', { name: '信任技能 review', exact: true }).click();
      await reviewRow.getByRole('button', { name: '确认信任', exact: true }).click();
      await settings.getByRole('status').filter({ hasText: '已信任' }).waitFor();

      const globalToggle = reviewRow.getByRole('checkbox', { name: '启用技能 review', exact: true });
      await globalToggle.click();
      await waitUntil(() => personalCalls('vela_set_skill_enabled').some(([, args]) => args.task === null && args.name === 'review' && args.enabled === false), 'global disable was not sent');
      await waitUntil(async () => !(await globalToggle.isChecked()), 'global disable checkbox did not update');
      await waitUntil(async () => (await reviewRow.innerText()).includes('已禁用'), 'global disable state did not render');
      await globalToggle.click();
      await waitUntil(() => personalCalls('vela_set_skill_enabled').some(([, args]) => args.task === null && args.name === 'review' && args.enabled === true), 'global enable was not sent');
      await waitUntil(() => globalToggle.isChecked(), 'global enable checkbox did not update');
      await waitUntil(async () => (await reviewRow.innerText()).includes('已启用'), 'global enable state did not render');
      const repoSelect = reviewRow.getByRole('combobox', { name: '仓库启用 review', exact: true });
      await repoSelect.selectOption('disabled');
      await waitUntil(() => personalCalls('vela_set_skill_enabled').some(([, args]) => args.task === 'p1' && args.name === 'review' && args.enabled === false), 'repo disable was not sent');
      await repoSelect.selectOption('enabled');
      await waitUntil(() => personalCalls('vela_set_skill_enabled').some(([, args]) => args.task === 'p1' && args.name === 'review' && args.enabled === true), 'repo enable was not sent');
      await repoSelect.selectOption('inherit');
      await waitUntil(() => personalCalls('vela_set_skill_enabled').some(([, args]) => args.task === 'p1' && args.name === 'review' && args.enabled === null), 'repo inherit was not sent');

      personal.skills.push(
        { ...personal.review, name: 'bad', valid: false, version: '', reason: '描述不能为空' },
        { ...personal.review, name: 'explicit', version: '', disableModelInvocation: true, description: '显式技能' },
      );
      await settings.getByRole('button', { name: '刷新', exact: true }).click();
      const badRow = settings.locator('[data-testid="skill-row"][data-skill-name="bad"]');
      await badRow.waitFor();
      assert.match(await badRow.innerText(), /无效/);
      await badRow.getByRole('button', { name: '展开 bad', exact: true }).click();
      await badRow.getByText('描述不能为空', { exact: true }).waitFor();
      const explicitRow = settings.locator('[data-testid="skill-row"][data-skill-name="explicit"]');
      await explicitRow.waitFor();
      assert.match(await explicitRow.innerText(), /未标版本/);
      await explicitRow.getByRole('button', { name: '展开 explicit', exact: true }).click();
      await explicitRow.getByText('仅显式调用', { exact: true }).waitFor();

      const staleSkills = personal.hold('vela_skills', 'p1');
      await settings.getByRole('button', { name: '刷新', exact: true }).click();
      await staleSkills.requested.promise;
      await closeSettings();
      await sidebar.getByRole('button', { name: /^修复登录 Alpha/ }).click();
      await page.getByRole('heading', { name: '修复登录 Alpha', exact: true }).waitFor();
      await openSettings();
      await tab('技能').click();
      const t1Review = settings.locator('[data-testid="skill-row"][data-skill-name="review"]');
      await t1Review.waitFor();
      assert.match(await t1Review.innerText(), /未信任/);
      await t1Review.getByRole('button', { name: '展开 review', exact: true }).click();
      await t1Review.getByRole('button', { name: '信任技能 review', exact: true }).waitFor();
      staleSkills.release.resolve();
      await delay(80);
      assert.match(await t1Review.innerText(), /未信任/, 'late p1 trust state must not cross into t1');
      assert.equal(await t1Review.getByRole('button', { name: '信任技能 review', exact: true }).count(), 1);
      await closeSettings();
      await personalSession.click();
      await page.getByRole('heading', { name: '记忆与技能验收', exact: true }).waitFor();
      console.log('PASS skill discovery, trust preview cancel/confirm, revoke, toggles, invalid/explicit rows and stale task isolation');

      // Install: explicit preview, target selection preserved, cancel/confirm, already-installed and failure.
      await openSettings();
      await tab('技能').click();
      const installRow = settings.locator('[data-testid="skill-row"][data-skill-name="review"]');
      await installRow.waitFor();
      if (await installRow.getByRole('button', { name: '展开 review', exact: true }).count()) {
        await installRow.getByRole('button', { name: '展开 review', exact: true }).click();
      }
      const installTarget = installRow.getByRole('combobox', { name: '安装目标 review', exact: true });
      await installTarget.selectOption('agents');
      await installRow.getByRole('button', { name: '预览安装', exact: true }).click();
      await installRow.getByText('安装预览', { exact: true }).waitFor();
      assert.match(await installRow.innerText(), /目标：C:\/Users\/long-profile-.*\/\.agents\/skills\/review/);
      assert.match(await installRow.innerText(), /文件数：2/);
      assert.match(await installRow.innerText(), /所有项目可用，撤销信任不会删除副本/);
      assert.equal(personalCalls('vela_install_skill').length, 0);
      await installRow.getByRole('button', { name: '取消安装 review', exact: true }).click();
      assert.equal(await installRow.getByText('安装预览', { exact: true }).count(), 0);

      personal.fail('vela_preview_skill_install', 'p1', '用户目录不可用', 'claude');
      await installTarget.selectOption('claude');
      await installRow.getByRole('button', { name: '预览安装', exact: true }).click();
      await settings.getByRole('alert').filter({ hasText: '用户目录不可用' }).waitFor();
      assert.equal(await installTarget.inputValue(), 'claude');
      const skillsRefreshBefore = personalCalls('vela_skills').length;
      await settings.getByRole('button', { name: '刷新', exact: true }).click();
      await waitUntil(() => personalCalls('vela_skills').length > skillsRefreshBefore, 'skills refresh did not run');
      await delay(40);
      assert.equal(await installTarget.inputValue(), 'claude', 'refresh must keep the unsaved install target');
      const heldTarget = personal.hold('vela_preview_skill_install', 'p1', 'agents');
      await installTarget.selectOption('agents');
      await installRow.getByRole('button', { name: '预览安装', exact: true }).click();
      await heldTarget.requested.promise;
      await installTarget.selectOption('claude');
      heldTarget.release.resolve();
      await delay(80);
      assert.equal(await installTarget.inputValue(), 'claude');
      assert.equal(await installRow.getByText('安装预览', { exact: true }).count(), 0,
        'late preview for an abandoned target must be discarded');
      const heldInstall = personal.hold('vela_preview_skill_install', 'p1', 'agents');
      await installTarget.selectOption('agents');
      await installRow.getByRole('button', { name: '预览安装', exact: true }).click();
      await heldInstall.requested.promise;
      await closeSettings();
      await sidebar.getByRole('button', { name: /^修复登录 Alpha/ }).click();
      await page.getByRole('heading', { name: '修复登录 Alpha', exact: true }).waitFor();
      await openSettings();
      await tab('技能').click();
      const t1InstallRow = settings.locator('[data-testid="skill-row"][data-skill-name="review"]');
      await t1InstallRow.waitFor();
      await t1InstallRow.getByRole('button', { name: '展开 review', exact: true }).click();
      await t1InstallRow.getByRole('button', { name: '预览安装', exact: true }).waitFor();
      heldInstall.release.resolve();
      await delay(80);
      assert.equal(await t1InstallRow.getByText('安装预览', { exact: true }).count(), 0,
        'late p1 install preview must not cross into t1');
      await closeSettings();
      await personalSession.click();
      await page.getByRole('heading', { name: '记忆与技能验收', exact: true }).waitFor();
      await openSettings();
      await tab('技能').click();
      await installRow.waitFor();
      if (await installRow.getByRole('button', { name: '展开 review', exact: true }).count()) {
        await installRow.getByRole('button', { name: '展开 review', exact: true }).click();
      }
      await installTarget.selectOption('claude');
      await installRow.getByRole('button', { name: '预览安装', exact: true }).click();
      await installRow.getByText('安装预览', { exact: true }).waitFor();
      assert.match(await installRow.innerText(), /目标：C:\/Users\/long-profile-.*\/\.claude\/skills\/review/);
      await installRow.getByRole('button', { name: '确认安装', exact: true }).click();
      await settings.getByRole('status').filter({ hasText: '已复制' }).waitFor();
      assert.deepEqual(personalCalls('vela_install_skill').at(-1), [
        'vela_install_skill', { task: 'p1', preview: personal.installPreview('claude') },
      ]);
      await installRow.getByRole('button', { name: '预览安装', exact: true }).click();
      await installRow.getByRole('button', { name: '确认安装', exact: true }).click();
      await settings.getByRole('status').filter({ hasText: '已安装相同版本' }).waitFor();
      assert.equal(personalCalls('vela_install_skill').length, 2);
      personal.fail('vela_install_skill', 'p1', '目标已存在，未覆盖');
      await installRow.getByRole('button', { name: '预览安装', exact: true }).click();
      await installRow.getByRole('button', { name: '确认安装', exact: true }).click();
      await settings.getByRole('alert').filter({ hasText: '目标已存在，未覆盖' }).waitFor();
      await installRow.getByRole('button', { name: '取消安装 review', exact: true }).click();
      if (await velaRow.getByRole('button', { name: '展开 vela', exact: true }).count()) {
        await velaRow.getByRole('button', { name: '展开 vela', exact: true }).click();
      }
      const velaInstallTarget = velaRow.getByRole('combobox', { name: '安装目标 vela', exact: true });
      await velaInstallTarget.selectOption('agents');
      assert(await velaRow.getByRole('button', { name: '预览安装', exact: true }).isDisabled(), 'untrusted vela must not be installable');
      await velaRow.getByText('当前仓库未信任此技能，请先信任后安装', { exact: true }).waitFor();
      await closeSettings();
      console.log('PASS explicit install preview, long target, cancel/confirm, idempotent already-installed, failure and vela external-only');

      // Chat: /skill: queue, memory candidate conflict/ignore/close, warning and skill feedback.
      liveTasks = liveTasks.map((item) => item.id === 'p1' ? { ...item, state: 'WORKING', accepting_prompts: true, accepting_steers: true } : item);
      await refresh();
      await page.getByRole('heading', { name: '记忆与技能验收', exact: true }).waitFor();
      const p1Composer = page.getByRole('textbox', { name: '消息草稿', exact: true });
      await page.evaluate(() => { window.velaRenderCounts = { sidebar: 0, composer: 0 }; });
      await p1Composer.fill('a');
      await page.evaluate(() => { window.velaRenderCounts.sidebar = window.velaRenderCounts.composer = 0; });
      await p1Composer.pressSequentially('12345678901234567890');
      const renders = await page.evaluate(() => {
        const { sidebar, composer } = window.velaRenderCounts;
        delete window.velaRenderCounts;
        return { sidebar, composer };
      });
      assert.equal(renders.sidebar, 0);
      assert(renders.composer >= 20);
      console.log('PASS composer typing over 20 keys leaves the sidebar untouched', renders);
      await page.evaluate(() => { window.velaRenderCounts = {sidebar: 0, composer: 0}; });
      await p1Composer.fill('保留草稿');
      await page.evaluate(() => { window.velaRenderCounts.sidebar = window.velaRenderCounts.composer = 0; });
      for (const chunk of ['流式', '文本', '完成']) {
        personal.emit('p1', 'message.delta', {role:'agent', turnId:'stream-test', chunk});
        await refresh();
        await page.getByText(new RegExp(chunk + '$')).first().waitFor();
      }
      await page.getByText('流式文本完成', {exact:true}).waitFor();
      assert.equal(await p1Composer.inputValue(), '保留草稿');
      const streamRenders = await page.evaluate(() => {
        const {sidebar, composer} = window.velaRenderCounts;
        delete window.velaRenderCounts;
        return {sidebar, composer};
      });
      assert.deepEqual(streamRenders, {sidebar:0, composer:0});
      console.log('PASS streaming leaves the draft and sidebar untouched', streamRenders);
      await p1Composer.fill('继续检查');
      await page.getByRole('button', { name: '插话', exact: true }).waitFor();
      const beforeSteer = personalCalls('vela_steer').length;
      await p1Composer.press('Enter');
      await waitUntil(() => personalCalls('vela_steer').length > beforeSteer, 'builtin steer was not sent');
      assert.deepEqual(personalCalls('vela_steer').at(-1), ['vela_steer', { task: 'p1', text: '继续检查' }]);
      await waitUntil(async () => await p1Composer.inputValue() === '', 'steer draft was not cleared');
      await p1Composer.fill('/skill:review 审查改动');
      await page.getByRole('button', { name: '排队', exact: true }).waitFor();
      assert.equal(await page.getByRole('button', { name: '插话', exact: true }).count(), 0);
      assert.equal(await p1Composer.getAttribute('placeholder'), '排队发送…');
      const queueBefore = personalCalls('vela_queue').length;
      await p1Composer.press('Enter');
      await waitUntil(() => personalCalls('vela_queue').length > queueBefore, 'queued /skill: was not sent');
      assert.deepEqual(personalCalls('vela_queue').at(-1), ['vela_queue', { task: 'p1', text: '/skill:review 审查改动' }]);
      assert.equal(personalCalls('vela_prompt').filter(([, args]) => args.task === 'p1').length, 0);

      liveTasks = liveTasks.map((item) => item.id === 'p1' ? { ...item, state: 'READY_FOR_REVIEW', accepting_prompts: true } : item);
      await refresh();
      await page.getByRole('button', { name: '发送', exact: true }).waitFor();
      await p1Composer.fill('/skill:review 审查改动');
      const promptBefore = personalCalls('vela_prompt').length;
      await p1Composer.press('Enter');
      await waitUntil(() => personalCalls('vela_prompt').length > promptBefore, 'idle /skill: was not prompted');
      assert.deepEqual(personalCalls('vela_prompt').at(-1), ['vela_prompt', { task: 'p1', text: '/skill:review 审查改动' }]);

      const acpTask = { ...task('p2', 'a', 'WORKING', 'acp/skill', 'ACP 技能验收'), engine: 'extra' };
      liveTasks = [...liveTasks.filter((item) => item.id !== 'p2'), acpTask];
      await refresh();
      await sidebar.getByRole('button', { name: /^ACP 技能验收/ }).click();
      await page.getByRole('heading', { name: 'ACP 技能验收', exact: true }).waitFor();
      const acpComposer = page.getByRole('textbox', { name: '消息草稿', exact: true });
      await acpComposer.fill('/skill:review 审查改动');
      assert.equal(await page.getByRole('button', { name: '插话', exact: true }).count(), 0);
      const steerBefore = personalCalls('vela_steer').length;
      const acpQueued = personalCalls('vela_queue').length;
      await acpComposer.press('Enter');
      await waitUntil(() => personalCalls('vela_queue').length > acpQueued, 'ACP follow-up was not queued');
      assert.equal(personalCalls('vela_steer').length, steerBefore);
      assert.deepEqual(personalCalls('vela_queue').at(-1), ['vela_queue', { task: 'p2', text: '/skill:review 审查改动' }]);
      await personalSession.click();
      await page.getByRole('heading', { name: '记忆与技能验收', exact: true }).waitFor();

      personal.enabled.add('p1');
      personal.memory.personal = '个人基线';
      personal.memory.p1 = '项目基线';
      personal.suggest('p1', 'turn-1', '建议记住：发布前运行检查');
      await refresh();
      const candidate1 = page.locator('[data-testid="memory-candidate"][data-turn="turn-1"]');
      await candidate1.waitFor();
      assert.equal((await candidate1.locator('summary').innerText()).trim(), '建议记住');
      await candidate1.locator('summary').click();
      const suggestion1 = candidate1.getByRole('textbox', { name: '记忆建议', exact: true });
      await suggestion1.waitFor();
      await waitEnabled(candidate1.getByRole('button', { name: '保存', exact: true }));
      assert.equal(await candidate1.getByRole('button', { name: '项目', exact: true }).getAttribute('aria-pressed'), 'true');
      assert.equal(await candidate1.getByRole('button', { name: '个人', exact: true }).getAttribute('aria-pressed'), 'false');
      await suggestion1.fill('编辑后的候选');
      await candidate1.getByRole('button', { name: '个人', exact: true }).click();
      await waitUntil(() => personalCalls('vela_memory').some(([, args]) => args.task === 'p1' && args.project === false), 'personal layer was not re-read');
      await waitEnabled(candidate1.getByRole('button', { name: '保存', exact: true }));
      await candidate1.getByRole('button', { name: '保存', exact: true }).click();
      await page.getByText('已保存记忆建议', { exact: true }).waitFor();
      await candidate1.waitFor({ state: 'hidden' });
      assert.equal(personal.memory.personal, '个人基线\n编辑后的候选');
      assert.deepEqual(personalCalls('vela_resolve_memory_candidate').at(-1), [
        'vela_resolve_memory_candidate', { task: 'p1', turn: 'turn-1', save: { project: false, expected: '个人基线', text: '编辑后的候选' } },
      ]);

      personal.suggest('p1', 'turn-2', '第二条候选');
      await refresh();
      const candidate2 = page.locator('[data-testid="memory-candidate"][data-turn="turn-2"]');
      await candidate2.waitFor();
      await candidate2.locator('summary').click();
      const suggestion2 = candidate2.getByRole('textbox', { name: '记忆建议', exact: true });
      await suggestion2.waitFor();
      await waitEnabled(candidate2.getByRole('button', { name: '保存', exact: true }));
      await suggestion2.fill('保留草稿');
      personal.memory.p1 = '外部修改';
      await candidate2.getByRole('button', { name: '保存', exact: true }).click();
      await candidate2.getByRole('alert').filter({ hasText: '记忆已在别处修改，请重新加载' }).waitFor();
      assert.equal(await suggestion2.inputValue(), '保留草稿');
      assert.equal(await candidate2.getByRole('button', { name: '项目', exact: true }).getAttribute('aria-pressed'), 'true');
      const readsBefore = personalCalls('vela_memory').length;
      await candidate2.getByRole('button', { name: '重新读取', exact: true }).click();
      await waitUntil(() => personalCalls('vela_memory').length > readsBefore, 'candidate reload did not re-read expected');
      await delay(40);
      await waitEnabled(candidate2.getByRole('button', { name: '保存', exact: true }));
      await candidate2.getByRole('button', { name: '保存', exact: true }).click();
      await candidate2.waitFor({ state: 'hidden' });
      assert.equal(personal.memory.p1, '外部修改\n保留草稿');

      const beforeIgnore = personal.memory.p1;
      personal.suggest('p1', 'turn-3', '要忽略的候选');
      await refresh();
      const candidate3 = page.locator('[data-testid="memory-candidate"][data-turn="turn-3"]');
      await candidate3.waitFor();
      await candidate3.locator('summary').click();
      await waitEnabled(candidate3.getByRole('button', { name: '忽略', exact: true }));
      await candidate3.getByRole('button', { name: '忽略', exact: true }).click();
      await page.getByText('已忽略记忆建议', { exact: true }).waitFor();
      await candidate3.waitFor({ state: 'hidden' });
      assert.equal(personal.memory.p1, beforeIgnore);
      assert.deepEqual(personalCalls('vela_resolve_memory_candidate').at(-1), [
        'vela_resolve_memory_candidate', { task: 'p1', turn: 'turn-3', save: null },
      ]);

      personal.suggest('p1', 'turn-4', '关闭前的候选');
      await refresh();
      const candidate4 = page.locator('[data-testid="memory-candidate"][data-turn="turn-4"]');
      await candidate4.waitFor();
      await sidebar.getByRole('button', { name: /^修复登录 Alpha/ }).click();
      await page.getByRole('heading', { name: '修复登录 Alpha', exact: true }).waitFor();
      await personalSession.click();
      await page.getByRole('heading', { name: '记忆与技能验收', exact: true }).waitFor();
      await candidate4.waitFor();
      await candidate4.locator('summary').click();
      const suggestion4 = candidate4.getByRole('textbox', { name: '记忆建议', exact: true });
      await suggestion4.waitFor();
      await waitUntil(async () => await suggestion4.inputValue() === '关闭前的候选', 'candidate body did not survive a task switch');
      await openSettings();
      await tab('记忆').click();
      await enableMemory.waitFor();
      await enableMemory.click();
      await waitUntil(() => personalCalls('vela_set_memory').some(([, args]) => args.task === 'p1' && args.enabled === false), 'memory disable was not sent');
      await waitUntil(async () => !(await enableMemory.isChecked()), 'memory checkbox did not switch off');
      await closeSettings();
      await candidate4.waitFor({ state: 'hidden' });
      personal.enabled.add('p1');
      personal.emit('p1', 'memory.switch', { enabled: true });

      const act1 = personal.emit('p1', 'skill.activated', {
        turnId: 'turn-s1', name: 'review', digest: personal.preview.digest, version: '2.1', source: 'local', trigger: 'explicit',
      });
      const act2 = personal.emit('p1', 'skill.activated', {
        turnId: 'turn-s2', name: 'review', digest: personal.preview.digest, version: '2.1', source: 'local', trigger: 'implicit',
      });
      const act3 = personal.emit('p1', 'skill.activated', {
        turnId: 'turn-s3', name: 'review', digest: personal.preview.digest, version: '2.1', source: 'local', trigger: 'explicit',
      });
      await refresh();
      const skill1 = page.locator(`[data-testid="skill-row"][data-activation="${act1}"]`);
      await skill1.waitFor();
      assert.match(await skill1.innerText(), /技能 review · 显式触发/);
      await skill1.getByRole('button', { name: '有用', exact: true }).click();
      await skill1.getByText('已标记有用', { exact: false }).waitFor();
      assert.equal(await skill1.getByRole('button', { name: '有用', exact: true }).count(), 0);
      assert.deepEqual(personalCalls('vela_skill_feedback').at(-1), [
        'vela_skill_feedback', { task: 'p1', activation: act1, useful: true },
      ]);
      const skill2 = page.locator(`[data-testid="skill-row"][data-activation="${act2}"]`);
      await skill2.waitFor();
      assert.match(await skill2.innerText(), /技能 review · 隐式触发/);
      await skill2.getByRole('button', { name: '没用', exact: true }).click();
      await skill2.getByText('已标记没用', { exact: false }).waitFor();
      assert.deepEqual(personalCalls('vela_skill_feedback').at(-1), [
        'vela_skill_feedback', { task: 'p1', activation: act2, useful: false },
      ]);
      await refresh();
      assert.equal(personalCalls('vela_skill_feedback').length, 2, 'replay must not submit duplicate feedback');
      assert.equal(await page.locator('section [data-testid="skill-row"]').count(), 3, 'replay must not duplicate skill rows');

      personal.emit('p1', 'memory.warning', { turnId: 'turn-warn', location: 'memory/INDEX.md', bytes: 16385 });
      await refresh();
      await page.getByText('memory/INDEX.md · 记忆超过 16 KiB，请在文件中整理后重新加载', { exact: true }).waitFor();
      assert(personal.events.get('p1').filter((row) => row.kind === 'memory.suggested')
        .every((row) => !Object.hasOwn(row.data, 'text')), 'candidate body must never be written into events');

      await openSettings();
      await tab('技能').click();
      const feedbackRow = settings.locator('[data-testid="skill-row"][data-skill-name="review"]');
      await feedbackRow.waitFor();
      if (await feedbackRow.getByRole('button', { name: '展开 review', exact: true }).count()) {
        await feedbackRow.getByRole('button', { name: '展开 review', exact: true }).click();
      }
      await waitUntil(async () => (await feedbackRow.innerText()).includes('触发 3 次 · 1 / 2'), 'feedback counts did not render');
      await closeSettings();
      console.log('PASS /skill: queue vs prompt, candidate edit/conflict/ignore/close, warning and replay-safe skill feedback');
    }
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
}
main().catch((error) => {console.error(error); process.exitCode = 1;});
