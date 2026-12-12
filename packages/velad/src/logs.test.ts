import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, it } from 'vitest';
import { rotatingLogs } from './logs.js';

it('bounds independent system, agent/Git and verification logs and redacts credentials', () => {
  const directory = mkdtempSync(join(tmpdir(), 'vela-log-'));
  try {
    const write = rotatingLogs(directory, 55);
    for (const category of ['system', 'agent-git', 'verify'] as const) {
      for (let index = 0; index < 5; index++) write(category, `记录 ${index} authorization: Bearer fixture-value`);
      for (const [index, suffix] of ['', '.1', '.2'].entries()) {
        const content = readFileSync(join(directory, `${category}.log${suffix}`), 'utf8');
        expect(content).toContain(`记录 ${4 - index} authorization: [redacted]`);
        expect(content).not.toContain('fixture-value');
      }
    }
    expect(readdirSync(directory)).toHaveLength(9);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
