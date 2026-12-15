#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const pkg = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));
const label = process.argv.includes('--label') ? process.argv[process.argv.indexOf('--label') + 1] : `${pkg.version}-preview.1`;
if (!/^\d+\.\d+\.\d+(?:-[a-z0-9]+(?:[.-][a-z0-9]+)*)?$/i.test(label)) throw new Error('Invalid version label');
const winOnly = process.argv.includes('--win-only');
const name = `vela-${label}-win-x64`;
const stage = join(root, 'release', name);
const release = join(root, 'release');
if (process.platform !== 'win32' || process.arch !== 'x64') throw new Error('Build the native package on Windows x64');
if (!existsSync(join(root, 'target/release/vela-native.exe'))) throw new Error('Run pnpm build:native first');
const wsl = join(root, 'target/wsl/vela-wsl');
if (!winOnly && (!existsSync(wsl) || !readFileSync(wsl).subarray(0, 4).equals(Buffer.from([127, 69, 76, 70])))) {
  throw new Error('Build the Linux core in WSL2 and copy the ELF to target/wsl/vela-wsl, or pass --win-only');
}
if (!label.startsWith(`${pkg.version}-`) && label !== pkg.version) throw new Error('Version label does not match package.json');

execFileSync('cargo', ['+nightly', 'build', '--release', '--locked', '-p', 'vela', '-p', 'vela-native'], { cwd: root, stdio: 'inherit' });
execFileSync('cargo', ['+nightly', 'build', '--release', '--locked', '-p', 'vela-core', '--bin', 'vela-mcp'], { cwd: root, stdio: 'inherit' });
if (existsSync(stage)) rmSync(stage, { recursive: true, force: true });
mkdirSync(stage, { recursive: true });
cpSync(join(root, 'target/release/vela.exe'), join(stage, 'Vela.exe'));
cpSync(join(root, 'target/release/vela-native.exe'), join(stage, 'vela-native.exe'));
cpSync(join(root, 'target/release/vela-mcp.exe'), join(stage, 'vela-mcp.exe'));
if (!winOnly) cpSync(wsl, join(stage, 'vela-wsl'));
writeFileSync(join(stage, 'README.txt'), `Vela ${label} — native Windows x64${winOnly ? ' (Windows only)' : ''}

No Node.js, browser, Tauri or WebView2 runtime is required.

  Vela.exe                 Native GPUI workspace
  vela-native.exe doctor   Check Windows, credentials, Job, ACP and MCP${winOnly ? '' : '\n  vela-wsl                 Optional Linux x64 core for WSL2 (Ubuntu 24.04)'}
  vela-mcp.exe             Read-only stdio MCP server for external agents
${winOnly ? '' : `From the unpacked directory in PowerShell, install the optional Linux core:
  wsl -d Ubuntu --exec bash -c 'install -Dm755 ./vela-wsl "$HOME/.local/bin/vela-wsl"'
  .\\vela-native.exe doctor
Use Ctrl+K to select a distribution. Use Linux repository paths under /home,
not /mnt/c or UNC shares. Linux data is stored in ~/.vela inside that distribution.
`}
Data: %USERPROFILE%\\.vela\\native.db and .vela\\wt
Override the profile with VELA_HOME.

Closing the window hides Vela when the tray is available. Use Quit in the
tray menu to exit. Managed tasks use a Windows Job Object. On restart,
interrupted writes and commands are never replayed automatically.

Mock is a simulator. The built-in kernel runs local tools unless a trusted
JSONL model is configured. External ACP and MCP programs require verification.
`);
const files = readdirSync(stage, { recursive: true, withFileTypes: true })
  .filter((entry) => entry.isFile()).map((entry) => relative(stage, join(entry.parentPath, entry.name))).sort();
const lines = files.map((file) => `${createHash('sha256').update(readFileSync(join(stage, file))).digest('hex')}  ${file}`);
writeFileSync(join(stage, 'SHA256SUMS.txt'), `${lines.join('\r\n')}\r\n`);
const zip = join(release, `${name}.zip`);
if (existsSync(zip)) rmSync(zip, { force: true });
execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command',
  `Compress-Archive -Path '${stage}\\*' -DestinationPath '${zip}' -CompressionLevel Optimal -Force`], { stdio: 'inherit' });
writeFileSync(`${zip}.sha256`, `${createHash('sha256').update(readFileSync(zip)).digest('hex')}  ${name}.zip\n`);
console.log(`folder: ${stage}`);
console.log(`zip: ${zip} (${(statSync(zip).size / 1024 / 1024).toFixed(1)} MB)`);
