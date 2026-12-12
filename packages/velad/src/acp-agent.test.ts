import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  AcpAgent,
  defaultAgentLaunch,
  type AgentCallbacks,
  type PermissionPrompt,
} from './acp-agent.js';

const cleanup: string[] = [];
const agents: AcpAgent[] = [];

afterEach(async () => {
  for (const agent of agents.splice(0)) {
    try {
      await agent.stop();
    } catch {
      // Best-effort cleanup between tests.
    }
  }
  for (const path of cleanup.splice(0)) {
    rmSync(path, { recursive: true, force: true, maxRetries: 5 });
  }
});

function tempCwd(): string {
  const path = mkdtempSync(join(tmpdir(), 'vela-acp-'));
  cleanup.push(path);
  return path;
}

function makeCallbacks(overrides: Partial<AgentCallbacks> = {}) {
  const deltas: string[] = [];
  const toolCalls: Array<{ name: string }> = [];
  const toolResults: Array<{ status: string }> = [];
  const logs: string[] = [];
  const exits: Array<Error | null> = [];
  const callbacks: AgentCallbacks = {
    onDelta: (chunk) => deltas.push(chunk),
    onToolCall: (event) => toolCalls.push(event),
    onToolResult: (event) => toolResults.push(event),
    onPermission: async () => 'deny',
    onElicitation: async () => ({}),
    onLog: (line) => logs.push(line),
    onExit: (error) => exits.push(error),
    ...overrides,
  };
  return { callbacks, deltas, toolCalls, toolResults, logs, exits };
}

