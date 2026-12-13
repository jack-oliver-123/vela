#!/usr/bin/env node
/**
 * Build the Windows portable release: a folder holding node.exe, the bundled
 * launcher, the built web assets and a `vela.cmd` shim, plus a zip archive.
 *
 * Usage: node scripts/build-portable.mjs [--label <label>] [--skip-web] [--no-zip]
 */
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  cpSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');

function argValue(name, fallback) {
  const index = process.argv.indexOf(name);
  return index >= 0 && process.argv[index + 1] ? process.argv[index + 1] : fallback;
}

const skipWeb = process.argv.includes('--skip-web');
if (process.platform !== 'win32' || process.arch !== 'x64') throw new Error('Build the portable package on Windows x64');
const noZip = process.argv.includes('--no-zip');
const rootPkg = JSON.parse(readFileSync(join(ROOT, 'package.json'), 'utf8'));
const label = argValue('--label', `${rootPkg.version}-preview.1`);
if (!/^\d+\.\d+\.\d+(?:-[a-z0-9]+(?:[.-][a-z0-9]+)*)?$/i.test(label)) throw new Error('Invalid portable version label');
const folderName = `vela-${label}-win-x64`;

const releaseRoot = join(ROOT, 'release');
const stage = join(releaseRoot, folderName);
const work = join(releaseRoot, '.staging');
mkdirSync(releaseRoot, { recursive: true });
if (dirname(realpathSync(releaseRoot)) !== realpathSync(ROOT) || lstatSync(releaseRoot).isSymbolicLink()) {
  throw new Error('The release directory must be a real child directory of the repository');
}

function resetOutput(path) {
  if (dirname(path) !== releaseRoot || lstatSync(path, { throwIfNoEntry: false })?.isSymbolicLink()) {
    throw new Error(`Refusing to reset portable output: ${path}`);
  }
  rmSync(path, { recursive: true, force: true });
}

function run(commandLine, cwd = ROOT) {
  // Windows needs a shell to resolve `pnpm`; passing one command string avoids
  // Node's "args with shell" deprecation warning.
  execFileSync(commandLine, { cwd, stdio: 'inherit', shell: true });
}

function sha256(file) {
  const hash = createHash('sha256');
  hash.update(readFileSync(file));
  return hash.digest('hex');
}

if (skipWeb) {
  if (!existsSync(join(ROOT, 'apps/web/dist/index.html'))) {
    throw new Error('apps/web/dist is missing; run the web build or drop --skip-web');
  }
} else {
  console.log('[1/5] building web assets');
  run('pnpm --filter @vela/web build');
}

console.log('[2/5] building Windows binaries and bundling the launcher');
run('pnpm build:desktop');
resetOutput(work);
mkdirSync(join(work, 'app/src'), { recursive: true });
mkdirSync(join(work, 'app/mock'), { recursive: true });

// The bundle keeps the source layout (`src/` next to `sql/`) so the packaged
// entry can point VELA_SCHEMA_PATH at the shipped schema file.
const shared = {
  bundle: true,
  platform: 'node',
  format: 'cjs',
  target: 'node22',
  minify: true,
  sourcemap: false,
  legalComments: 'none',
  logLevel: 'warning',
  // CJS has no import.meta; the packaged entry passes its asset paths through
  // VELA_SCHEMA_PATH / VELA_MOCK_AGENT instead of URL resolution.
  logOverride: { 'empty-import-meta': 'silent' },
};

await build({
  ...shared,
  entryPoints: [join(ROOT, 'packages/cli/src/packaged.ts')],
  outfile: join(work, 'app/src/vela.cjs'),
});

await build({
  ...shared,
  entryPoints: [join(ROOT, 'packages/velad/src/mock-acp-agent.ts')],
  outfile: join(work, 'app/mock/mock-acp-agent.cjs'),
});

