import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { DAEMON_LAUNCH_ENV, resolveDaemonLaunch } from './index.js';

describe('resolveDaemonLaunch', () => {
  afterEach(() => {
    delete process.env[DAEMON_LAUNCH_ENV];
  });

  it('uses the packaged launch command from the environment', () => {
    // Built from platform-native absolute paths: "C:/..." is not absolute on
    // Linux, which is exactly how the first version of this test broke CI.
    const command = process.execPath;
    const entry = join(tmpdir(), 'vela-app', 'vela.cjs');
    process.env[DAEMON_LAUNCH_ENV] = JSON.stringify([command, entry, '--serve']);

    const launch = resolveDaemonLaunch();

    expect(launch.command).toBe(command);
    expect(launch.args).toEqual([entry, '--serve']);
    expect(launch.cwd).toBe(dirname(command));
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
