import { Readable, Writable } from 'node:stream';
import * as acp from '@agentclientprotocol/sdk';
import * as acpV2 from '@agentclientprotocol/sdk/experimental/v2';
import { VELA_VERSION } from '@vela/protocol';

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
    agentInfo: { name: 'Vela Mock ACP Agent', version: VELA_VERSION },
  }))
  .onRequest(acp.methods.agent.session.new, async () => ({
    sessionId: `mock-session-${nextSession++}`,
  }))
  .onRequest(acp.methods.agent.session.load, async ({ client, params }) => {
    if (params.systemPrompt?.content?.[0]?.type === 'text' && params.systemPrompt.content[0].text === '恢复断言') {
      if (params.additionalDirectories?.length !== 1 || params.mcpServers.length !== 1) throw new Error('Session restore context incomplete');
    }
    await client.notify(acp.methods.client.session.update, {
      sessionId: params.sessionId,
      update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: '历史回放占位' } },
    });
    return {};
  })
  .onRequest(acp.methods.agent.session.prompt, async (ctx) => {
    const text = ctx.params.prompt
      .filter((block) => block.type === 'text')
      .map((block) => (block.type === 'text' ? block.text : ''))
      .join('');
    const sessionId = ctx.params.sessionId;
    if (text === '[simulate-acp-exit]') process.exit(17);
    if (text.includes('[ask]')) {
      const answer = await ctx.client.request(acp.methods.client.elicitation.create, {
        mode: 'form', message: '选择验收方式', sessionId,
        requestedSchema: { type: 'object', properties: { choice: { type: 'string', enum: ['fast', 'full'] } }, required: ['choice'] },
      });
      await ctx.client.notify(acp.methods.client.session.update, {
        sessionId, update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: `追问结果：${answer.action}` } },
      });
      return { stopReason: 'end_turn' };
    }
    if (text.includes('[delegated-write]')) {
      try {
        await ctx.client.request(acp.methods.client.fs.writeTextFile, {
          sessionId, path: '写入证明.txt', content: '审批后写入\n',
        });
      } catch {
        await ctx.client.notify(acp.methods.client.session.update, {
          sessionId,
          update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: '委托写入已取消' } },
        });
      }
      return { stopReason: 'end_turn' };
    }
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

if (process.argv.includes('--acp-v2')) {
  const mockV2 = acpV2.agent({ name: 'Vela Mock ACP v2' })
    .onRequest(acpV2.methods.agent.initialize, () => ({
      protocolVersion: acpV2.PROTOCOL_VERSION,
      info: { name: 'vela-mock-v2', version: VELA_VERSION },
      capabilities: { session: { systemPrompt: {}, additionalDirectories: {} } },
    }))
    .onRequest(acpV2.methods.agent.session.new, () => ({ sessionId: 'mock-v2-session' }))
    .onRequest(acpV2.methods.agent.session.resume, async ({ client, params }) => {
      if (params.additionalDirectories?.length !== 1 || params.mcpServers?.length !== 1 || !params.systemPrompt) {
        throw new Error('ACP v2 session restore context incomplete');
      }
      await client.notify(acpV2.methods.client.session.update, {
        sessionId: params.sessionId, update: { sessionUpdate: 'state_update', state: 'idle' },
      });
      return {};
    })
    .onRequest(acpV2.methods.agent.session.prompt, async ({ client, params }) => {
      const { sessionId, prompt } = params;
      const text = prompt.filter(acpV2.ContentBlock.isText).map((item) => item.text).join('');
      await client.notify(acpV2.methods.client.session.update, { sessionId,
        update: { sessionUpdate: 'state_update', state: 'running' } });
      await client.notify(acpV2.methods.client.session.update, { sessionId, update: {
        sessionUpdate: 'agent_message_chunk', messageId: 'mock-v2-response', content: { type: 'text', text: `V2 回复：${text}` },
      } });
      await client.notify(acpV2.methods.client.session.update, { sessionId,
        update: { sessionUpdate: 'state_update', state: 'idle', stopReason: 'end_turn' } });
      return { messageId: 'mock-v2-prompt' };
    });
  mockV2.connect(acpV2.ndJsonStream(input, output));
} else {
  app.connect(acp.ndJsonStream(input, output));
}
