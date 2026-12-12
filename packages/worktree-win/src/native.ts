import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

function nativePath(): string {
  return import.meta.url
    ? fileURLToPath(new URL('../../../target/release/vela-native.exe', import.meta.url))
    : resolve(__dirname, '../../vela-native.exe');
}

export function taskLaunch(command: string, args: string[], shell = false) {
  if (process.platform !== 'win32') return { command, args, shell };
  const helper = nativePath();
  if (!existsSync(helper)) throw new Error('缺少 vela-native.exe，无法绑定 Job Object。请运行 pnpm build:native 或重新解压完整发布包。');
  return { command: helper, args: [shell ? 'shell' : 'run', String(process.pid), command, ...args], shell: false };
}

export function nativeDoctor() {
  if (process.platform !== 'win32') return { code: 0, stdout: 'Windows native: not applicable\n', stderr: '' };
  const result = spawnSync(nativePath(), ['doctor'], { encoding: 'utf8', windowsHide: true, timeout: 10_000 });
  return {
    code: result.status ?? 1,
    stdout: result.stdout ?? '',
    stderr: result.error ? `vela-native: ${result.error.message} (pnpm build:native)\n` : result.stderr,
  };
}
