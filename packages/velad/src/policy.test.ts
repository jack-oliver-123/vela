import { describe, expect, it } from 'vitest';
import { evaluatePolicy, type PolicyAction } from './policy.js';
import type { StoredPolicy } from './db.js';

const policies: StoredPolicy[] = [
  {
    id: 'l3-force-push',
    scope: 'global',
    actionPattern: 'shell:git push --force*',
    decision: 'Deny',
    reason: 'L3',
    riskLevel: 'L3',
  },
  {
    id: 'l2-install',
    scope: 'global',
    actionPattern: 'shell:* install*',
    decision: 'Ask',
    reason: 'L2',
    riskLevel: 'L2',
  },
];

function evaluate(
  action: PolicyAction,
  grants: string[] = [],
) {
  return evaluatePolicy({
    action,
    policies,
    grants: (pattern) => grants.includes(pattern),
    sandboxTier: 'workspaceWrite',
  });
}

describe('Policy Evaluator', () => {
  it('distinguishes safe Git queries, local checks, high-impact commands and hard denials', () => {
    expect(evaluate({ kind: 'git', target: 'git diff --stat' })).toMatchObject({ riskLevel: 'L0', decision: 'Allow' });
    expect(evaluate({ kind: 'shell', target: 'pnpm test' })).toMatchObject({ riskLevel: 'L1', decision: 'Ask' });
    expect(evaluate({ kind: 'shell', target: 'pnpm test' }, ['shell:pnpm test'])).toMatchObject({ decision: 'Allow' });
    for (const command of ['git push', 'prisma migrate deploy', 'pnpm test && npm install']) {
      expect(evaluate({ kind: 'shell', target: command }, [`shell:${command}`])).toMatchObject({ riskLevel: 'L2', decision: 'Ask' });
    }
    expect(evaluate({ kind: 'git', target: 'git push --force origin main' })).toMatchObject({ riskLevel: 'L3', decision: 'Deny' });
    expect(evaluate({ kind: 'shell', target: 'rm -rf /' })).toMatchObject({ riskLevel: 'L3', decision: 'Deny' });
  });
  it('hard-denies force push even when a matching session grant exists', () => {
    const action = { kind: 'shell' as const, target: 'git push --force origin main' };
    const result = evaluate(action, ['shell:git push --force origin main']);
    expect(result).toMatchObject({
      decision: 'Deny',
      riskLevel: 'L3',
      ruleName: 'L3_FORCE_PUSH',
      autoAllowed: false,
    });
  });

  it('auto-allows reads and reports L0', () => {
    expect(evaluate({ kind: 'fs.read', target: 'src/index.ts' })).toMatchObject({
      decision: 'Allow',
      riskLevel: 'L0',
    });
  });

  it('permits session grants only for ungranted L1 writes', () => {
    const action = { kind: 'fs.write' as const, target: 'src/new.ts' };
    expect(
      evaluate(action, ['fs.write:src/new.ts']).decision,
    ).toBe('Allow');
    expect(
      evaluate(
        { kind: 'shell', target: 'pnpm install' },
        ['shell:pnpm install'],
      ).decision,
    ).toBe('Ask');
  });

  it('denies paths escaping the managed workspace', () => {
    const result = evaluatePolicy({
      action: {
        kind: 'fs.write',
        target: '../outside.txt',
        worktreePath: process.cwd(),
      },
      policies,
      grants: () => true,
      sandboxTier: 'workspaceWrite',
    });
    expect(result.ruleName).toBe('L3_PATH_ESCAPE');
  });

  it('denies writes in readOnly sandbox tier', () => {
    const result = evaluatePolicy({
      action: { kind: 'fs.write', target: 'src/a.ts' },
      policies,
      grants: () => true,
      sandboxTier: 'readOnly',
    });
    expect(result.ruleName).toBe('SANDBOX_READ_ONLY');
  });
});
