import { execFile } from 'node:child_process';
import { promisify } from 'node:util';

const execFileAsync = promisify(execFile);

export interface GitResult {
  stdout: string;
  stderr: string;
}

export async function runGit(
  cwd: string,
  args: string[],
  options: { timeoutMs?: number; env?: NodeJS.ProcessEnv } = {},
): Promise<GitResult> {
  try {
    // Vela does not load repository hooks in 1001, including hooks aliased through Git config.
    const result = await execFileAsync('git', ['-c', 'core.hooksPath=/dev/null', ...args], {
      cwd,
      encoding: 'utf8',
      windowsHide: true,
      timeout: options.timeoutMs ?? 30_000,
      maxBuffer: 20 * 1024 * 1024,
      env: {
        ...process.env,
        ...options.env,
        LANG: 'C.UTF-8',
        LC_ALL: 'C.UTF-8',
      },
    });
    return { stdout: result.stdout, stderr: result.stderr };
  } catch (error) {
    const typed = error as Error & {
      stdout?: string;
      stderr?: string;
      code?: number | string;
    };
    const details = [typed.stderr, typed.stdout, typed.message]
      .filter(Boolean)
      .join('\n')
      .trim();
    throw new Error(`git ${args.join(' ')} failed: ${details}`);
  }
}

export async function tryRunGit(
  cwd: string,
  args: string[],
  options: { timeoutMs?: number; env?: NodeJS.ProcessEnv } = {},
): Promise<{ ok: boolean; result?: GitResult; error?: Error }> {
  try {
    return { ok: true, result: await runGit(cwd, args, options) };
  } catch (error) {
    return { ok: false, error: error as Error };
  }
}

export async function gitRoot(path: string): Promise<string> {
  const { stdout } = await runGit(path, ['rev-parse', '--show-toplevel']);
  return stdout.trim();
}
