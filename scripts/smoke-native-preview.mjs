import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const folder = resolve(process.argv[2]);
const home = join(tmpdir(), `vela-preview-${randomUUID()}`);
const result = spawnSync(join(folder, 'vela-native.exe'), ['doctor'], {
  encoding: 'utf8',
  env: { ...process.env, VELA_HOME: home },
  windowsHide: true,
  timeout: 30_000,
});
if (result.error) throw result.error;
assert.equal(result.status, 1, 'An empty profile must report unconfigured ACP and MCP');
assert.equal(existsSync(home), false, 'Doctor must not initialize the user profile');

const checks = [
  /^Windows 11: OK \(\d+\)$/,
  /^Credential Manager: OK \(read\/write\/delete\)$/,
  /^Job Object: OK \(kill-on-close\)$/,
  process.env.VELA_WSL_CORE || process.env.VELA_WSL_HOME
    ? /^WSL2: OK \(.+"wsl2":true.*\)$/
    : /^WSL2: (OK \(.+"wsl2":true.*\)|FAILED \((WSL 未安装或无法枚举发行版|未发现用户发行版|.+：无法运行核心，.*No such file or directory)\))$/,
  /^ACP profiles: FAILED \(unconfigured \[\]\)$/,
  /^MCP profiles: FAILED \(unconfigured \[\]\)$/,
  /^MCP runtimes: (OK \(uvx=true npx=true\)|FAILED \(PATH uvx=(false npx=(true|false)|true npx=false)\))$/,
  /^Claude login: (OK \(logged_in\)|FAILED \((Claude ACP CLI 未配置|未确认登录，请检查该 ACP 使用的账号)\))$/,
  /^Codex login: FAILED \((ACP CLI 未配置|Codex ACP 独立目录尚未初始化)\)$/,
];
const lines = result.stdout.trim().split(/\r?\n/);
assert.equal(lines.length, checks.length, 'Unexpected doctor output');
checks.forEach((check, index) => assert.match(lines[index], check));
console.log('Native preview: Windows, credential store, Job Object and read-only empty profile checks passed.');
