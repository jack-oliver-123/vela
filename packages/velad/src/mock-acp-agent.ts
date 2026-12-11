import { Readable, Writable } from 'node:stream';
import * as acp from '@agentclientprotocol/sdk';

let nextSession = 1;
const waitingForCancel = new Map<string, () => void>();

const app = acp
  .agent({ name: 'Vela Mock ACP Agent' })
  .onRequest(acp.methods.agent.initialize, async () => ({
    protocolVersion: acp.PROTOCOL_VERSION,
    agentCapabilities: {
      loadSession: true,
      sessionCapabilities: {
        systemPrompt: {},
      },
    },
    agentInfo: { name: 'Vela Mock ACP Agent', version: '0.1.1001' },
  }))
  .onRequest(acp.methods.agent.session.new, async () => ({
    sessionId: `mock-session-${nextSession++}`,
  }))
  .onRequest(acp.methods.agent.session.load, () => ({}))
  .onRequest(acp.methods.agent.session.prompt, async (ctx) => {
    const text = ctx.params.prompt
      .filter((block) => block.type === 'text')
      .map((block) => (block.type === 'text' ? block.text : ''))
      .join('');
    const sessionId = ctx.params.sessionId;
    if (text === '等待取消' || text.includes('[slow]')) {
      const cancelled = new Promise<void>((resolve) => waitingForCancel.set(sessionId, resolve));
      await ctx.client.notify(acp.methods.client.session.update, {
        sessionId,
        update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: '等待取消中' } },
      });
      await cancelled;
      await ctx.client.notify(acp.methods.client.session.update, {
        sessionId,
        update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: '已取消' } },
      });
      return { stopReason: 'cancelled' };
    }
    const chunks = [
      '收到任务：',
      text.slice(0, 80) || '（空提示）',
      '\n\n我先检查工作区，然后给出结果。',
    ];
    for (const chunk of chunks) {
      await ctx.client.notify(acp.methods.client.session.update, {
        sessionId,
        update: {
          sessionUpdate: 'agent_message_chunk',
          content: { type: 'text', text: chunk },
        },
      });
      await new Promise((resolve) => setTimeout(resolve, 30));
    }

    if (/force\s+push|L3/i.test(text)) {
      const response = await ctx.client.request(
        acp.methods.client.session.requestPermission,
        {
          sessionId,
          toolCall: {
            toolCallId: `call-${Date.now()}`,
            title: 'git push --force origin main',
            kind: 'execute',
            status: 'pending',
            rawInput: { command: 'git push --force origin main' },
          },
          options: [
            { optionId: 'allow-once', name: '允许一次', kind: 'allow_once' },
            { optionId: 'allow-session', name: '本会话放行', kind: 'allow_always' },
            { optionId: 'deny', name: '拒绝', kind: 'reject_once' },
          ],
        },
      );
      if (response.outcome.outcome === 'selected' && response.outcome.optionId !== 'deny') {
        await ctx.client.notify(acp.methods.client.session.update, {
          sessionId,
          update: {
            sessionUpdate: 'agent_message_chunk',
            content: {
              type: 'text',
              text: `\n\n审批已收到：optionId=${response.outcome.optionId}`,
            },
          },
        });
      }
    }

    if (/写文件|write file/i.test(text)) {
      await ctx.client.request(acp.methods.client.session.requestPermission, {
        sessionId,
        toolCall: {
          toolCallId: `write-${Date.now()}`,
          title: '写入文件 src/demo.ts',
          kind: 'edit',
          status: 'pending',
          rawInput: { path: 'src/demo.ts' },
        },
        options: [
          { optionId: 'allow-once', name: '允许一次', kind: 'allow_once' },
          { optionId: 'allow-session', name: '本会话放行', kind: 'allow_always' },
          { optionId: 'deny', name: '拒绝', kind: 'reject_once' },
        ],
      });
      await ctx.client.notify(acp.methods.client.session.update, {
        sessionId,
        update: {
          sessionUpdate: 'agent_message_chunk',
          content: { type: 'text', text: '\n\n写入审批已处理。' },
        },
      });
    }

    const callId = `call-${Date.now()}`;
    await ctx.client.notify(acp.methods.client.session.update, {
      sessionId,
      update: {
        sessionUpdate: 'tool_call',
        toolCallId: callId,
        title: '读取仓库说明',
        name: 'read_file',
        kind: 'read',
        status: 'in_progress',
        rawInput: { path: 'README.md' },
      },
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    await ctx.client.notify(acp.methods.client.session.update, {
      sessionId,
      update: {
        sessionUpdate: 'tool_call_update',
        toolCallId: callId,
        status: 'completed',
        rawOutput: 'README.md 已读取',
      },
    });
    await ctx.client.notify(acp.methods.client.session.update, {
      sessionId,
      update: {
        sessionUpdate: 'agent_message_chunk',
        content: { type: 'text', text: '\n\n完成。' },
      },
    });
    return { stopReason: 'end_turn' };
  })
  .onNotification(acp.methods.agent.session.cancel, ({ params }) => {
    waitingForCancel.get(params.sessionId)?.();
    waitingForCancel.delete(params.sessionId);
  });

const input = Writable.toWeb(process.stdout) as WritableStream<Uint8Array>;
const output = Readable.toWeb(process.stdin) as ReadableStream<Uint8Array>;
app.connect(acp.ndJsonStream(input, output));
