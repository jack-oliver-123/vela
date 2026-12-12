import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { existsSync, mkdirSync, mkdtempSync, readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { claudeLaunch } from '../packages/velad/src/claude-acp.js';
import { VelaRuntime } from '../packages/velad/src/runtime.js';
import { runGit } from '../packages/worktree-win/src/git.js';

const prefix = process.env.VELA_CLAUDE_ACP_DIR;
if (!prefix) throw new Error('Set VELA_CLAUDE_ACP_DIR to the pinned npm install prefix');
const launch = await claudeLaunch(prefix);
mkdirSync(resolve('release'), { recursive: true });
const home = mkdtempSync(resolve('release/approval-'));
const root = join(home, 'repo');
const target = join(root, 'approval.txt');
mkdirSync(root);
await runGit(root, ['init', '-b', 'main']);
await runGit(root, ['-c', 'user.name=Test', '-c', 'user.email=test@localhost', 'commit', '--allow-empty', '-m', 'base']);
const runtime = new VelaRuntime({ databasePath: ':memory:', agentLaunch: launch, permissionTimeoutMs: 15_000 });
let activeTool = '';
let requests = 0;
const endpoint = createServer(async (request, response) => {
  const chunks: Buffer[] = [];
  for await (const chunk of request) chunks.push(chunk);
  if (!request.url?.startsWith('/v1/messages')) {
    response.writeHead(404).end();
    return;
  }
  if (request.url.includes('count_tokens')) {
    response.writeHead(200, { 'Content-Type': 'application/json' }).end('{"input_tokens":10}');
    return;
  }
  const input = JSON.parse(Buffer.concat(chunks).toString('utf8'));
  const tools = input.tools?.map((tool: { name: string }) => tool.name) ?? [];
  if (tools.some((name: string) => !['Edit', 'Write', 'Read', 'DeferredToolPlaceholder'].includes(name))) {
    response.writeHead(400).end();
    throw new Error('Unexpected tool advertised by restricted adapter');
  }
  const tool = tools.includes(activeTool) ? activeTool : '';
  if (tool) activeTool = '';
  requests++;
  console.log(`Loopback model fixture #${requests}, tools: ${tools.join(', ')}, response: ${tool || 'text'}`);
  const args = tool === 'Edit' ? { file_path: target, old_string: 'one', new_string: 'two' }
    : tool === 'Read' ? { file_path: target } : { file_path: target, content: 'one\n' };
  const block = tool ? { type: 'tool_use', id: `toolu_${requests}`, name: tool, input: {} } : { type: 'text', text: '' };
  const message = { id: `msg_${requests}`, type: 'message', role: 'assistant', content: [], model: input.model,
    stop_reason: null, stop_sequence: null, usage: { input_tokens: 10, output_tokens: 1 } };
  const stop_reason = tool ? 'tool_use' : 'end_turn';
  if (!input.stream) {
    response.writeHead(200, { 'Content-Type': 'application/json' }).end(JSON.stringify({ ...message, stop_reason,
      content: [tool ? { ...block, input: args } : { type: 'text', text: 'Done' }] }));
    return;
  }
  response.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-cache' });
  function send(type: string, data: object = {}) {
    response.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`);
  }
  send('message_start', { message });
  send('content_block_start', { index: 0, content_block: block });
  send('content_block_delta', { index: 0, delta: tool ? { type: 'input_json_delta', partial_json: JSON.stringify(args) } : { type: 'text_delta', text: 'Done' } });
  send('content_block_stop', { index: 0 });
  send('message_delta', { delta: { stop_reason, stop_sequence: null }, usage: { output_tokens: 12 } });
  send('message_stop');
  response.end();
});

await new Promise<void>((done) => endpoint.listen(0, '127.0.0.1', done));
const address = endpoint.address();
assert(address && typeof address === 'object');
Object.assign(launch.env, {
  ANTHROPIC_BASE_URL: `http://127.0.0.1:${address.port}`, ANTHROPIC_API_KEY: 'local-fixture', ANTHROPIC_AUTH_TOKEN: '',
  CLAUDE_CODE_OAUTH_TOKEN: '', CLAUDE_CONFIG_DIR: join(home, 'claude'), HOME: home, USERPROFILE: home,
  CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: '1', DISABLE_TELEMETRY: '1', NO_PROXY: '127.0.0.1,localhost',
  CLAUDE_CODE_USE_BEDROCK: '0', CLAUDE_CODE_USE_VERTEX: '0', CLAUDE_CODE_USE_FOUNDRY: '0',
});
try {
  const diagnostics = await runtime.inspectAgent();
  console.log(diagnostics);
  assert.equal(diagnostics.writeApproval, 'delegated');
  assert(!existsSync(join(root, '.claude')));
  const { repoId } = await runtime.registerRepository({ path: root });
  const task = await runtime.createTask({ repoId, title: 'real ACP permission test', execMode: 'local' });
  const bytes = () => existsSync(target) ? readFileSync(target, 'utf8') : undefined;
  for (const [tool, decision] of [['Write', 'deny'], ['Write', 'allow_once'], ['Read', 'allow_once'], ['Edit', 'deny'], ['Edit', 'allow_once']] as const) {
    const before = bytes();
    const cursor = runtime.db.latestSeq();
    activeTool = tool;
    let finished = false;
    const prompt = runtime.prompt(task.id, `Please use ${tool} on approval.txt`).finally(() => { finished = true; });
    const deadline = Date.now() + 45_000;
    let approved = false;
    while (!finished && Date.now() < deadline) {
      const events = runtime.db.listEvents({ afterSeq: cursor });
      const pending = events.find((event) => event.kind === 'permission.request' && event.payload.options.includes('allow_once'));
      if (pending?.kind === 'permission.request' && !approved) {
        assert.equal(bytes(), before, 'write occurred before decision');
        assert.equal(pending.payload.riskLevel, 'L1');
        assert.equal(resolve(root, pending.payload.target), target);
        runtime.decidePermission(pending.payload.reqId, decision);
        approved = true;
      }
      await delay(20);
    }
    assert(finished, 'ACP prompt exceeded deadline');
    const result = await prompt;
    const events = runtime.db.listEvents({ afterSeq: cursor });
    console.log(tool, decision, result.state, events.map(({ kind }) => kind).join(','));
    for (const event of events) {
      if (event.kind === 'message.delta' && event.payload.role === 'system') console.log(event.payload.chunk);
    }
    assert.equal(result.state, 'READY_FOR_REVIEW');
    assert.equal(activeTool, '');
    if (tool !== 'Read') assert(approved, `${tool} did not request a decision`);
    if (decision === 'deny') assert.equal(bytes(), before);
    else if (tool !== 'Read') {
      const expected = tool === 'Write' ? 'one' : 'two';
      assert.equal(bytes()?.trim(), expected);
      assert((await runtime.getDiff(task.id)).files.some((file) => file.path === 'approval.txt' && file.patch.includes(`+${expected}`)));
    }
  }
  console.log('PASS real Claude ACP CLI, loopback model fixture, no project Write rule');
} finally {
  await runtime.close();
  endpoint.closeAllConnections();
  endpoint.close();
}
