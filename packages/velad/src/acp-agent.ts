import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import { createRequire } from 'node:module';
import { Readable, Writable } from 'node:stream';
import { fileURLToPath } from 'node:url';
import * as acp from '@agentclientprotocol/sdk';
import type {
  JsonValue,
  McpServerConfig,
  PermissionChoice,
} from '@vela/protocol';
import { containedPath } from './policy.js';

export interface AgentLaunchConfig {
  command: string;
  args: string[];
  env: Record<string, string>;
}

export interface AgentSessionOptions {
  cwd: string;
  additionalDirectories?: string[];
  mcpServers?: McpServerConfig[];
  systemPrompt?: string;
  modelId?: string;
}

export interface PermissionPrompt {
  reqId: string;
  title: string;
  kind?: string | null;
  name?: string | null;
  rawInput?: unknown;
  options: acp.PermissionOption[];
}

export interface ElicitationPrompt {
  reqId: string;
  message: string;
  schema: JsonValue;
  sessionId: string;
  toolCallId?: string | null;
}

export interface AgentCallbacks {
  onDelta: (chunk: string, turnId: string) => void;
  onToolCall: (event: {
    callId: string;
    name: string;
    summaryLabel: string;
    argsPreview?: string;
  }) => void;
  onToolResult: (event: {
    callId: string;
    status: 'completed' | 'failed' | 'cancelled';
    durationMs: number;
    outputPreview: string;
  }) => void;
  onPermission: (prompt: PermissionPrompt) => Promise<PermissionChoice>;
  onElicitation: (prompt: ElicitationPrompt) => Promise<JsonValue>;
  onLog: (line: string) => void;
  onExit: (error: Error | null) => void;
}

function stringifyPreview(value: unknown, limit = 1200): string {
  if (value === undefined || value === null) return '';
  const text =
    typeof value === 'string' ? value : JSON.stringify(value, null, 2);
  return text.length > limit ? `${text.slice(0, limit)}\n[已截断]` : text;
}

function choosePermissionOption(
  choice: PermissionChoice,
  options: acp.PermissionOption[],
): acp.RequestPermissionResponse {
  const kind = choice === 'deny' ? 'reject_once' : 'allow_once';
  const selected = options.find((option) => option.kind === kind);
  if (!selected) return { outcome: { outcome: 'cancelled' } };
  return {
    outcome: { outcome: 'selected', optionId: selected.optionId },
  };
}

export class AcpAgent {
  private process: ChildProcessWithoutNullStreams | null = null;
  private connection: acp.ClientConnection | null = null;
  private session: acp.ActiveSession | null = null;
  private turnCounter = 0;
  private activeTurnId = 'turn-0';
  private readonly toolStartedAt = new Map<string, number>();
  private started = false;

  constructor(
    private readonly launch: AgentLaunchConfig,
    private readonly callbacks: AgentCallbacks,
  ) {}

