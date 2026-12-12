import { randomUUID } from 'node:crypto';
import * as acp from '@agentclientprotocol/sdk/experimental/v2';
import { VELA_VERSION, type JsonValue } from '@vela/protocol';
import type { AgentCallbacks, AgentImage, AgentSessionOptions, AgentStartResult } from './acp-agent.js';

export class AcpV2Session {
  private readonly connection: acp.ClientConnection;
  private sessionId: string | null = null;
  private capabilities: acp.SessionCapabilities | null = null;
  private readonly calls = new Map<string, number>();
  private turn: { id: string; finish: (reason: string) => void; fail: (error: Error) => void } | null = null;

  constructor(input: WritableStream<Uint8Array>, output: ReadableStream<Uint8Array>, private readonly callbacks: AgentCallbacks) {
    const app = acp.client({ name: 'Vela' })
      .onNotification(acp.methods.client.session.update, ({ params }) => {
        if (this.turn && this.sessionId === params.sessionId) this.update(params.update);
      })
      .onRequest(acp.methods.client.session.requestPermission, async (ctx) => {
        if (!this.turn || ctx.params.sessionId !== this.sessionId) return { outcome: { outcome: 'cancelled' } };
        const { title, subject, options } = ctx.params;
        const call = subject && acp.RequestPermissionSubject.isToolCall(subject) ? subject.toolCall : undefined;
        const command = subject && acp.RequestPermissionSubject.isCommand(subject) ? subject.command : undefined;
        const choice = await callbacks.onPermission({
          reqId: String(ctx.requestId), title, kind: call?.kind ?? (command ? 'execute' : undefined),
          name: call?.name, rawInput: call?.rawInput ?? command, options,
        });
        const option = options.find((entry) => entry.kind === (choice === 'deny' ? 'reject_once' : 'allow_once'));
        return { outcome: option ? { outcome: 'selected', optionId: option.optionId } : { outcome: 'cancelled' } };
      })
      .onRequest(acp.methods.client.elicitation.create, async (ctx) => {
        if (!this.turn || ctx.params.mode !== 'form' || ('sessionId' in ctx.params && ctx.params.sessionId !== this.sessionId)) return { action: 'cancel' };
        const answers = await callbacks.onElicitation({
          reqId: String(ctx.requestId), message: ctx.params.message,
          schema: ctx.params.requestedSchema as JsonValue, sessionId: this.sessionId ?? '',
        });
        return answers === null ? { action: 'cancel' } : {
          action: 'accept', content: answers as Record<string, acp.ElicitationContentValue>,
        };
      });
    this.connection = app.connect(acp.ndJsonStream(input, output));
    void this.connection.closed.then(() => this.turn?.fail(new Error('ACP v2 connection closed')));
  }

  async initialize() {
    const response = await this.connection.agent.request(acp.methods.agent.initialize, {
      protocolVersion: acp.PROTOCOL_VERSION, info: { name: 'Vela', version: VELA_VERSION },
      capabilities: { elicitation: { form: {} } },
    });
    if (response.protocolVersion !== acp.PROTOCOL_VERSION || !response.capabilities?.session) throw new Error('ACP v2 session is not supported');
    this.capabilities = response.capabilities.session;
    return { protocolVersion: response.protocolVersion, systemPrompt: Boolean(this.capabilities.systemPrompt) };
  }

  async start(options: AgentSessionOptions): Promise<AgentStartResult> {
    if (!this.capabilities) throw new Error('ACP v2 is not initialized');
    const request: acp.NewSessionRequest = {
      cwd: options.cwd,
      additionalDirectories: options.additionalDirectories ?? [],
      mcpServers: (options.mcpServers ?? []).map((server) => {
        if (server.type === 'sse') throw new Error('ACP v2 does not support the SSE MCP transport');
        return server.type === 'stdio' ? {
          ...server, env: Object.entries(server.env ?? {}).map(([name, value]) => ({ name, value })),
        } : { ...server, type: 'http', headers: server.headers ?? [] };
      }),
      systemPrompt: options.systemPrompt && this.capabilities.systemPrompt
        ? { mode: 'append', content: [{ type: 'text', text: options.systemPrompt }] } : undefined,
    };
    if (options.externalSessionId) {
      await this.connection.agent.request(acp.methods.agent.session.resume, { ...request, sessionId: options.externalSessionId });
      this.sessionId = options.externalSessionId;
    } else {
      const response = await this.connection.agent.request(acp.methods.agent.session.new, request);
      this.sessionId = response.sessionId;
    }
    return {
      sessionId: this.sessionId, protocolVersion: acp.PROTOCOL_VERSION,
      systemPromptApplied: Boolean(request.systemPrompt), restored: Boolean(options.externalSessionId),
    };
  }

  async prompt(text: string, turnId: string, images: AgentImage[]): Promise<{ stopReason: string }> {
    if (!this.sessionId || this.turn) throw new Error('ACP v2 session is not available for prompting');
    if (images.length && !this.capabilities?.prompt?.image) throw new Error('当前 ACP Agent 不支持图片附件。');
    const stop = new Promise<string>((finish, fail) => { this.turn = { id: turnId, finish, fail }; });
    const deadline = setTimeout(() => this.turn?.fail(new Error('ACP v2 prompt timed out')), 30 * 60 * 1000);
    deadline.unref();
    try {
      const request: acp.PromptRequest = {
        sessionId: this.sessionId, prompt: [{ type: 'text', text }, ...images], idempotencyKey: randomUUID(),
      };
      const [, stopReason] = await Promise.all([this.connection.agent.request(acp.methods.agent.session.prompt, request), stop]);
      return { stopReason };
    } finally {
      clearTimeout(deadline);
      this.calls.clear();
      this.turn = null;
    }
  }

  async cancel(): Promise<void> {
    if (this.sessionId && this.turn) await this.connection.agent.notify(acp.methods.agent.session.cancel, { sessionId: this.sessionId });
  }

  close(): void {
    this.connection.close();
  }

  private update(update: acp.SessionUpdate): void {
    if (!this.turn) return;
    if (acp.SessionUpdate.isStateUpdate(update) && acp.StateUpdate.isIdle(update) && update.stopReason) {
      if (update.stopReason === 'error') this.turn.fail(new Error('ACP v2 reported an error'));
      else this.turn.finish(update.stopReason);
    } else if (acp.SessionUpdate.isAgentMessageChunk(update) && acp.ContentBlock.isText(update.content)) {
      this.callbacks.onDelta(update.content.text, `${this.turn.id}:${update.messageId}`);
    } else if (acp.SessionUpdate.isAgentMessage(update)) {
      for (const content of update.content ?? []) {
        if (acp.ContentBlock.isText(content)) this.callbacks.onDelta(content.text, `${this.turn.id}:${update.messageId}`);
      }
    } else if (acp.SessionUpdate.isToolCallUpdate(update)) {
      if (!this.calls.has(update.toolCallId)) {
        this.calls.set(update.toolCallId, Date.now());
        this.callbacks.onToolCall({ callId: `${this.turn.id}:${update.toolCallId}`, name: update.name || update.kind || 'tool',
          summaryLabel: update.title || 'ACP 工具调用' });
      }
      const status = update.status;
      if (status === 'completed' || status === 'failed' || status === 'cancelled') {
        this.callbacks.onToolResult({ callId: `${this.turn.id}:${update.toolCallId}`, status,
          durationMs: Date.now() - this.calls.get(update.toolCallId)!, outputPreview: JSON.stringify(update.rawOutput ?? '').slice(0, 1200) });
      }
    }
  }
}
