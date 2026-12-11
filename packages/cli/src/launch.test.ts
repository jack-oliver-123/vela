import { dirname } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { DAEMON_LAUNCH_ENV, resolveDaemonLaunch } from './index.js';

describe('resolveDaemonLaunch', () => {
  afterEach(() => {
    delete process.env[DAEMON_LAUNCH_ENV];
  });

  it('uses the packaged launch command from the environment', () => {
    process.env[DAEMON_LAUNCH_ENV] = JSON.stringify([
      'C:/tools/node.exe',
      'C:/app/src/vela.cjs',
      '--serve',
    ]);

    const launch = resolveDaemonLaunch();

    expect(launch.command).toBe('C:/tools/node.exe');
    expect(launch.args).toEqual(['C:/app/src/vela.cjs', '--serve']);
    expect(launch.cwd).toBe(dirname('C:/tools/node.exe'));
  });

  it('falls back to the TypeScript entry through tsx', () => {
    const launch = resolveDaemonLaunch();

    expect(launch.command).toBe(process.execPath);
    expect(launch.args.slice(0, 2)).toEqual(['--import', 'tsx']);
    expect(launch.args[2]).toMatch(/main\.ts$/);
    expect(launch.cwd.endsWith('velad')).toBe(true);
  });

  it('rejects a malformed override instead of spawning something arbitrary', () => {
    process.env[DAEMON_LAUNCH_ENV] = 'not json';
    expect(() => resolveDaemonLaunch()).toThrow(/valid JSON/);

    process.env[DAEMON_LAUNCH_ENV] = JSON.stringify([]);
    expect(() => resolveDaemonLaunch()).toThrow(/non-empty/);

    process.env[DAEMON_LAUNCH_ENV] = JSON.stringify(['', '--serve']);
    expect(() => resolveDaemonLaunch()).toThrow(/non-empty/);
  });
});