console.log('[3/5] assembling the portable folder');
resetOutput(stage);
mkdirSync(join(stage, 'app'), { recursive: true });
cpSync(join(work, 'app'), join(stage, 'app'), { recursive: true });
cpSync(join(ROOT, 'apps/web/dist'), join(stage, 'app/web'), { recursive: true });
cpSync(join(ROOT, 'packages/velad/sql'), join(stage, 'app/sql'), { recursive: true });
cpSync(process.execPath, join(stage, 'node.exe'));
cpSync(join(ROOT, 'target/release/vela-native.exe'), join(stage, 'vela-native.exe'));
cpSync(join(ROOT, 'target/release/vela-desktop.exe'), join(stage, 'Vela.exe'));

writeFileSync(
  join(stage, 'vela.cmd'),
  '@echo off\r\nsetlocal\r\n"%~dp0node.exe" "%~dp0app\\src\\vela.cjs" %*\r\n',
);
writeFileSync(
  join(stage, 'README.txt'),
  `Vela ${label} — Windows x64 portable build

Quick start
  1. Double-click Vela.exe (Windows 11 + WebView2) or vela.cmd for the browser.
  2. Closing the desktop window hides it to the tray. Quit there, then use vela.cmd stop to stop velad.
  3. Data, logs and the local token live in %USERPROFILE%\\.vela

Commands
  vela.cmd              start velad and open the browser
  vela.cmd start --port <p>
  vela.cmd stop
  vela.cmd status
  vela.cmd --serve      run velad in the foreground (logs on the terminal)
  vela.cmd doctor

Known limits of this preview
  - Run vela.cmd doctor to check WebView2, Job Object and Credential Manager.
  - With no agent configured, the built-in Mock ACP agent is used so the UI can
    be walked end to end. It is not a model: set VELA_AGENT_COMMAND /
    VELA_AGENT_ARGS / VELA_AGENT_ENV to run a real ACP agent.
  - External Agent self-check reports protocol and permission coverage. Agents
    whose pre-write approval coverage cannot be verified are not started in
    Vela's approval-enforced modes.
  - Keep vela-native.exe next to Vela.exe. Missing Job Object support blocks task launch.
  - After daemon restart the browser reacquires authorization in memory. In-flight
    operations are not replayed automatically.
  - Single user, loopback only (127.0.0.1). The token is stored in plain text at
    %USERPROFILE%\\.vela\\velad.lock.json — do not sync that folder to a cloud drive.

Node runtime: ${process.version} (bundled as node.exe)
`,
);

console.log('[4/5] checksums');
const files = readdirSync(stage, { recursive: true, withFileTypes: true })
  .filter((entry) => entry.isFile())
  .map((entry) => relative(stage, join(entry.parentPath, entry.name)))
  .sort();
const lines = files.map((file) => `${sha256(join(stage, file))}  ${file}`);
writeFileSync(join(stage, 'SHA256SUMS.txt'), `${lines.join('\r\n')}\r\n`);

if (noZip) {
  console.log(`[5/5] skipped zip; folder at ${stage}`);
} else {
  const zipPath = join(releaseRoot, `${folderName}.zip`);
  rmSync(zipPath, { force: true });
  console.log(`[5/5] zipping ${zipPath}`);
  execFileSync(
    'powershell.exe',
    [
      '-NoProfile',
      '-NonInteractive',
      '-Command',
      `Compress-Archive -Path '${stage}\\*' -DestinationPath '${zipPath}' -CompressionLevel Optimal -Force`,
    ],
    { stdio: 'inherit' },
  );
  const size = (statSync(zipPath).size / 1024 / 1024).toFixed(1);
  writeFileSync(`${zipPath}.sha256`, `${sha256(zipPath)}  ${folderName}.zip\n`);
  console.log(`done: ${zipPath} (${size} MB)`);
}
console.log(`folder: ${stage}`);
console.log(`uncompressed: ${(statSync(join(stage, 'node.exe')).size / 1024 / 1024).toFixed(1)} MB node.exe`);