async function waitFor(predicate: () => boolean, timeoutMs = 3000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!predicate()) {
    if (Date.now() >= deadline) throw new Error('timed out waiting for condition');
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

describe('AcpAgent', () => {
  it('negotiates ACP v2 and waits for idle state before finishing a restored turn', async () => {
    const { callbacks, deltas } = makeCallbacks();
    const launch = defaultAgentLaunch();
    const agent = new AcpAgent({ ...launch, preferredProtocol: 2, args: [...launch.args, '--acp-v2'] }, callbacks);
    agents.push(agent);
    const cwd = tempCwd();
    expect(await agent.inspect(cwd)).toMatchObject({ available: true, protocolVersion: 2, canRestore: true });
    const result = await agent.start({
      cwd, externalSessionId: 'mock-v2-session', systemPrompt: '恢复规则', additionalDirectories: [cwd],
      mcpServers: [{ type: 'stdio', name: 'test', command: process.execPath, args: [] }],
    });
    expect(result).toMatchObject({ sessionId: 'mock-v2-session', protocolVersion: 2, restored: true });
    await expect(agent.prompt('验证中文输出')).resolves.toEqual({ stopReason: 'end_turn' });
    expect(deltas).toEqual(['V2 回复：验证中文输出']);
  }, 20_000);

  it('restores an ACP session with explicit context instead of replaying its transcript', async () => {
    const { callbacks, deltas } = makeCallbacks();
    const agent = new AcpAgent(defaultAgentLaunch(), callbacks);
    agents.push(agent);
    const cwd = tempCwd();
    const started = await agent.start({ cwd });
    await agent.stop();
    const restored = await agent.start({
      cwd, externalSessionId: started.sessionId, systemPrompt: '恢复断言', additionalDirectories: [cwd],
      mcpServers: [{ type: 'stdio', name: 'test', command: 'unused', args: [] }],
    });
    expect(restored).toMatchObject({ sessionId: started.sessionId, restored: true, systemPromptApplied: true });
    expect(deltas).toEqual([]);
    await agent.prompt('恢复后的新消息', 'turn-2');
    expect(deltas.join('')).toContain('恢复后的新消息');
    expect(deltas.join('')).not.toContain('历史回放占位');
  }, 20_000);

  it('initializes a real child process, streams UTF-8 deltas, and reports tool events', async () => {
    const { callbacks, deltas, toolCalls, toolResults } = makeCallbacks();
    const agent = new AcpAgent(defaultAgentLaunch(), callbacks);
    agents.push(agent);
    const started = await agent.start({
      cwd: tempCwd(),
      systemPrompt: '仓库规则：保持改动最小。',
    });
    expect(started.sessionId).toMatch(/^mock-session-/);
    expect(started.protocolVersion).toBeGreaterThanOrEqual(1);
    expect(started.systemPromptApplied).toBe(true);

    const result = await agent.prompt('请检查 README 中的中文说明');
    expect(result.stopReason).toBe('end_turn');
    const streamed = deltas.join('');
    expect(streamed).toContain('收到任务');
    expect(streamed).toContain('请检查 README 中的中文说明');
    expect(streamed).toContain('完成');
    expect(toolCalls).toEqual([expect.objectContaining({ name: 'read_file' })]);
    expect(toolResults).toEqual([
      expect.objectContaining({ status: 'completed' }),
    ]);

    await agent.stop();
    expect(agent.running).toBe(false);
    expect(agent.pid).toBeNull();
  }, 20_000);

  it('maps allow_session to allow_once and never forwards allow_always', async () => {
    const promptCalls: PermissionPrompt[] = [];
    const { callbacks, deltas } = makeCallbacks({
      onPermission: async (prompt) => {
        promptCalls.push(prompt);
        return 'allow_session';
      },
    });
    const agent = new AcpAgent(defaultAgentLaunch(), callbacks);
    agents.push(agent);
    await agent.start({ cwd: tempCwd() });
    await agent.prompt('please force push origin main');

    expect(promptCalls).toHaveLength(1);
    expect(promptCalls[0]!.options.map((option) => option.kind)).toEqual([
      'allow_once',
      'allow_always',
      'reject_once',
    ]);
    const streamed = deltas.join('');
    expect(streamed).toContain('optionId=allow-once');
    expect(streamed).not.toContain('optionId=allow-session');
    await agent.stop();
  }, 20_000);

  it('maps deny to the reject option and does not report an approval', async () => {
    const { callbacks, deltas } = makeCallbacks({
      onPermission: async () => 'deny',
    });
    const agent = new AcpAgent(defaultAgentLaunch(), callbacks);
    agents.push(agent);
    await agent.start({ cwd: tempCwd() });
    await agent.prompt('please force push origin main');
    expect(deltas.join('')).not.toContain('审批已收到');
    await agent.stop();
  }, 20_000);

  it('forwards cancel and resolves the active prompt with a cancelled stop reason', async () => {
    const { callbacks, deltas } = makeCallbacks();
    const agent = new AcpAgent(defaultAgentLaunch(), callbacks);
    agents.push(agent);
    await agent.start({ cwd: tempCwd() });

    const prompt = agent.prompt('[slow] 长任务');
    await waitFor(() => deltas.length > 0);
    await agent.cancel();
    const result = await prompt;
    expect(result.stopReason).toBe('cancelled');
    expect(deltas.join('')).toContain('已取消');
    await agent.stop();
  }, 20_000);

  it('stops and confirms the direct child has exited', async () => {
    const { callbacks } = makeCallbacks();
    const agent = new AcpAgent(defaultAgentLaunch(), callbacks);
    agents.push(agent);
    await agent.start({ cwd: tempCwd() });
    const pid = agent.pid;
    expect(typeof pid).toBe('number');
    await agent.stop();
    expect(agent.running).toBe(false);
    expect(agent.pid).toBeNull();
    expect(() => process.kill(pid as number, 0)).toThrow();
  }, 20_000);

  it('cleans up the direct child when startup fails', async () => {
    const { callbacks, exits, logs } = makeCallbacks();
    const agent = new AcpAgent(
      {
        command: process.execPath,
        args: ['-e', 'process.exit(3)'],
        env: {},
      },
      callbacks,
    );
    agents.push(agent);
    await expect(agent.start({ cwd: tempCwd() })).rejects.toThrow(
      /failed to start/,
    );
    expect(agent.running).toBe(false);
    expect(agent.pid).toBeNull();
    expect(exits).toEqual([]);
    expect(logs.join('\n')).not.toContain('SUPER_SECRET');
  }, 20_000);

  it('returns to idle when the process cannot be spawned', async () => {
    const { callbacks } = makeCallbacks();
    const agent = new AcpAgent(defaultAgentLaunch(), callbacks);
    agents.push(agent);
    await expect(
      agent.start({ cwd: join(tempCwd(), 'missing-directory') }),
    ).rejects.toThrow(/failed to start/);
    expect(agent.running).toBe(false);
    expect(agent.pid).toBeNull();
  }, 20_000);

  it('never forwards raw child stderr to logs or exit errors', async () => {
    const { callbacks, logs, exits } = makeCallbacks();
    const agent = new AcpAgent(
      {
        command: process.execPath,
        args: [
          '-e',
          "process.stderr.write('SUPER_SECRET_123\\n'); setTimeout(() => process.exit(1), 50)",
        ],
        env: {},
      },
      callbacks,
    );
    agents.push(agent);
    await expect(agent.start({ cwd: tempCwd() })).rejects.toThrow();
    await new Promise((resolve) => setTimeout(resolve, 100));
    const surfaced = [...logs, ...exits.map((error) => error?.message ?? '')].join(
      '\n',
    );
    expect(surfaced).not.toContain('SUPER_SECRET_123');
  }, 20_000);

  it('rejects a second concurrent prompt on the same adapter', async () => {
    const { callbacks } = makeCallbacks();
    const agent = new AcpAgent(defaultAgentLaunch(), callbacks);
    agents.push(agent);
    await agent.start({ cwd: tempCwd() });
    const first = agent.prompt('[slow] first');
    await expect(agent.prompt('second')).rejects.toThrow(/active prompt/);
    await agent.cancel();
    await first;
    await agent.stop();
  }, 20_000);
});
