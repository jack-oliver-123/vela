import { createHash } from 'node:crypto';
import { createReadStream, readdirSync, readFileSync } from 'node:fs';
import { isAbsolute, join } from 'node:path';
import type { AgentLaunchConfig } from './acp-agent.js';

const adapterHash = 'c3d5a4c0de4474ee790249048e8eab9c633b98fadaa4c63eec4360fd1907310a';
const sdkHash = 'd8df70002ca8be488844e66b5c68a5a74a625bd59681243a63ef8381424f67ed';
const executableHash = '80d2f1b12bd1934b9f288bed736e910388289075671e373a6dbfd6ae5aa1c806';

export const claudeProfile = {
  claudeCode: {
    options: {
      settingSources: [],
      strictMcpConfig: true,
      allowDangerouslySkipPermissions: false,
      tools: ['Read', 'Write', 'Edit'],
      settings: {
        disableAutoMode: 'disable',
        permissions: { defaultMode: 'default', disableBypassPermissionsMode: 'disable', ask: ['Read', 'Write', 'Edit'] },
      },
    },
  },
};

async function fileDigest(path: string): Promise<string> {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest('hex');
}

export async function claudeLaunch(prefix: string): Promise<AgentLaunchConfig> {
  if (process.platform !== 'win32' || process.arch !== 'x64' || !isAbsolute(prefix)) {
    throw new Error('受限 Claude ACP 需要 Windows x64 和绝对安装路径。');
  }
  const modules = join(prefix, 'node_modules');
  const adapter = join(modules, '@agentclientprotocol/claude-agent-acp/dist');
  const sdk = join(modules, '@anthropic-ai/claude-agent-sdk/sdk.mjs');
  const executable = join(modules, '@anthropic-ai/claude-agent-sdk-win32-x64/claude.exe');
  const digest = createHash('sha256');
  const files = readdirSync(adapter, { recursive: true, encoding: 'utf8' })
    .map((file) => file.replaceAll('\\', '/')).filter((file) => file.endsWith('.js')).sort();
  for (const file of files) digest.update(file).update(readFileSync(join(adapter, file)));
  if (digest.digest('hex') !== adapterHash || await fileDigest(sdk) !== sdkHash || await fileDigest(executable) !== executableHash) {
    throw new Error('Claude ACP、SDK 或 CLI 与已验证版本不符，无法确认写入审批覆盖。');
  }
  return {
    command: process.execPath, args: [join(adapter, 'index.js')], preferredProtocol: 1,
    env: { CLAUDE_CODE_EXECUTABLE: executable, CLAUDE_AGENT_ACP_PROTOCOL: 'v1' },
    claudeRestricted: true,
  };
}
