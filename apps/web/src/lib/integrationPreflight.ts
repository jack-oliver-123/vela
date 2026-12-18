export interface IntegrationPreflight {
  task: string;
  worktreeBranch: string;
  targetBranch: string | null;
  workingTree: 'clean' | 'dirty' | 'unknown';
  workingTreeReason?: 'filter_configuration' | 'submodule';
  independentCommits: boolean | null;
  verificationConfigured: boolean;
  ready: boolean;
}

export function readIntegrationPreflight(input: unknown, task: string): IntegrationPreflight | null {
  if (input === null || typeof input !== 'object') return null;
  const value = input as Partial<IntegrationPreflight>;
  const branch = (item: unknown): item is string =>
    typeof item === 'string' && item.length > 0 && item.length <= 1024 && !/[\x00-\x20\x7f]/.test(item);
  if (value.task !== task || !branch(value.worktreeBranch)
    || (value.targetBranch !== null && !branch(value.targetBranch))
    || (value.workingTree !== 'clean' && value.workingTree !== 'dirty' && value.workingTree !== 'unknown')
    || (value.independentCommits !== null && typeof value.independentCommits !== 'boolean')
    || typeof value.verificationConfigured !== 'boolean' || typeof value.ready !== 'boolean') return null;
  if (value.targetBranch === value.worktreeBranch
    || (value.targetBranch === null && value.independentCommits !== null)) return null;
  if (value.workingTreeReason !== undefined && (value.workingTree !== 'unknown'
    || (value.workingTreeReason !== 'filter_configuration' && value.workingTreeReason !== 'submodule'))) return null;
  const expectedReady = value.targetBranch !== null
    && value.workingTree === 'clean' && value.independentCommits === true && value.verificationConfigured;
  if (value.ready !== expectedReady) return null;
  return {
    task,
    worktreeBranch: value.worktreeBranch,
    targetBranch: value.targetBranch,
    workingTree: value.workingTree,
    ...(value.workingTreeReason === undefined ? {} : { workingTreeReason: value.workingTreeReason }),
    independentCommits: value.independentCommits,
    verificationConfigured: value.verificationConfigured,
    ready: value.ready,
  };
}
