import { isAbsolute, join } from 'node:path';
import { defaultAgentLaunch, type AgentLaunchConfig } from './acp-agent.js';
import { acquireLock, databasePath, releaseLock, velaHome } from './lock.js';
import { rotatingLogs } from './logs.js';
import { claudeLaunch } from './claude-acp.js';
import { VelaRuntime } from './runtime.js';
import { createServer, VELAD_DEFAULT_PORT } from './server.js';

function parseAgentSetting(name: string, fallback: unknown): unknown {
  const raw = process.env[name];
  if (!raw?.trim()) return fallback;
  try {
    return JSON.parse(raw);
  } catch {
    throw new Error(`${name} must contain valid JSON`);
  }
}

function launchFromEnvironment(): AgentLaunchConfig {
  const command = process.env.VELA_AGENT_COMMAND?.trim();
  if (!command) return defaultAgentLaunch();
  const args = parseAgentSetting('VELA_AGENT_ARGS', []);
  if (!Array.isArray(args) || args.some((item) => typeof item !== 'string')) {
    throw new Error('VELA_AGENT_ARGS must be a JSON string array');
  }
  const env = parseAgentSetting('VELA_AGENT_ENV', {});
  if (!env || typeof env !== 'object' || Array.isArray(env) || Object.values(env).some((item) => typeof item !== 'string')) {
    throw new Error('VELA_AGENT_ENV must be a JSON string map');
  }
  return { command, args, env: env as Record<string, string> };
}

async function main(): Promise<void> {
  const port = Number(process.env.VELA_PORT ?? VELAD_DEFAULT_PORT);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new Error('VELA_PORT must be a valid TCP port');
  }
  const prefix = process.env.VELA_CLAUDE_ACP_DIR?.trim();
  if (prefix && process.env.VELA_AGENT_COMMAND?.trim()) throw new Error('Configure only one ACP adapter');
  let agentLaunch: AgentLaunchConfig | undefined;
  let agentError: string | undefined;
  if (prefix) {
    try {
      agentLaunch = await claudeLaunch(prefix);
    } catch (error) {
      agentError = `Claude ACP 校验未通过，已禁止启动：${(error as Error).message}`;
    }
  } else {
    agentLaunch = launchFromEnvironment();
  }
  const webDir = process.env.VELA_WEB_DIR?.trim();
  if (webDir && !isAbsolute(webDir)) {
    throw new Error('VELA_WEB_DIR must be an absolute path to a built web bundle');
  }
  const lock = await acquireLock(port);
  const writeLog = rotatingLogs(join(velaHome(), 'logs'));
  const runtime = new VelaRuntime({
    databasePath: process.env.VELA_DB_PATH || databasePath(),
    agentLaunch,
    agentError,
    onLog: (line) => process.stderr.write(`${line}\n`),
    writeLog,
  });
  await runtime.recover();
  const app = createServer(runtime, lock.token, lock.startedAt, () => {
    releaseLock();
    process.exit(0);
  }, { webDir });
  try {
    await app.listen({ host: '127.0.0.1', port });
    writeLog('system', `velad ready on 127.0.0.1:${port}`);
    process.stdout.write(`${JSON.stringify({ pid: process.pid, port })}\n`);
  } catch (error) {
    await app.close();
    throw error;
  }
  const shutdown = async () => {
    try {
      await app.close();
      process.exitCode = 0;
    } catch (error) {
      process.stderr.write(`velad failed to stop: ${(error as Error).message}\n`);
      process.exitCode = 1;
    } finally {
      releaseLock();
    }
  };
  process.once('SIGINT', () => void shutdown());
  process.once('SIGTERM', () => void shutdown());
}

main().catch((error) => {
  process.stderr.write(`velad failed to start: ${(error as Error).stack ?? error}\n`);
  releaseLock();
  process.exit(1);
});
