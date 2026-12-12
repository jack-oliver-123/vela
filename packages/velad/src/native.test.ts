import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { expect, it } from 'vitest';
import { taskLaunch } from '@vela/worktree-win';
import { runVerification } from './verify.js';

it.runIf(process.platform === 'win32')('reaps the live command when the daemon exits', async () => {
  const parent = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { windowsHide: true });
  const launch = taskLaunch(process.execPath, ['-e', 'console.log(process.pid); setInterval(() => {}, 1000)']);
  launch.args[1] = String(parent.pid);
  const helper = spawn(launch.command, launch.args, { windowsHide: true });
  const closed = once(helper, 'close');
  try {
    const [chunk] = await once(helper.stdout, 'data');
    const pid = Number(chunk.toString('utf8').trim());
    expect(pid).toBeGreaterThan(0);
    expect(process.kill(pid, 0)).toBe(true);
    parent.kill();
    await closed;
    expect(() => process.kill(pid, 0)).toThrow();
  } finally {
    if (!parent.killed) parent.kill();
    if (helper.exitCode === null) helper.kill();
  }
});

it.runIf(process.platform === 'win32')('terminates a timed-out verification command and preserves UTF-8 output', async () => {
  const [result] = await runVerification({
    cwd: process.cwd(), tier: 'fast', onStep: () => {},
    steps: [{ name: 'timeout', timeoutSec: 1, run: `node -e "console.log('验收',process.pid);setInterval(()=>{},1000)"` }],
  });
  expect(result).toMatchObject({ status: 'failed', exitCode: null });
  expect(result?.logTail).toContain('验收超时');
  const pid = Number(result?.logTail.match(/验收 (\d+)/)?.[1]);
  expect(pid).toBeGreaterThan(0);
  expect(() => process.kill(pid, 0)).toThrow();
});
