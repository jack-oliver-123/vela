import { spawn } from 'node:child_process';
import { resolve } from 'node:path';
import type { VerifyStepResult, VerifyTier } from '@vela/protocol';
import { taskLaunch, type VerifyCommand } from '@vela/worktree-win';
import { containedPath } from './policy.js';

function globToRegExp(glob: string): RegExp {
  const escaped = glob
    .replaceAll('\\', '/')
    .replace(/[.+^${}()|[\]\\]/g, '\\$&')
    .replaceAll('**/', '\u0001')
    .replaceAll('**', '\u0000')
    .replaceAll('*', '[^/]*')
    .replaceAll('?', '[^/]')
    .replaceAll('\u0001', '(?:.*/)?')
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
  env?: NodeJS.ProcessEnv,
  onOutput?: (tail: string, durationMs: number) => void,
): Promise<{
  exitCode: number | null;
  durationMs: number;
  output: string;
}> {
  return new Promise((resolve) => {
    const startedAt = Date.now();
    const launch = taskLaunch(command, [], true);
    const child = spawn(launch.command, launch.args, {
      cwd,
      shell: launch.shell,
      env: {
        ...process.env,
        ...env,
        LANG: 'C.UTF-8',
        LC_ALL: 'C.UTF-8',
        PYTHONIOENCODING: 'utf-8',
        PYTHONUTF8: '1',
        FORCE_COLOR: '0',
      },
      windowsHide: true,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let output = '';
    let timedOut = false;
    let lastUpdate = 0;
    const append = (chunk: string) => {
      output += chunk;
      if (output.length > 200_000) output = output.slice(-200_000);
      const now = Date.now();
      if (now - lastUpdate >= 80) {
        lastUpdate = now;
        onOutput?.(output.slice(-4000), now - startedAt);
      }
    };
    child.stdout?.setEncoding('utf8').on('data', append);
    child.stderr?.setEncoding('utf8').on('data', append);
    const timer = setTimeout(() => {
      timedOut = true;
      child.kill();
      if (launch.shell) {
        child.stdout?.destroy();
        child.stderr?.destroy();
      }
    }, Math.max(1, timeoutSec) * 1000);
    child.once('error', (error) => {
      clearTimeout(timer);
      resolve({
        exitCode: 1,
        durationMs: Date.now() - startedAt,
        output: `${output}\n${error.message}`.trim(),
      });
    });
    child.once('close', (code) => {
      clearTimeout(timer);
      resolve({
        exitCode: timedOut ? null : code,
        durationMs: Date.now() - startedAt,
        output: timedOut ? `${output.trim()}\n验收超时（${timeoutSec}s）` : output.trim(),
      });
    });
  });
}

export async function runVerification(options: {
  cwd: string;
  env?: NodeJS.ProcessEnv;
  tier: VerifyTier;
  steps: VerifyCommand[];
  changedPaths?: string[];
  onStep: (result: VerifyStepResult, stepIndex: number) => void;
  onOutput?: (step: VerifyCommand, stepIndex: number, tail: string, durationMs: number) => void;
  beforeStep?: () => void;
}): Promise<VerifyStepResult[]> {
  const results: VerifyStepResult[] = [];
  for (const [stepIndex, step] of options.steps.entries()) {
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
      options.onStep(skipped, stepIndex);
      continue;
    }
    options.beforeStep?.();
    const cwd = step.cwd && resolve(options.cwd, step.cwd) !== resolve(options.cwd)
      ? containedPath(options.cwd, step.cwd) : options.cwd;
    options.onOutput?.(step, stepIndex, '', 0);
    const run = await runShellCommand(cwd, step.run, step.timeoutSec ?? 120, options.env,
      (tail, durationMs) => options.onOutput?.(step, stepIndex, tail, durationMs));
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
    options.onStep(result, stepIndex);
    if (result.status === 'failed' && !step.optional) break;
  }
  return results;
}
