import { spawn } from 'node:child_process';
import type { VerifyStepResult, VerifyTier } from '@vela/protocol';
import type { VerifyCommand } from '@vela/worktree-win';

function globToRegExp(glob: string): RegExp {
  const escaped = glob
    .replaceAll('\\', '/')
    .replace(/[.+^${}()|[\]\\]/g, '\\$&')
    .replaceAll('**', '\u0000')
    .replaceAll('*', '[^/]*')
    .replaceAll('\u0000', '.*');
  return new RegExp(`^${escaped}$`, 'i');
}

export function shouldRunStep(
  step: VerifyCommand,
  changedPaths: string[] | undefined,
): boolean {
  if (!step.when?.length) return true;
  if (!changedPaths?.length) return false;
  return step.when.some((pattern) => {
    const matcher = globToRegExp(pattern);
    return changedPaths.some((path) =>
      matcher.test(path.replaceAll('\\', '/')),
    );
  });
}

function runShellCommand(
  cwd: string,
  command: string,
  timeoutSec: number,
): Promise<{
  exitCode: number | null;
  durationMs: number;
  output: string;
}> {
  return new Promise((resolve) => {
    const startedAt = Date.now();
    const child = spawn(command, {
      cwd,
      shell: true,
      env: {
        ...process.env,
        LANG: 'C.UTF-8',
        LC_ALL: 'C.UTF-8',
        PYTHONIOENCODING: 'utf-8',
        FORCE_COLOR: '0',
      },
      windowsHide: true,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let output = '';
    const append = (chunk: Buffer | string) => {
      output += chunk.toString();
      if (output.length > 200_000) output = output.slice(-200_000);
    };
    child.stdout?.on('data', append);
    child.stderr?.on('data', append);
    const timer = setTimeout(() => {
      child.kill();
    }, Math.max(1, timeoutSec) * 1000);
    child.once('error', (error) => {
      clearTimeout(timer);
      resolve({
        exitCode: 1,
        durationMs: Date.now() - startedAt,
        output: `${output}\n${error.message}`.trim(),
      });
    });
    child.once('exit', (code) => {
      clearTimeout(timer);
      resolve({
        exitCode: code,
        durationMs: Date.now() - startedAt,
        output: output.trim(),
      });
    });
  });
}

export async function runVerification(options: {
  cwd: string;
  tier: VerifyTier;
  steps: VerifyCommand[];
  changedPaths?: string[];
  onStep: (result: VerifyStepResult) => void;
}): Promise<VerifyStepResult[]> {
  const results: VerifyStepResult[] = [];
  for (const step of options.steps) {
    if (!shouldRunStep(step, options.changedPaths)) {
      const skipped: VerifyStepResult = {
        tier: options.tier,
        stepName: step.name,
        command: step.run,
        status: 'skipped',
        exitCode: null,
        durationMs: 0,
        logTail: 'when 路径条件未命中',
      };
      results.push(skipped);
      options.onStep(skipped);
      continue;
    }
    const run = await runShellCommand(
      options.cwd,
      step.run,
      step.timeoutSec ?? 120,
    );
    const result: VerifyStepResult = {
      tier: options.tier,
      stepName: step.name,
      command: step.run,
      status: run.exitCode === 0 ? 'passed' : 'failed',
      exitCode: run.exitCode,
      durationMs: run.durationMs,
      logTail: run.output.slice(-4000),
    };
    results.push(result);
    options.onStep(result);
    if (result.status === 'failed') break;
  }
  return results;
}
