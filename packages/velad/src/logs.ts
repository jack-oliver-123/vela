import { appendFileSync, existsSync, mkdirSync, renameSync, statSync } from 'node:fs';
import { join } from 'node:path';

export type LogCategory = 'system' | 'agent-git' | 'verify';

export function rotatingLogs(directory: string, limit = 256 * 1024) {
  mkdirSync(directory, { recursive: true });
  return (category: LogCategory, line: string): void => {
    const path = join(directory, `${category}.log`);
    const text = line.replace(/((?:token|authorization|password|api[_-]?key)\s*[:=]\s*)(?:bearer\s+)?[^\s,;]+/gi, '$1[redacted]');
    const entry = `${new Date().toISOString()} ${text.slice(-8_000)}\n`;
    if (existsSync(path) && statSync(path).size + Buffer.byteLength(entry, 'utf8') > limit) {
      if (existsSync(`${path}.1`)) renameSync(`${path}.1`, `${path}.2`);
      renameSync(path, `${path}.1`);
    }
    appendFileSync(path, entry, 'utf8');
  };
}
