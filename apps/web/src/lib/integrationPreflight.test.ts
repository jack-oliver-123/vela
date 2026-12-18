import { expect, it } from 'vitest';
import { readIntegrationPreflight, type IntegrationPreflight } from './integrationPreflight';

const ready: IntegrationPreflight = {
  task: 'a',
  worktreeBranch: 'vela/task-a',
  targetBranch: 'main',
  workingTree: 'clean',
  independentCommits: true,
  verificationConfigured: true,
  ready: true,
};

it('keeps only the structured local facts and rejects an old task result', () => {
  expect(readIntegrationPreflight({...ready, rawConfig: 'must not display'}, 'a')).toEqual(ready);
  expect(readIntegrationPreflight(ready,'b')).toBeNull();
  expect(readIntegrationPreflight({...ready, targetBranch:'bad\nbranch'}, 'a')).toBeNull();
  expect(readIntegrationPreflight({...ready, targetBranch:ready.worktreeBranch}, 'a')).toBeNull();
});

it('never interprets an unknown or inconsistent snapshot as ready', () => {
  const unknown = { ...ready, targetBranch:null, workingTree:'unknown', independentCommits:null,
    verificationConfigured:false, ready:false };
  expect(readIntegrationPreflight(unknown, 'a')).toEqual(unknown);
  expect(readIntegrationPreflight({...unknown, ready:true}, 'a')).toBeNull();
  expect(readIntegrationPreflight({...ready, independentCommits:false}, 'a')).toBeNull();
  expect(readIntegrationPreflight({...ready, targetBranch:null}, 'a')).toBeNull();
});

it('permits only a typed reason for an unknown tree and rejects raw diagnostics', () => {
  const unknown = {...ready, ready: false, workingTree: 'unknown'} as const;
  for (const workingTreeReason of ['filter_configuration', 'submodule'] as const) {
    const result = {...unknown, workingTreeReason};
    expect(readIntegrationPreflight(result, 'a')).toEqual(result);
    expect(readIntegrationPreflight({...ready, workingTreeReason}, 'a')).toBeNull();
  }
  expect(readIntegrationPreflight({...unknown, workingTreeReason: 'arbitrary config'}, 'a')).toBeNull();
});
