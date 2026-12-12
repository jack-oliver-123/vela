import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import {
  createWorktree, findAvailablePort, isPortAvailable, listWorktrees, loadConfig,
  removeWorktree, runGit, taskLaunch, waitForPortRelease,
} from '../packages/worktree-win/src/index.ts';

assert.equal(process.platform, 'win32');
const rounds = Number(process.argv[2] ?? 20);
assert(Number.isSafeInteger(rounds) && rounds > 0);
const repoRoot = mkdtempSync(join(tmpdir(), 'vela-1003-jobs-'));
const vite = resolve('apps/web/node_modules/vite/bin/vite.js');
assert(existsSync(vite));
console.log('Fixture:', repoRoot);
await runGit(repoRoot, ['init', '-b', 'main']);
writeFileSync(join(repoRoot, '.gitignore'), 'target/\nnode_modules/\n.vite/\n');
writeFileSync(join(repoRoot, 'pom.xml'), `<project>
  <modelVersion>4.0.0</modelVersion><groupId>dev.vela</groupId><artifactId>job</artifactId><version>1</version>
  <build><plugins><plugin><artifactId>maven-antrun-plugin</artifactId><version>3.1.0</version>
  <configuration><target><echo message="VELA_MAVEN_READY"/><sleep seconds="120"/></target></configuration>
  </plugin></plugins></build>
</project>`);
await runGit(repoRoot, ['add', '.']);
await runGit(repoRoot, ['-c', 'user.name=Vela', '-c', 'user.email=fixture@example.test', 'commit', '-m', 'Job fixture']);
const { config } = loadConfig(repoRoot);

function descendants(roots: number[]) {
  const data = execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command',
    'Get-CimInstance Win32_Process | Select-Object Name,ProcessId,ParentProcessId | ConvertTo-Json -Compress'],
  { windowsHide: true, encoding: 'utf8' });
  const processes: { Name: string; ProcessId: number; ParentProcessId: number }[] = JSON.parse(data);
  const ids = new Set(roots);
  for (const parent of ids) {
    for (const entry of processes) if (entry.ParentProcessId === parent) ids.add(entry.ProcessId);
  }
  return processes.filter((entry) => ids.has(entry.ProcessId));
}

for (let round = 1; round <= rounds; round++) {
  const { path } = await createWorktree({ repoRoot, config, baseRef: 'HEAD', branchSlug: 'job', fetch: false });
  const port = await findAvailablePort(38710, round);
  const launches = [taskLaunch('mvn -B -ntp org.apache.maven.plugins:maven-antrun-plugin:3.1.0:run', [], true),
    taskLaunch(process.execPath, [vite, '--host', '127.0.0.1', '--strictPort', '--port', String(port)])];
  let output = '';
  const jobs = launches.map((launch) => {
    const child = spawn(launch.command, launch.args, {
      cwd: path, windowsHide: true, env: { ...process.env, MAVEN_OPTS: `${process.env.MAVEN_OPTS ?? ''} -Dfile.encoding=UTF-8` },
    });
    for (const stream of [child.stdout, child.stderr]) stream.setEncoding('utf8').on('data', (text) => { output += text; });
    return { child, closed: once(child, 'close') };
  });
  let tree: ReturnType<typeof descendants>;
  try {
    const deadline = Date.now() + 90_000;
    while (!output.includes('VELA_MAVEN_READY') || await isPortAvailable(port)) {
      if (Date.now() > deadline || jobs.some(({ child }) => child.exitCode !== null)) throw new Error(output);
      await delay(50);
    }
    tree = descendants(jobs.map(({ child }) => child.pid!));
    assert(tree.some((item) => item.Name === 'java.exe') && tree.some((item) => item.Name === 'node.exe'));
  } finally {
    for (const { child } of jobs) child.kill('SIGKILL');
    await Promise.all(jobs.map(({ closed }) => closed));
  }
  assert.deepEqual(await waitForPortRelease([port]), []);
  for (const item of tree) assert.throws(() => process.kill(item.ProcessId, 0), { code: 'ESRCH' });
  await removeWorktree({ repoRoot, path });
  assert(!existsSync(path));
  assert.equal((await listWorktrees(repoRoot)).length, 1);
  console.log({ round, port, exited: tree.map((item) => item.ProcessId), removed: true });
}
rmSync(repoRoot, { recursive: true });
console.log(`${rounds} rounds passed, EBUSY=0`);
