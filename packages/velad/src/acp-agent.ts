import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { Readable, Writable } from 'node:stream';
import { fileURLToPath, pathToFileURL } from 'node:url';
import * as acp from '@agentclientprotocol/sdk';
import type {
  AgentDiagnostics,
  JsonValue,
  McpServerConfig,
  PermissionChoice,
} from '@vela/protocol';
import { containedPath } from './policy.js';
import { AcpV2Session } from './acp-v2.js';
import { claudeProfile } from './claude-acp.js';

export interface AgentLaunchConfig {
  command: string;
  args: string[];
  env: Record<string, string>;
  bundledMock?: boolean;
  preferredProtocol?: 1 | 2;
  claudeRestricted?: boolean;
}

export interface AgentSessionOptions {
  cwd: string;
  additionalDirectories?: string[];
  mcpServers?: McpServerConfig[];
  systemPrompt?: string;
  modelId?: string;
  externalSessionId?: string | null;
}

export interface AgentStartResult {
  sessionId: string;
  protocolVersion: number;
  systemPromptApplied: boolean;
  restored: boolean;
}

export interface AgentAdapter {
  readonly running: boolean;
  readonly pid: number | null;
  start(options: AgentSessionOptions): Promise<AgentStartResult>;
  prompt(text: string, turnId?: string, images?: AgentImage[]): Promise<{ stopReason: string }>;
  cancel(): Promise<void>;
  stop(): Promise<void>;
}

export interface AgentImage {
  type: 'image';
  mimeType: string;
  data: string;
}

