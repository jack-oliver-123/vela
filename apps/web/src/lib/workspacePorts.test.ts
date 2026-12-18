import { describe, expect, it } from 'vitest';
import { workspacePortRows } from './workspacePorts';

describe('worktree port allocations', () => {
  const managed = { managed: true, slot: 0, ports: { WEB_PORT: 3001, DATABASE_PORT: 5432 } };
  it('projects only the supplied allocation into local candidates and remote port numbers', () => {
    expect(workspacePortRows(managed, true)).toEqual([
      { name: 'WEB_PORT', value: '127.0.0.1:3001' },
      { name: 'DATABASE_PORT', value: '127.0.0.1:5432' },
    ]);
    expect(workspacePortRows(managed, false)[0].value).toBe('3001');
  });
  it('does not expose unmanaged or released assignments', () => {
    expect(workspacePortRows({ ...managed, managed: false }, true)).toEqual([]);
    expect(workspacePortRows({ ...managed, slot: null }, true)).toEqual([]);
  });
  it('rejects values outside the integer TCP/UDP port range', () => {
    expect(workspacePortRows({
      ...managed, ports: { zero: 0, negative: -1, fractional: 80.5, overflow: 65536, max: 65535 },
    }, true)).toEqual([{ name: 'max', value: '127.0.0.1:65535' }]);
  });
});
