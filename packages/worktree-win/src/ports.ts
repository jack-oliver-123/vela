import net from 'node:net';
import { setTimeout as delay } from 'node:timers/promises';
import type { PortSpec } from './config.js';

export function isPortAvailable(
  port: number,
  host = '127.0.0.1',
): Promise<boolean> {
  return new Promise((resolve) => {
    const server = net.createServer();
    server.once('error', () => resolve(false));
    server.once('listening', () => {
      server.close(() => resolve(true));
    });
    server.listen(port, host);
  });
}

export async function waitForPortRelease(ports: number[]): Promise<number[]> {
  let occupied = ports;
  for (let attempt = 0; attempt < 10 && occupied.length; attempt++) {
    if (attempt) await delay(100);
    const available = await Promise.all(ports.map((port) => isPortAvailable(port)));
    occupied = ports.filter((_, index) => !available[index]);
  }
  return occupied;
}

export async function findAvailablePort(
  base: number,
  slot: number,
  stride = 10,
  attempts = 50,
  reserved = new Set<number>(),
): Promise<number> {
  for (let index = 0; index < attempts; index += 1) {
    const port = base + slot + index * stride;
    if (port > 65535) break;
    if (!reserved.has(port) && await isPortAvailable(port)) return port;
  }
  throw new Error(`No free TCP port found from base ${base} for slot ${slot}`);
}

export async function allocatePorts(
  specs: Record<string, PortSpec>,
  slot: number,
  reserved = new Set<number>(),
): Promise<Record<string, number>> {
  const result: Record<string, number> = {};
  for (const [name, spec] of Object.entries(specs)) {
    result[name] = await findAvailablePort(
      spec.base,
      slot,
      spec.stride ?? 10,
      50,
      reserved,
    );
    reserved.add(result[name]!);
  }
  return result;
}

export function interpolateEnv(
  env: Record<string, string>,
  values: Record<string, number | string>,
): Record<string, string> {
  const result: Record<string, string> = {};
  for (const [key, value] of Object.entries(env)) {
    result[key] = value.replace(/\$\{([A-Z0-9_]+)\}/g, (_, name: string) => {
      const replacement = values[name];
      return replacement === undefined ? '' : String(replacement);
    });
  }
  return result;
}