export interface PermissionPrompt {
  reqId: string;
  title: string;
  kind?: string | null;
  name?: string | null;
  rawInput?: unknown;
  options: Array<Pick<acp.PermissionOption, 'optionId' | 'name'> & { kind: string }>;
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

function mcpServersForAcp(servers: McpServerConfig[] = []): acp.McpServer[] {
  return servers.map((server) => {
    if (server.type === 'stdio') {
      return { name: server.name, command: server.command, args: server.args,
        env: Object.entries(server.env ?? {}).map(([name, value]) => ({ name, value })) };
    }
    return { ...server, headers: server.headers ?? [] };
  });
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

export class AcpAgent implements AgentAdapter {
  private process: ChildProcessWithoutNullStreams | null = null;
  private connection: acp.ClientConnection | null = null;
  private v2: AcpV2Session | null = null;
  private sessionId: string | null = null;
  private turnCounter = 0;
  private activeTurnId = 'turn-0';
  private readonly toolStartedAt = new Map<string, number>();
  private state: 'idle' | 'starting' | 'ready' | 'stopping' = 'idle';
  private stopping = false;
  private exitReported = false;
  private activePrompt = false;
  private supportsImages = false;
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

  start(options: AgentSessionOptions): Promise<AgentStartResult> {
    return this.connect(options, false, this.launch.preferredProtocol ?? 1);
  }

  async inspect(cwd: string): Promise<AgentDiagnostics> {
    const preference = this.launch.preferredProtocol ?? (this.launch.bundledMock ? 1 : 2);
    try {
      return await this.connect({ cwd }, true, preference);
    } catch (error) {
      if (preference === 1 || this.pid !== null) throw error;
      return this.connect({ cwd }, true, 1);
    }
  }

  private connect(options: AgentSessionOptions, probe: false, protocol: 1 | 2): Promise<AgentStartResult>;
  private connect(options: AgentSessionOptions, probe: true, protocol: 1 | 2): Promise<AgentDiagnostics>;
  private async connect(options: AgentSessionOptions, probe: boolean, protocol: 1 | 2): Promise<AgentStartResult | AgentDiagnostics> {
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
      if (this.process !== child) return;
      this.handleTermination(error);
    });
    child.once('exit', (code, signal) => {
      if (this.process !== child) return;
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
    const app = acp
      .client({ name: 'Vela' })
      .onNotification(acp.methods.client.session.update, ({ params }) => {
        if (this.activePrompt && params.sessionId === this.sessionId) this.handleUpdate(params.update);
      })
      .onRequest(acp.methods.client.session.requestPermission, async (ctx) => {
        if (!this.activePrompt || ctx.params.sessionId !== this.sessionId) return { outcome: { outcome: 'cancelled' } };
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
        if (!this.activePrompt) return { action: 'cancel' };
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
        if (answers === null) return { action: 'cancel' };
        return {
          action: 'accept',
          content:
            answers && typeof answers === 'object' && !Array.isArray(answers)
              ? (answers as { [key: string]: string | number | boolean | string[] })
              : null,
        };
      })
      .onRequest(acp.methods.client.fs.readTextFile, async (ctx) => {
        if (!this.activePrompt || ctx.params.sessionId !== this.sessionId) throw new Error('No active ACP prompt');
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
        if (!this.activePrompt || ctx.params.sessionId !== this.sessionId) throw new Error('No active ACP prompt');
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
      timer = setTimeout(() => reject(handshakeTimeout), probe ? 5_000 : 30_000);
    });
    const coverage = this.launch.bundledMock || this.launch.claudeRestricted ? 'delegated' : 'unverified';
    const coverageReason = this.launch.claudeRestricted
      ? '受限 Claude ACP：仅 Read、Write、Edit；会话强制在写入前审批，不开放 Shell 或外部 MCP。'
      : this.launch.bundledMock
      ? '内置 Mock 仅通过 Vela 委托写入，不代表真实模型验收。'
      : '无法确认该外部 Agent 的写入均会在执行前交给 Vela 审批。';
    try {
      if (protocol === 2) {
        const session = new AcpV2Session(input, output, this.callbacks);
        this.v2 = session;
        const capabilities = await Promise.race([deadline, session.initialize()]);
        if (probe) {
          await this.stop();
          return { ...capabilities, available: true, canRestore: true, writeApproval: coverage, reason: coverageReason };
        }
        const result = await Promise.race([deadline, session.start(options)]);
        if (this.state !== 'starting') throw new Error('ACP agent exited during startup');
        this.state = 'ready';
        return result;
      }
      this.connection = app.connect(acp.ndJsonStream(input, output));
      const initialized = await Promise.race([deadline, this.connection.agent.request(
        acp.methods.agent.initialize,
        {
          protocolVersion: acp.PROTOCOL_VERSION,
          clientCapabilities: {
            fs: { readTextFile: true, writeTextFile: true },
            elicitation: { form: {} },
          },
        },
      )]);
      if (initialized.protocolVersion !== acp.PROTOCOL_VERSION) {
        throw new Error(`Unsupported negotiated ACP protocol: ${initialized.protocolVersion}`);
      }
      if (this.launch.claudeRestricted && (initialized.agentInfo?.name !== '@agentclientprotocol/claude-agent-acp'
        || initialized.agentInfo.version !== '0.117.0' || options.mcpServers?.length)) {
        throw new Error('Claude ACP adapter does not match the restricted profile');
      }
      const supportsSystemPrompt = Boolean(
        initialized.agentCapabilities?.sessionCapabilities?.systemPrompt,
      );
      const canResume = Boolean(initialized.agentCapabilities?.sessionCapabilities?.resume);
      const canLoad = Boolean(initialized.agentCapabilities?.loadSession);
      this.supportsImages = Boolean(initialized.agentCapabilities?.promptCapabilities?.image);
      if (probe) {
        await this.stop();
        return {
          available: true,
          protocolVersion: initialized.protocolVersion,
          canRestore: canResume || canLoad,
          systemPrompt: supportsSystemPrompt,
          writeApproval: coverage,
          reason: coverageReason,
        };
      }
      const request: acp.NewSessionRequest = {
        _meta: this.launch.claudeRestricted ? claudeProfile : undefined,
        cwd: options.cwd,
        additionalDirectories: options.additionalDirectories ?? [],
        mcpServers: mcpServersForAcp(options.mcpServers),
        systemPrompt:
          options.systemPrompt && supportsSystemPrompt
            ? {
                mode: 'append',
                content: [{ type: 'text', text: options.systemPrompt }],
              }
            : undefined,
      };
      let restored = false;
      let mode: string | undefined;
      if (options.externalSessionId && (canResume || canLoad)) {
        const restoreRequest = { ...request, sessionId: options.externalSessionId };
        if (canResume) {
          mode = (await Promise.race([deadline, this.connection.agent.request(acp.methods.agent.session.resume, restoreRequest)])).modes?.currentModeId;
        } else {
          mode = (await Promise.race([deadline, this.connection.agent.request(acp.methods.agent.session.load, restoreRequest)])).modes?.currentModeId;
        }
        this.sessionId = options.externalSessionId;
        restored = true;
      } else {
        const session = await Promise.race([deadline, this.connection.agent.request(acp.methods.agent.session.new, request)]);
        this.sessionId = session.sessionId;
        mode = session.modes?.currentModeId;
      }
      if (this.launch.claudeRestricted && mode !== 'default') {
        const confirmed = await Promise.race([deadline, this.connection.agent.request(acp.methods.agent.session.setConfigOption, {
          sessionId: this.sessionId, configId: 'mode', value: 'default',
        })]);
        if (!confirmed.configOptions.some((option) => option.id === 'mode' && option.currentValue === 'default')) {
          throw new Error('Claude ACP did not confirm default permission mode');
        }
      }
      if (this.state !== 'starting' || !this.connection) {
        throw new Error('ACP agent exited during startup');
      }
      this.state = 'ready';
      return {
        sessionId: this.sessionId,
        protocolVersion: initialized.protocolVersion,
        systemPromptApplied: Boolean(
          options.systemPrompt && supportsSystemPrompt,
        ),
        restored,
      };
    } catch (error) {
      try {
        await this.stop();
      } catch {
        // Keep the startup error as the primary failure. A surviving child is
        // retried by a later stop(), never force-killed without a Job Object.
      }
      if (error === handshakeTimeout) throw handshakeTimeout;
      if (this.launch.claudeRestricted) throw new Error(`无法确认受限 Claude ACP 会话和审批模式，未发送提示词（${errorLabel(error)}）。`);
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
      this.v2?.close();
    } catch {
      // The connection was already closed by the transport.
    }
    this.connection = null;
    this.v2 = null;
    this.sessionId = null;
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

  async prompt(text: string, turnId?: string, images: AgentImage[] = []): Promise<{ stopReason: string }> {
    if (this.v2 && this.state === 'ready') return this.v2.prompt(text, turnId ?? `turn-${++this.turnCounter}`, images);
    if (!this.sessionId || !this.connection || this.state !== 'ready') {
      throw new Error('ACP session is not started');
    }
    if (this.activePrompt) {
      throw new Error('ACP session already has an active prompt');
    }
    if (images.length && !this.supportsImages) throw new Error('当前 ACP Agent 不支持图片附件。');
    this.activePrompt = true;
    this.turnCounter += 1;
    this.activeTurnId = turnId ?? `turn-${this.turnCounter}`;
    try {
      const request: acp.PromptRequest = {
        sessionId: this.sessionId, prompt: [{ type: 'text', text }, ...images],
      };
      const response = await this.connection.agent.request(acp.methods.agent.session.prompt, request);
      return { stopReason: response.stopReason };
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
    if (this.v2 && this.state === 'ready') return this.v2.cancel();
    if (this.state !== 'ready' || !this.sessionId || !this.connection) return;
    try {
      await this.connection.agent.notify(acp.methods.agent.session.cancel, {
        sessionId: this.sessionId,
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
      this.v2?.close();
    } catch {
      // Closing an already closed ACP connection is harmless.
    }
    this.connection = null;
    this.v2 = null;
    this.sessionId = null;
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
  if (bundledMock) {
    const entry = process.argv[1];
    const packagedPath = entry && resolve(dirname(entry), '../mock/mock-acp-agent.cjs');
    return { command: process.execPath, args: [bundledMock], env: {}, bundledMock: packagedPath === resolve(bundledMock) };
  }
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
    bundledMock: true,
  };
}
