import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import { createRequire } from 'node:module';
import { Readable, Writable } from 'node:stream';
import { fileURLToPath, pathToFileURL } from 'node:url';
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
  // `allow_session` is implemented by Vela's session_grants. Never forward it
  // as ACP `allow_always`, which would grant the same operation outside the
  // current Vela session. Both allow choices therefore require `allow_once`.
  const preferredKinds: acp.PermissionOptionKind[] =
    choice === 'deny'
      ? ['reject_once', 'reject_always']
      : ['allow_once'];
  for (const kind of preferredKinds) {
    const selected = options.find((option) => option.kind === kind);
    if (selected) {
      return {
        outcome: { outcome: 'selected', optionId: selected.optionId },
      };
    }
  }
  return { outcome: { outcome: 'cancelled' } };
}

/**
 * Reduces an arbitrary error to a diagnostic label that cannot carry raw
 * subprocess stderr, prompt text, tokens, or file contents. The label is safe
 * to log and to surface in normalized events.
 */
function errorLabel(error: unknown): string {
  if (error instanceof Error) {
    const code = (error as { code?: unknown }).code;
    return code === undefined
      ? error.name
      : `${error.name}(${String(code)})`;
  }
  return 'UnknownError';
}

const STOP_GRACE_MS = 1500;
const STOP_KILL_MS = 1500;

function waitForExit(
  child: ChildProcessWithoutNullStreams,
  timeoutMs: number,
): Promise<boolean> {
  if (child.exitCode !== null || child.signalCode !== null) {
    return Promise.resolve(true);
  }
  return new Promise((resolve) => {
    let settled = false;
    const finish = (exited: boolean) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      child.removeListener('exit', onExit);
      resolve(exited);
    };
    const onExit = () => finish(true);
    const timer = setTimeout(() => finish(false), timeoutMs);
    child.once('exit', onExit);
  });
}

export class AcpAgent {
  private process: ChildProcessWithoutNullStreams | null = null;
  private connection: acp.ClientConnection | null = null;
  private session: acp.ActiveSession | null = null;
  private turnCounter = 0;
  private activeTurnId = 'turn-0';
  private readonly toolStartedAt = new Map<string, number>();
  private state: 'idle' | 'starting' | 'ready' | 'stopping' = 'idle';
  private stopping = false;
  private exitReported = false;
  private activePrompt = false;
  private stderrBytes = 0;

  constructor(
    private readonly launch: AgentLaunchConfig,
    private readonly callbacks: AgentCallbacks,
  ) {}

  get running(): boolean {
    return this.state === 'starting' || this.state === 'ready';
  }

  get pid(): number | null {
    return this.process?.pid ?? null;
  }

