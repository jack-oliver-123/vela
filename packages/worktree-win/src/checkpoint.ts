import { mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { runGit, tryRunGit } from './git.js';

export interface CreatedCheckpoint {
  id: string;
  taskId: string;
  turnIndex: number;
  gitRef: string;
  treeOid: string;
  commitOid: string;
  summary: string;
}

function checkpointRef(taskId: string, turnIndex: number): string {
  return `refs/vela/checkpoints/${taskId}/${turnIndex}`;
}

async function makeTemporaryIndexDirectory(worktreePath: string): Promise<string> {
  const gitDir = (await runGit(worktreePath, ['rev-parse', '--absolute-git-dir'])).stdout.trim();
  return mkdtempSync(join(gitDir, 'vela-index-'));
}

export async function createCheckpoint(options: {
  worktreePath: string;
  taskId: string;
  turnIndex: number;
  summary?: string;
}): Promise<CreatedCheckpoint> {
  const tempIndex = await makeTemporaryIndexDirectory(options.worktreePath);
  const indexFile = join(tempIndex, 'index');
  const env = { GIT_INDEX_FILE: indexFile };
  try {
    await runGit(options.worktreePath, ['add', '-A'], { env });
    const tree = await runGit(options.worktreePath, ['write-tree'], { env });
    const treeOid = tree.stdout.trim();
    const head = await tryRunGit(options.worktreePath, [
      'rev-parse',
      '--verify',
      'HEAD',
    ]);
    const args = ['commit-tree', treeOid];
    if (head.ok && head.result?.stdout.trim()) {
      args.push('-p', head.result.stdout.trim());
    }
    const message = options.summary?.trim() || `vela checkpoint ${options.turnIndex}`;
    args.push('-m', message);
    const commit = await runGit(options.worktreePath, args, {
      env: {
        ...env,
        GIT_AUTHOR_NAME: 'Vela',
        GIT_AUTHOR_EMAIL: 'vela@localhost',
        GIT_COMMITTER_NAME: 'Vela',
        GIT_COMMITTER_EMAIL: 'vela@localhost',
      },
    });
    const commitOid = commit.stdout.trim();
    const gitRef = checkpointRef(options.taskId, options.turnIndex);
    await runGit(options.worktreePath, ['update-ref', gitRef, commitOid]);
    return {
      id: `${options.taskId}:${options.turnIndex}`,
      taskId: options.taskId,
      turnIndex: options.turnIndex,
      gitRef,
      treeOid,
      commitOid,
      summary: message,
    };
  } finally {
    rmSync(tempIndex, { recursive: true, force: true });
  }
}

export async function rollbackCheckpoint(options: {
  worktreePath: string;
  gitRef: string;
}): Promise<string> {
  if (!options.gitRef.startsWith('refs/vela/checkpoints/')) {
    throw new Error(`Refusing to roll back non-Vela ref: ${options.gitRef}`);
  }
  const commit = await runGit(options.worktreePath, [
    'rev-parse',
    '--verify',
    options.gitRef,
  ]);
  const commitOid = commit.stdout.trim();
  const tempIndex = await makeTemporaryIndexDirectory(options.worktreePath);
  const env = { GIT_INDEX_FILE: join(tempIndex, 'index') };
  try {
    await runGit(options.worktreePath, ['add', '-A'], { env });
    await runGit(options.worktreePath, ['read-tree', '--reset', '-u', commitOid], { env });
    return commitOid;
  } finally {
    rmSync(tempIndex, { recursive: true, force: true });
  }
}
