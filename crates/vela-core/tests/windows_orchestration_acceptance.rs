use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs,
    io::{BufRead, BufReader},
    net::{Shutdown, TcpListener, TcpStream},
    path::Path,
    process::Command,
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use vela_core::{verify, Core, Task};

const PORT: &str = "ADE_PROBE_PORT";
const WINDOWS_FIXTURE: &str = include_str!("fixtures/orchestration-listener.ps1");
const COUNT: usize = 5;

fn git(root: &Path, args: &[impl AsRef<OsStr> + std::fmt::Debug]) -> Result<String> {
    let result = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "core.hooksPath=.git/disabled-hooks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()?;
    ensure!(
        result.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(String::from_utf8(result.stdout)?)
}

fn probe(task: &Task) -> Result<()> {
    let socket = TcpStream::connect_timeout(
        &([127, 0, 0, 1], task.ports[PORT]).into(),
        Duration::from_millis(500),
    )?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    socket.shutdown(Shutdown::Write)?;
    let mut line = String::new();
    BufReader::new(socket).read_line(&mut line)?;
    let result: Value = serde_json::from_str(&line)?;
    ensure!(result["task"] == task.id, "unexpected task: {result}");
    let cwd = result["path"].as_str().context("missing fixture cwd")?;
    ensure!(
        fs::canonicalize(cwd)? == fs::canonicalize(&task.path)?,
        "unexpected task cwd: {cwd}"
    );
    Ok(())
}

fn retry(mut test: impl FnMut() -> Result<()>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(18);
    loop {
        match test() {
            Ok(()) => return Ok(()),
            Err(error) if Instant::now() >= deadline => return Err(error),
            Err(_) => thread::sleep(Duration::from_millis(40)),
        }
    }
}

struct Running {
    core: Arc<Core>,
    workers: Vec<(String, JoinHandle<Result<()>>)>,
}

impl Running {
    fn start(&mut self, task: &Task) {
        let core = self.core.clone();
        let id = task.id.clone();
        let job = task.id.clone();
        self.workers
            .push((id, thread::spawn(move || verify(core, job, "fast".into()))));
    }

    fn stop(&mut self, task: &Task) -> Result<()> {
        self.core.stop(&task.id)?;
        let index = self
            .workers
            .iter()
            .position(|(id, _)| id == &task.id)
            .context("missing fixture worker")?;
        let (_, worker) = self.workers.swap_remove(index);
        worker
            .join()
            .map_err(|_| anyhow::anyhow!("verify panicked"))??;
        ensure!(
            self.core.events(&task.id, 0)?.iter().any(|event| {
                event.kind == "verify.result" && event.data["status"] == "cancelled"
            }),
            "task {} has no cancellation evidence",
            task.id
        );
        retry(|| {
            TcpListener::bind(("127.0.0.1", task.ports[PORT]))
                .context("stopped task listener was not released")?;
            Ok(())
        })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        for (id, _) in &self.workers {
            let _ = self.core.stop(id);
        }
        for (_, worker) in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn init_fixture_repo(root: &Path) -> Result<()> {
    // Git for Windows rejects an empty --template path. Use an actually
    // empty directory outside the fixture repo, so no caller hooks are copied.
    let template = tempfile::tempdir()?;
    let absolute_template = std::path::absolute(template.path())?;
    git(
        root,
        &[
            OsStr::new("init"),
            OsStr::new("--template"),
            absolute_template.as_os_str(),
            OsStr::new("-b"),
            OsStr::new("main"),
        ],
    )?;
    Ok(())
}

#[test]
fn acceptance_fixture_initializes_with_no_template_hooks() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let repo = scratch.path().join("fixture repo with spaces");
    fs::create_dir(&repo)?;
    init_fixture_repo(&repo)?;
    ensure!(git(&repo, &["symbolic-ref", "--short", "HEAD"])?.trim() == "main");
    ensure!(
        !repo.join(".git/hooks").exists(),
        "unexpected template hooks"
    );
    Ok(())
}

#[test]
#[ignore = "explicit isolated Windows Job Object acceptance"]
fn five_live_windows_worktrees_release_processes_ports_and_slots() -> Result<()> {
    if !cfg!(windows) {
        bail!("must run on an isolated Windows runner");
    }
    ensure!(
        std::env::var("VELA_ORCHESTRATION_ACCEPTANCE").as_deref() == Ok("1")
            && std::env::var("GIT_CONFIG_NOSYSTEM").as_deref() == Ok("1")
            && std::env::var_os("GIT_CONFIG_GLOBAL").is_some()
            && std::env::var_os("GIT_TEMPLATE_DIR").is_some(),
        "use tools/test-windows-orchestration.ps1 with its isolated Git environment"
    );
    let home = tempfile::tempdir()?;
    let repo = tempfile::tempdir()?;
    let root = repo.path();
    init_fixture_repo(root)?;
    git(root, &["config", "user.name", "Vela Acceptance"])?;
    git(root, &["config", "user.email", "vela@localhost"])?;
    git(root, &["config", "commit.gpgsign", "false"])?;
    fs::write(root.join("orchestration-listener.ps1"), WINDOWS_FIXTURE)?;
    let base = TcpListener::bind(("127.0.0.1", 0))?
        .local_addr()?
        .port()
        .min(63_000);
    fs::write(
        root.join(".vela.yaml"),
        format!(
            "version: 1\nisolation:\n  ports:\n    {PORT}: {{ base: {base} }}\nverify:\n  fast:\n    - name: loopback acceptance listener\n      timeoutSec: 45\n      run: 'powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File .\\orchestration-listener.ps1'\n"
        ),
    )?;
    git(root, &["add", "."])?;
    git(root, &["commit", "-m", "local fixture"])?;

    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(root)?;
    let (hash, _) = core.preview(&repo_id)?;
    core.trust(&repo_id, &hash)?;
    let mut live = Running {
        core: core.clone(),
        workers: Vec::new(),
    };
    let mut tasks = Vec::new();
    let mut slots = HashSet::new();
    let mut ports = HashSet::new();
    let mut paths = HashSet::new();
    for index in 0..COUNT {
        let id = core.create(&repo_id, &format!("job {index}"), true)?;
        let task = core.task(&id)?;
        ensure!(task.path.starts_with(home.path().join("wt")));
        ensure!(paths.insert(fs::canonicalize(&task.path)?));
        ensure!(slots.insert(task.slot.context("missing managed slot")?));
        ensure!(ports.insert(task.ports[PORT]));
        tasks.push(task);
    }
    for task in &tasks {
        live.start(task);
    }
    retry(|| {
        for task in &tasks {
            ensure!(
                core.task(&task.id)?.state == "VERIFYING",
                "not concurrently active"
            );
            probe(task).with_context(|| format!("loopback probe for {}", task.id))?;
        }
        Ok(())
    })?;
    println!("PASS: five live Windows helper jobs, distinct worktrees, slots and listeners");

    let stopped = &tasks[0];
    live.stop(stopped)?;
    for task in &tasks[1..] {
        ensure!(core.task(&task.id)?.state == "VERIFYING");
        probe(task)?;
    }
    println!("PASS: stopping one reaps its listener; four neighbors still respond");

    core.sleep(&stopped.id)?;
    ensure!(core.task(&stopped.id)?.slot.is_none());
    core.wake(&stopped.id)?;
    ensure!(core.task(&stopped.id)?.branch == stopped.branch);
    core.archive(&stopped.id)?;
    ensure!(!stopped.path.exists());
    let replacement = core.create(&repo_id, "slot reuse", true)?;
    ensure!(core.task(&replacement)?.slot == stopped.slot);
    core.archive(&replacement)?;

    for task in &tasks[1..] {
        live.stop(task)?;
        core.archive(&task.id)?;
        ensure!(!task.path.exists());
    }
    ensure!(core.tasks()?.is_empty());
    ensure!(
        git(root, &["worktree", "list", "--porcelain"])?
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count()
            == 1
    );
    for port in ports {
        TcpListener::bind(("127.0.0.1", port)).context("listener remains after cleanup")?;
    }
    println!("PASS: sleep/wake/archive, slot reuse, directories and listeners released");
    Ok(())
}