  async start(options: AgentSessionOptions): Promise<{
    sessionId: string;
    protocolVersion: number;
    systemPromptApplied: boolean;
  }> {
    if (this.state !== 'idle') throw new Error('ACP agent is already started');
    this.state = 'starting';
    this.stopping = false;
    this.exitReported = false;
    this.activePrompt = false;
    this.stderrBytes = 0;
    let child: ChildProcessWithoutNullStreams;
    try {
      child = spawn(this.launch.command, this.launch.args, {
        cwd: options.cwd,
        env: {
          ...process.env,
          ...this.launch.env,
          LANG: 'C.UTF-8',
          LC_ALL: 'C.UTF-8',
          PYTHONUTF8: '1',
          PYTHONIOENCODING: 'utf-8',
          FORCE_COLOR: '0',
        },
        stdio: ['pipe', 'pipe', 'pipe'],
        windowsHide: true,
      });
    } catch (error) {
      this.state = 'idle';
      throw new Error(`ACP agent failed to start (${errorLabel(error)})`);
    }
    this.process = child;
    child.stderr.setEncoding('utf8');
    child.stderr.on('data', (chunk: string) => {
      // Never forward raw stderr: it may contain prompt text, tokens, paths or
      // other workspace data. Keep only a byte count for diagnostics.
      this.stderrBytes += Buffer.byteLength(chunk, 'utf8');
    });
    child.once('error', (error) => {
      this.handleTermination(error);
    });
    child.once('exit', (code, signal) => {
      this.handleTermination(
        new Error(
          `ACP agent exited (code=${code ?? 'null'}, signal=${signal ?? 'none'}, stderrBytes=${this.stderrBytes})`,
        ),
      );
    });

    const input = Writable.toWeb(child.stdin) as WritableStream<Uint8Array>;
    const output = Readable.toWeb(
      child.stdout,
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
    const handshakeTimeout = new Error('ACP initialize/session setup timed out');
    let timer: NodeJS.Timeout | undefined;
    const deadline = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(handshakeTimeout), 30_000);
    });
    try {
      this.connection = app.connect(stream);
      const initialized = await Promise.race([deadline, this.connection.agent.request(
        acp.methods.agent.initialize,
        {
          protocolVersion: acp.PROTOCOL_VERSION,
          clientCapabilities: {
            fs: { readTextFile: true, writeTextFile: true },
          },
        },
      )]);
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
      this.session = await Promise.race([deadline, this.connection.agent.buildSession(request).start()]);
      if (this.state !== 'starting' || !this.connection) {
        throw new Error('ACP agent exited during startup');
      }
      this.state = 'ready';
      return {
        sessionId: this.session.sessionId,
        protocolVersion: initialized.protocolVersion,
        systemPromptApplied: Boolean(
          options.systemPrompt && supportsSystemPrompt,
        ),
      };
    } catch (error) {
      try {
        await this.stop();
      } catch {
        // Keep the startup error as the primary failure. A surviving child is
        // retried by a later stop(), never force-killed without a Job Object.
      }
      if (error === handshakeTimeout) throw handshakeTimeout;
      throw new Error(`ACP agent failed to start (${errorLabel(error)})`);
    } finally {
      clearTimeout(timer);
    }
  }

  private handleTermination(error: Error | null): void {
    if (this.exitReported) return;
    this.exitReported = true;
    const report = this.state === 'ready' && !this.stopping;
    try {
      this.connection?.close(error ?? undefined);
    } catch {
      // The connection was already closed by the transport.
    }
    this.connection = null;
    this.session = null;
    this.process = null;
    this.state = 'idle';
    if (report) {
      this.callbacks.onExit(error ?? new Error('ACP agent exited'));
    }
  }

  private destroyStdio(child: ChildProcessWithoutNullStreams): void {
    for (const stream of [child.stdin, child.stdout, child.stderr]) {
      try {
        stream.destroy();
      } catch {
        // Already destroyed.
      }
    }
  }

  private async terminateChild(
    child: ChildProcessWithoutNullStreams,
  ): Promise<void> {
    this.destroyStdio(child);
    if (child.exitCode !== null || child.signalCode !== null) return;
    try {
      child.kill();
    } catch {
      // The direct child already exited.
    }
    if (await waitForExit(child, STOP_GRACE_MS)) return;
    try {
      child.kill('SIGKILL');
    } catch {
      // The direct child already exited.
    }
    if (await waitForExit(child, STOP_KILL_MS)) return;
    throw new Error('ACP agent process did not exit after termination');
  }

  async prompt(text: string): Promise<{ stopReason: string }> {
    if (!this.session || this.state !== 'ready') {
      throw new Error('ACP session is not started');
    }
    if (this.activePrompt) {
      throw new Error('ACP session already has an active prompt');
    }
    this.activePrompt = true;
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
      const label = errorLabel(error);
      this.callbacks.onLog(`[acp] prompt failed (${label})`);
      throw new Error(`ACP prompt failed (${label})`);
    } finally {
      this.activePrompt = false;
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
    if (this.state !== 'ready' || !this.session || !this.connection) return;
    try {
      await this.connection.agent.notify(acp.methods.agent.session.cancel, {
        sessionId: this.session.sessionId,
      });
    } catch (error) {
      // A cancel that races with shutdown is harmless, but anything else
      // should still surface to the caller.
      if (this.state === 'ready' && !this.stopping) {
        throw new Error(`ACP cancel failed (${errorLabel(error)})`);
      }
    }
  }

  async stop(): Promise<void> {
    const child = this.process;
    if (!child && this.state === 'idle') return;
    this.stopping = true;
    this.exitReported = true;
    this.state = this.state === 'idle' ? 'idle' : 'stopping';
    try {
      this.connection?.close();
    } catch {
      // Closing an already closed ACP connection is harmless.
    }
    this.connection = null;
    this.session = null;
    try {
      if (child) await this.terminateChild(child);
      this.process = null;
      this.state = 'idle';
    } finally {
      this.stopping = false;
    }
  }
}

export function defaultAgentLaunch(): AgentLaunchConfig {
  // Packaged builds ship the mock agent as plain JavaScript and have no tsx
  // loader; the launcher points VELA_MOCK_AGENT at the bundled file.
  const bundledMock = process.env.VELA_MOCK_AGENT?.trim();
  if (bundledMock) return { command: process.execPath, args: [bundledMock], env: {} };
  const require = createRequire(import.meta.url);
  // Register the TypeScript loader in the agent process itself. Using the tsx
  // CLI would spawn a second Node process, which stop() cannot reach without a
  // Windows Job Object (v0.1.1003); an absolute file URL keeps --import working
  // regardless of the agent cwd.
  const tsxLoader = pathToFileURL(require.resolve('tsx')).href;
  const mockAgent = fileURLToPath(new URL('./mock-acp-agent.ts', import.meta.url));
  return {
    command: process.execPath,
    args: ['--import', tsxLoader, mockAgent],
    env: {},
  };
}
