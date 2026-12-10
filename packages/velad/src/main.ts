import { defaultAgentLaunch, type AgentLaunchConfig } from './acp-agent.js';
import { acquireLock, databasePath, releaseLock } from './lock.js';
import { VelaRuntime } from './runtime.js';
import { createServer, VELAD_DEFAULT_PORT } from './server.js';

function launchFromEnvironment(): AgentLaunchConfig {
  const command = process.env.VELA_AGENT_COMMAND?.trim();
  if (!command) return defaultAgentLaunch();
  const rawArgs = process.env.VELA_AGENT_ARGS?.trim();
  let args: string[] = [];
  if (rawArgs) {
    try {
      const parsed = JSON.parse(rawArgs);
      if (!Array.isArray(parsed) || parsed.some((item) => typeof item !== 'string')) {
        throw new Error('VELA_AGENT_ARGS must be a JSON string array');
      }
      args = parsed;
    } catch (error) {
      throw new Error(`Invalid VELA_AGENT_ARGS: ${(error as Error).message}`);
    }
  }
  let env: Record<string, string> = {};
  if (process.env.VELA_AGENT_ENV) {
    const parsed = JSON.parse(process.env.VELA_AGENT_ENV) as Record<string, string>;
    env = parsed;
  }
  return { command, args, env };
}

async function main(): Promise<void> {
  const port = Number(process.env.VELA_PORT ?? VELAD_DEFAULT_PORT);
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    throw new Error('VELA_PORT must be a valid TCP port');
  }
  const lock = await acquireLock(port);
  const runtime = new VelaRuntime({
    databasePath: process.env.VELA_DB_PATH || databasePath(),
    agentLaunch: launchFromEnvironment(),
    onLog: (line) => process.stderr.write(`${line}\n`),
  });
  const app = createServer(runtime, lock.token, lock.startedAt, () => {
    releaseLock();
    process.exit(0);
  });
  try {
    await app.listen({ host: '127.0.0.1', port });
    process.stdout.write(
      `${JSON.stringify({ pid: process.pid, port, token: lock.token })}\n`,
    );
  } catch (error) {
    releaseLock();
    throw error;
  }
  const shutdown = async () => {
    releaseLock();
    await app.close().catch(() => undefined);
    process.exit(0);
  };
  process.once('SIGINT', () => void shutdown());
  process.once('SIGTERM', () => void shutdown());
}

main().catch((error) => {
  process.stderr.write(`velad failed to start: ${(error as Error).stack ?? error}\n`);
  releaseLock();
  process.exit(1);
});