  async start(options: AgentSessionOptions): Promise<{
    sessionId: string;
    protocolVersion: number;
    systemPromptApplied: boolean;
  }> {
    if (this.started) throw new Error('ACP agent is already started');
    this.started = true;
    this.process = spawn(this.launch.command, this.launch.args, {
      cwd: options.cwd,
      env: {
        ...process.env,
        ...this.launch.env,
        LANG: 'C.UTF-8',
        LC_ALL: 'C.UTF-8',
        PYTHONIOENCODING: 'utf-8',
        FORCE_COLOR: '0',
      },
      stdio: ['pipe', 'pipe', 'pipe'],
      windowsHide: true,
    });
    this.process.stderr.setEncoding('utf8');
    let stderrTail = '';
    this.process.stderr.on('data', (chunk: string) => {
      stderrTail = `${stderrTail}${chunk}`.slice(-8000);
      for (const line of chunk.split(/\r?\n/)) {
        if (line.trim()) this.callbacks.onLog(`[agent stderr] ${line}`);
      }
    });
    this.process.once('error', (error) => {
      this.callbacks.onExit(error);
    });
    this.process.once('exit', (code, signal) => {
      if (!this.started) return;
      const detail = stderrTail.trim();
      this.callbacks.onExit(
        code === 0 && !signal
          ? null
          : new Error(
              `ACP agent exited (code=${code ?? 'null'}, signal=${signal ?? 'none'})${detail ? `\n${detail}` : ''}`,
            ),
      );
    });

    const input = Writable.toWeb(this.process.stdin) as WritableStream<Uint8Array>;
    const output = Readable.toWeb(
      this.process.stdout,
    ) as ReadableStream<Uint8Array>;
    const stream = acp.ndJsonStream(input, output);
    const app = acp
      .client({ name: 'Vela' })
      .onRequest(acp.methods.client.session.requestPermission, async (ctx) => {
        const req = ctx.params;
        const raw = req.toolCall.rawInput;
        const choice = await this.callbacks.onPermission({
          reqId: String(ctx.requestId),
          title: req.toolCall.title ?? 'Agent 请求执行操作',
          kind: req.toolCall.kind,
          name: req.toolCall.name,
          rawInput: raw,
          options: req.options,
        });
        return choosePermissionOption(choice, req.options);
      })
      .onRequest(acp.methods.client.elicitation.create, async (ctx) => {
        const params = ctx.params;
        const answers = await this.callbacks.onElicitation({
          reqId: String(ctx.requestId),
          message: params.message,
          schema: (params as { requestedSchema?: JsonValue }).requestedSchema ?? {},
          sessionId:
            'sessionId' in params && typeof params.sessionId === 'string'
              ? params.sessionId
              : '',
          toolCallId:
            'toolCallId' in params && typeof params.toolCallId === 'string'
              ? params.toolCallId
              : null,
        });
        return {
          action: 'accept',
          content:
            answers && typeof answers === 'object' && !Array.isArray(answers)
              ? (answers as { [key: string]: string | number | boolean | string[] })
              : null,
        };
      })
      .onRequest(acp.methods.client.fs.readTextFile, async (ctx) => {
        const choice = await this.callbacks.onPermission({
          reqId: `read-${Date.now()}`,
          title: `读取文件 ${ctx.params.path}`,
          kind: 'read',
          name: 'fs/read_text_file',
          rawInput: ctx.params,
          options: [
            {
              optionId: 'allow',
              name: '允许一次',
              kind: 'allow_once',
            },
          ],
        });
        if (choice === 'deny') throw new Error('Read denied by policy');
        const { readFile } = await import('node:fs/promises');
        const path = containedPath(options.cwd, ctx.params.path);
        const lines = (await readFile(path, 'utf8')).split(/\r?\n/);
        const start = (ctx.params.line ?? 1) - 1;
        return { content: lines.slice(start, ctx.params.limit == null ? undefined : start + ctx.params.limit).join('\n') };
      })
      .onRequest(acp.methods.client.fs.writeTextFile, async (ctx) => {
        const choice = await this.callbacks.onPermission({
          reqId: `write-${Date.now()}`,
          title: `写入文件 ${ctx.params.path}`,
          kind: 'edit',
          name: 'fs/write_text_file',
          rawInput: ctx.params,
          options: [
            {
              optionId: 'allow',
              name: '允许一次',
              kind: 'allow_once',
            },
          ],
        });
        if (choice === 'deny') throw new Error('Write denied by policy');
        const { mkdir, writeFile } = await import('node:fs/promises');
        const { dirname } = await import('node:path');
        const path = containedPath(options.cwd, ctx.params.path);
        await mkdir(dirname(path), { recursive: true });
        await writeFile(containedPath(options.cwd, path), ctx.params.content, 'utf8');
        return {};
      });
    this.connection = app.connect(stream);
    const initialized = await this.connection.agent.request(
      acp.methods.agent.initialize,
      {
        protocolVersion: acp.PROTOCOL_VERSION,
        clientCapabilities: {
          fs: { readTextFile: true, writeTextFile: true },
        },
      },
    );
    const supportsSystemPrompt = Boolean(
      initialized.agentCapabilities?.sessionCapabilities?.systemPrompt,
    );
    const request: acp.NewSessionRequest = {
      cwd: options.cwd,
      additionalDirectories: options.additionalDirectories,
      mcpServers: (options.mcpServers ?? []) as acp.McpServer[],
      systemPrompt:
        options.systemPrompt && supportsSystemPrompt
          ? {
              mode: 'append',
              content: [{ type: 'text', text: options.systemPrompt }],
            }
          : undefined,
    };
    this.session = await this.connection.agent
      .buildSession(request)
      .start();
    return {
      sessionId: this.session.sessionId,
      protocolVersion: initialized.protocolVersion,
      systemPromptApplied: Boolean(
        options.systemPrompt && supportsSystemPrompt,
      ),
    };
  }

  async prompt(text: string): Promise<{ stopReason: string }> {
    if (!this.session) throw new Error('ACP session is not started');
    this.turnCounter += 1;
    this.activeTurnId = `turn-${this.turnCounter}`;
    try {
      const promptPromise = this.session.prompt(text);
      for (;;) {
        const message = await this.session.nextUpdate();
        if (message.kind === 'stop') {
          const response = await promptPromise;
          return { stopReason: response.stopReason };
        }
        this.handleUpdate(message.update);
      }
    } catch (error) {
      this.callbacks.onLog(
        `[acp] prompt failed: ${(error as Error).message}`,
      );
      throw error;
    }
  }

  private handleUpdate(update: acp.SessionUpdate): void {
    switch (update.sessionUpdate) {
      case 'agent_message_chunk':
        if (update.content.type === 'text') {
          this.callbacks.onDelta(update.content.text, this.activeTurnId);
        }
        break;
      case 'tool_call':
        this.toolStartedAt.set(update.toolCallId, Date.now());
        this.callbacks.onToolCall({
          callId: update.toolCallId,
          name: update.name || update.kind || 'tool',
          summaryLabel: update.title,
          argsPreview: stringifyPreview(update.rawInput),
        });
        break;
      case 'tool_call_update': {
        if (
          update.status === 'completed' ||
          update.status === 'failed'
        ) {
          const startedAt = this.toolStartedAt.get(update.toolCallId) ?? Date.now();
          this.toolStartedAt.delete(update.toolCallId);
          this.callbacks.onToolResult({
            callId: update.toolCallId,
            status: update.status,
            durationMs: Date.now() - startedAt,
            outputPreview: stringifyPreview(update.rawOutput),
          });
        }
        break;
      }
      default:
        break;
    }
  }

  async cancel(): Promise<void> {
    if (!this.session || !this.connection) return;
    await this.connection.agent.notify(acp.methods.agent.session.cancel, {
      sessionId: this.session.sessionId,
    });
  }

  async stop(): Promise<void> {
    this.started = false;
    try {
      this.connection?.close();
    } catch {
      // Closing an already closed ACP connection is harmless.
    }
    const child = this.process;
    this.process = null;
    this.connection = null;
    this.session = null;
    if (child && child.exitCode === null) {
      child.kill();
      await new Promise<void>((resolve) => {
        const timer = setTimeout(resolve, 1000);
        child.once('exit', () => {
          clearTimeout(timer);
          resolve();
        });
      });
    }
  }
}

export function defaultAgentLaunch(): AgentLaunchConfig {
  const require = createRequire(import.meta.url);
  const tsxCli = require.resolve('tsx/cli');
  const mockAgent = fileURLToPath(new URL('./mock-acp-agent.ts', import.meta.url));
  return {
    command: process.execPath,
    args: [tsxCli, mockAgent],
    env: {},
  };
}
