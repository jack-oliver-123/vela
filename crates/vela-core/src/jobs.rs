/// 取消通道工作端（回合状态机，issue #239）；旧名保留供既有测试构造。
#[cfg(test)]
pub(crate) use crate::turn_lifecycle::CancelWork as Cancel;
use crate::{
    turn_lifecycle::{cancel_channel, CancelSignal},
    workspace, Core, Task,
};
use anyhow::{ensure, Context, Result};
use globset::Glob;
use serde_json::json;
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    sync::{mpsc, Arc},
    thread,
    time::{Duration, Instant},
};

/// Whether a queued follow-up has actually reached the engine.
///
/// `Confirmed` means `follow_up` itself transmitted the prompt (for example a
/// synchronous write to an already running process), so the queue may record
/// it as sent immediately. `Pending` means the prompt only entered a local
/// handoff channel: the engine may still fail to start or initialize before
/// receiving it, so the queue keeps it in the dispatching state until the
/// worker confirms real transmission via
/// `Core::confirm_prompt_delivery`. An unconfirmed prompt that settles is
/// reported as delivery-unknown, never as sent, and is not resent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FollowUpDelivery {
    Confirmed,
    Pending,
}

pub trait Work: Send {
    fn begin(&mut self, _core: &Arc<Core>, _task: &str, _turn: &str) -> Result<()> {
        Ok(())
    }
    fn accepts_follow_up(&self) -> bool {
        false
    }
    fn accepts_steer(&self) -> bool {
        false
    }
    fn follow_up(&mut self, _turn: &str, _text: &str) -> Result<FollowUpDelivery> {
        anyhow::bail!("当前执行不支持排队")
    }
    fn steer(&mut self, _request: &str, _text: &str) -> Result<()> {
        anyhow::bail!("当前引擎不支持当前轮插话")
    }
    fn cancel(&mut self);
    fn join(self);
    fn batch_chunks(&self) -> bool {
        false
    }
}

/// How long to keep draining stdout/stderr after the verify process itself
/// has exited. A descendant that inherited the pipe write ends (and escaped
/// the Job Object / process group) must not hold verify — and with it stop —
/// hostage forever: after this grace period the reader threads are detached
/// and the log is reported as truncated instead of joining them unbounded.
const PIPE_DRAIN_GRACE: Duration = Duration::from_secs(2);
/// How long to wait for a terminated verify process to exit before force
/// killing it. On Linux the direct child is the `vela-wsl --job`
/// supervisor, whose descendant cleanup may take up to
/// `SUPERVISOR_CLEANUP_DEADLINE`; force-killing it sooner (the old 5s)
/// bypasses cleanup mid-way and orphans the remaining descendants, so
/// this shares the supervisor grace with `workspace::run_bounded`
/// (issue #433). On Windows terminate is already a kill and the wait
/// returns at once.
const TERMINATE_WAIT: Duration = workspace::SUPERVISOR_TERMINATE_GRACE;
/// How long to wait after the force kill before giving up on reaping the
/// verify process. SIGKILL cannot be caught, so only a process stuck in
/// uninterruptible sleep can outlast this; it does not need the full
/// supervisor grace again.
const FORCE_KILL_WAIT: Duration = Duration::from_secs(5);
/// Most chunks one `drain_available` call may collect before returning to
/// the caller. A process (or a pipe-holding descendant) writing continuously
/// can refill the bounded channel as fast as it is drained, so an uncapped
/// drain could spin forever and the caller's timeout/cancel/deadline checks
/// would never run. Capping each call keeps those checks periodic; leftover
/// chunks are collected on the next round.
const MAX_DRAIN_CHUNKS: usize = 64;
/// Bounded channel between a pipe reader thread and its collector; a full
/// channel back-pressures the reader instead of buffering output unbounded.
const PIPE_CHANNEL_CAPACITY: usize = 64;
/// Cap on each raw log file (`stdout.log` / `stderr.log`) one step may
/// write. The in-memory tail was already bounded, but every chunk was
/// appended to disk without limit, so a flooding verify/integration
/// command (e.g. `yes`) could fill the disk inside its timeout
/// (issue #167). 8 MiB matches the evidence read limit, so a capped log
/// stays readable through the evidence API. Past the cap the pipe keeps
/// draining (the child never blocks on a full pipe) and the tail keeps
/// updating; only the on-disk copy stops growing, and the truncation is
/// reported in the returned log.
const MAX_RAW_LOG_BYTES: u64 = 8 * 1024 * 1024;

enum PipeChunk {
    Data(Vec<u8>),
    Failed(String),
}

/// Collects one output pipe on the calling thread. The reader thread only
/// forwards chunks through a bounded channel, so the caller can stop
/// collecting at a deadline without joining a thread that may be blocked in
/// `read` on a pipe a descendant still holds. Dropping the receiver makes
/// the reader exit on its next chunk instead of writing logs unbounded.
struct PipeCollector {
    receiver: Option<mpsc::Receiver<PipeChunk>>,
    raw: File,
    raw_cap: u64,
    raw_written: u64,
    raw_truncated: bool,
    tail: VecDeque<u8>,
    closed: bool,
    error: Option<String>,
}

impl PipeCollector {
    fn spawn(mut pipe: impl Read + Send + 'static, raw: File) -> Self {
        let (sender, receiver) = mpsc::sync_channel::<PipeChunk>(PIPE_CHANNEL_CAPACITY);
        thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => {
                        if sender
                            .send(PipeChunk::Data(buffer[..count].to_vec()))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(error) => {
                        let _ = sender.send(PipeChunk::Failed(error.to_string()));
                        break;
                    }
                }
            }
        });
        Self {
            receiver: Some(receiver),
            raw,
            raw_cap: MAX_RAW_LOG_BYTES,
            raw_written: 0,
            raw_truncated: false,
            tail: VecDeque::new(),
            closed: false,
            error: None,
        }
    }

    /// Drains chunks currently available without blocking, at most
    /// `MAX_DRAIN_CHUNKS` per call so a continuously writing process cannot
    /// keep the caller from its timeout/cancel/deadline checks. Returns
    /// whether the cap was hit (more chunks may already be queued), letting
    /// the caller skip its idle sleep and drain the next batch at once. Raw
    /// log write failures are remembered (and reported after the process
    /// exits) instead of aborting collection, so the child never blocks on
    /// a full pipe because its log could not be written.
    fn drain_available(&mut self) -> bool {
        let Some(receiver) = &self.receiver else {
            return false;
        };
        for _ in 0..MAX_DRAIN_CHUNKS {
            match receiver.try_recv() {
                Ok(PipeChunk::Data(chunk)) => {
                    if self.error.is_none() {
                        // Write only up to the raw-log cap; past it, keep
                        // draining and updating the tail so the child
                        // never blocks, but stop growing the file.
                        let room = self.raw_cap.saturating_sub(self.raw_written);
                        let kept = (chunk.len() as u64).min(room) as usize;
                        if kept < chunk.len() {
                            self.raw_truncated = true;
                        }
                        match self.raw.write_all(&chunk[..kept]) {
                            Ok(()) => self.raw_written += kept as u64,
                            Err(error) => self.error = Some(error.to_string()),
                        }
                    }
                    self.tail.extend(&chunk);
                    self.tail.drain(..self.tail.len().saturating_sub(48_000));
                }
                Ok(PipeChunk::Failed(error)) => {
                    self.error.get_or_insert(error);
                }
                Err(mpsc::TryRecvError::Empty) => return false,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.closed = true;
                    return false;
                }
            }
        }
        true
    }

    fn detach(&mut self) {
        self.receiver = None;
    }

    fn text(&mut self) -> String {
        String::from_utf8_lossy(self.tail.make_contiguous()).replace('\r', "")
    }
}

fn wait_bounded(
    child: &mut std::process::Child,
    limit: Duration,
) -> Result<Option<std::process::ExitStatus>> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(exit) = child.try_wait()? {
            return Ok(Some(exit));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

pub(crate) fn run(
    command: &mut Command,
    timeout: Duration,
    cancelled: &CancelSignal,
    directory: &Path,
) -> Result<(&'static str, String, Option<i32>)> {
    run_bounded(
        command,
        timeout,
        cancelled,
        directory,
        PIPE_DRAIN_GRACE,
        TERMINATE_WAIT,
    )
}

fn run_bounded(
    command: &mut Command,
    timeout: Duration,
    cancelled: &CancelSignal,
    directory: &Path,
    drain_grace: Duration,
    terminate_wait: Duration,
) -> Result<(&'static str, String, Option<i32>)> {
    let out_file = File::create_new(directory.join("stdout.log"))?;
    let err_file = File::create_new(directory.join("stderr.log"))?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let started = Instant::now();
    let stdout = child.stdout.take().context("缺少验收标准输出")?;
    let stderr = child.stderr.take().context("缺少验收错误输出")?;
    let mut output = PipeCollector::spawn(stdout, out_file);
    let mut errors = PipeCollector::spawn(stderr, err_file);
    let mut notes: Vec<String> = Vec::new();
    let (status, code) = loop {
        // Each drain is capped, so these checks run every round even while
        // the process floods its pipes.
        let draining = output.drain_available();
        let draining = errors.drain_available() || draining;
        if let Some(exit) = child.try_wait()? {
            break (
                if exit.success() { "passed" } else { "failed" },
                exit.code(),
            );
        }
        let stopped = cancelled.is_cancelled();
        if stopped || started.elapsed() >= timeout {
            workspace::terminate(&mut child)?;
            // Termination itself must be bounded too: a process ignoring
            // SIGTERM (or a wedged helper) cannot be allowed to hang stop.
            let mut exit = wait_bounded(&mut child, terminate_wait)?;
            if exit.is_none() {
                let _ = child.kill();
                exit = wait_bounded(&mut child, FORCE_KILL_WAIT)?;
            }
            if exit.is_none() {
                notes.push("验收进程终止后仍未退出，已放弃等待".into());
            }
            break (
                if stopped { "cancelled" } else { "timeout" },
                exit.and_then(|exit| exit.code()),
            );
        }
        if !draining {
            thread::sleep(Duration::from_millis(10));
        }
    };
    // The process has exited (or been abandoned); give its pipes a bounded
    // grace period to reach EOF, then detach the readers instead of joining
    // them. A descendant holding a pipe open truncates the log, never hangs.
    let deadline = Instant::now() + drain_grace;
    loop {
        let draining = output.drain_available();
        let draining = errors.drain_available() || draining;
        if output.closed && errors.closed {
            break;
        }
        if Instant::now() >= deadline {
            notes.push("输出管道未在宽限期内关闭（可能有后台后代持有），日志已截断".into());
            break;
        }
        if !draining {
            thread::sleep(Duration::from_millis(5));
        }
    }
    output.detach();
    errors.detach();
    if output.raw_truncated || errors.raw_truncated {
        notes.push(format!(
            "原始日志超过 {} MiB 上限，后续输出未落盘（尾部摘要仍保留）",
            MAX_RAW_LOG_BYTES / (1024 * 1024)
        ));
    }
    if let Some(error) = output.error.take().or_else(|| errors.error.take()) {
        anyhow::bail!("验收输出读取失败：{error}");
    }
    let output = output.text();
    let errors = errors.text();
    let tail = |text: &str, limit: usize| {
        text.chars()
            .skip(text.chars().count().saturating_sub(limit))
            .collect::<String>()
    };
    let stderr_limit = 11_999 - output.chars().count().min(6000);
    let errors = tail(&errors, stderr_limit);
    let mut log = tail(&output, 11_999 - errors.chars().count());
    if !errors.is_empty() {
        log.push('\n');
        log.push_str(&errors);
    }
    for note in notes {
        if !log.is_empty() {
            log.push('\n');
        }
        log.push_str(&format!("[{note}]"));
    }
    Ok((status, log, code))
}

/// One step of an expanded verification run: the configured verify steps
/// with the Pre/PostTaskExec hooks spliced in, exactly as execution runs
/// them. Approval details must describe this same list (issue #466), so
/// detail generation and execution share this expansion instead of each
/// re-deriving what will run.
pub(crate) struct ExpandedStep {
    pub step: workspace::Step,
    pub hook: bool,
}

pub(crate) fn expanded_verify_steps(
    config: &workspace::Config,
    tier: &str,
) -> Option<Vec<ExpandedStep>> {
    let steps = config.verify.get(tier)?;
    let hook = |event: &str| {
        config.hooks.get(event).map(|command| ExpandedStep {
            step: workspace::Step {
                name: event.into(),
                run: command.clone(),
                cwd: None,
                timeout_sec: Some(60),
                when: vec![],
                optional: false,
                artifacts: vec![],
            },
            hook: true,
        })
    };
    let mut expanded: Vec<ExpandedStep> = Vec::with_capacity(steps.len() + 2);
    expanded.extend(hook("PreTaskExec"));
    expanded.extend(
        steps
            .iter()
            .cloned()
            .map(|step| ExpandedStep { step, hook: false }),
    );
    expanded.extend(hook("PostTaskExec"));
    Some(expanded)
}

pub fn verify(core: Arc<Core>, key: String, tier: String) -> Result<()> {
    verify_attempt(core, key, tier, crate::id(), None).map(drop)
}

pub(crate) fn verify_attempt(
    core: Arc<Core>,
    key: String,
    tier: String,
    run_id: String,
    batch: Option<(&str, &str)>,
) -> Result<bool> {
    let guard = core.workspace_lock()?;
    let task = core.task(&key)?;
    ensure!(task.slot.is_some(), "请先唤醒任务");
    if task.managed {
        core.check_worktree(&task)?;
    }
    if let Some((repo, _)) = batch {
        ensure!(task.managed && task.repo == repo, "工作树归属已变化");

        ensure!(!task.terminal_open, "请先关闭任务终端");
    }
    let load_config = || -> Result<workspace::Config> {
        if let Some((repo, expected)) = batch {
            let entry = core.repo(repo)?;
            let (config, hash) = workspace::load(&entry.root)?;
            ensure!(
                entry.trusted.as_deref() == Some(expected) && hash == expected,
                "批次配置已变化"
            );
            Ok(config)
        } else {
            core.trusted_config(&task.repo)
        }
    };
    let config = load_config()?;
    let steps = expanded_verify_steps(&config, &tier).context("未配置验收步骤")?;
    ensure!(
        steps.iter().any(|expanded| !expanded.hook),
        "未配置验收步骤"
    );
    let changed = if steps.iter().any(|expanded| !expanded.step.when.is_empty()) {
        workspace::changed_files(&task)?
    } else {
        vec![]
    };
    let (work, cancelled, _ack) = cancel_channel();
    core.begin_turn(&key, Box::new(work), run_id.clone(), false)?;
    let result = (|| -> Result<bool> {
        core.state(&key, "VERIFYING", "开始验收")?;
        drop(guard);
        let mut passed = true;
        let mut checked = false;
        for (index, expanded) in steps.iter().enumerate() {
            let step = &expanded.step;
            if cancelled.is_cancelled() {
                return Ok(false);
            }
            if !passed && !expanded.hook {
                continue;
            }
            let relative = format!("evidence/{key}/{run_id}/{index}");
            let directory = workspace::safe_path(&core.home, &relative)?;
            let artifacts = directory.join("artifacts");
            let is_hook = expanded.hook;
            let report =
                |status: &str, duration: u128, log: &str, code: Option<i32>, paths: Vec<String>| {
                    core.event(
                        &key,
                        "verify.result",
                        json!({
                            "tier":tier,"stepName":step.name,"status":status,"durationMs":duration,
                            "logTail":log,"artifactPaths":paths,"runId":run_id,"stepIndex":index,
                            "exitCode":code,"hook":is_hook,"optional":step.optional
                        }),
                    )
                };
            if !step.when.is_empty() {
                let patterns = step
                    .when
                    .iter()
                    .map(|pattern| Glob::new(pattern).map(|glob| glob.compile_matcher()))
                    .collect::<Result<Vec<_>, _>>()?;
                if !changed
                    .iter()
                    .any(|path| patterns.iter().any(|pattern| pattern.is_match(path)))
                {
                    report("skipped", 0, "变更路径未命中 when", None, vec![])?;
                    continue;
                }
            }
            report("running", 0, "", None, vec![])?;
            let started = Instant::now();
            let result = (|| {
                if is_hook {
                    // 命令原文只走不落库的 detail.preview 给审批卡看；
                    // target 只带哈希，否则 permission.request 事件落库后
                    // 模型可经 vela_events 读回 hook 命令（含其中的
                    // token/内网地址），绕过 #107 的隐藏边界（issue #251）。
                    // 会话授权经 detail 哈希仍绑定这一份命令，换命令重新审批。
                    let detail = crate::content_approval_detail("hook", &step.run, false);
                    let target = format!(
                        "hook:{}:sha256:{}",
                        step.name,
                        detail["sha256"].as_str().unwrap_or_default()
                    );
                    let reply = core.request_approval_inner(
                        &key,
                        Some(&run_id),
                        &crate::id(),
                        &target,
                        None,
                        Some(detail),
                        true,
                        false,
                        // 验收钩子由用户发起验收触发，非 agent 自行
                        // 写操作，不受 Bot「仅讨论」权限限制；模型
                        // 触发验收的产品工具已在派发层被拒绝。
                        false,
                    )?;
                    let decision = reply.blocking_recv().context("钩子审批已取消")?;
                    ensure!(
                        matches!(decision.as_str(), "allow_once" | "allow_session"),
                        "钩子审批已拒绝"
                    );
                    core.state(&key, "VERIFYING", "钩子审批通过")?;
                }
                let latest = load_config()?;
                ensure!(latest.hooks == config.hooks, "钩子已变更，停止本轮验收");
                ensure!(core.is_turn_current(&key, &run_id)?, "验收已停止");
                fs::create_dir_all(&artifacts)?;
                let mut command = step_command(&task, &config, step, &artifacts)?;
                command.env(
                    "VELA_VERIFY_STATUS",
                    if passed { "passed" } else { "failed" },
                );
                run(
                    &mut command,
                    Duration::from_secs(step.timeout_sec.unwrap_or(120)),
                    &cancelled,
                    &directory,
                )
            })();
            let duration = started.elapsed().as_millis();
            match result {
                Ok((status, log, code)) => {
                    let paths = match crate::evidence::list(&directory) {
                        Ok(paths) => paths,
                        Err(error) => {
                            report(
                                "failed",
                                duration,
                                &format!("证据扫描失败：{error}"),
                                code,
                                vec![],
                            )?;
                            return Err(error);
                        }
                    };
                    report(status, duration, &log, code, paths)?;
                    if status == "cancelled" {
                        return Ok(false);
                    }
                    checked |= !is_hook && status == "passed";
                    if status != "passed" && !step.optional {
                        passed = false;
                    }
                }
                Err(error) => {
                    report("failed", duration, &error.to_string(), None, vec![])?;
                    return Err(error);
                }
            }
        }
        if batch.is_some() && passed && !checked {
            anyhow::bail!("没有实际通过的验收步骤");
        }
        Ok(passed)
    })();
    // 结算收尾走回合状态机（issue #239）：仅当前回合可结算，
    // 已被取消/取代时不写状态，验收结果按未通过上报。
    let settled = core.settle_turn(&key, &run_id, |core| {
        if matches!(result, Ok(true)) {
            core.state(&key, "READY_FOR_REVIEW", "验收通过")
        } else {
            core.state_with_code(&key, "NEEDS_YOU", "验收失败", "verify-failed")
        }
    })?;
    if !settled {
        return result.map(|_| false);
    }
    result
}

fn step_command(
    task: &Task,
    config: &workspace::Config,
    step: &workspace::Step,
    artifacts: &Path,
) -> Result<Command> {
    let cwd = match step.cwd.as_deref() {
        None | Some(".") => task.path.clone(),
        Some(relative) => workspace::safe_path(&task.path, relative)?,
    };
    ensure!(cwd.is_dir(), "验收目录不存在：{}", cwd.display());
    // Verify script: Build tier (toolchain homes, no
    // credential/session handles, issue #274).
    let mut command = workspace::job_with_tier(&cwd, "shell", workspace::ChildEnvTier::Build)?;
    let script = if cfg!(windows) {
        step.run
            .replace("${VELA_ARTIFACTS_DIR}", "%VELA_ARTIFACTS_DIR%")
    } else {
        step.run.clone()
    };
    command
        .envs(config.environment(task))
        .env("VELA_ARTIFACTS_DIR", artifacts)
        .arg(script);
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> Command {
        #[cfg(windows)]
        {
            let mut command = Command::new("cmd");
            command.args(["/C", script]);
            command
        }
        #[cfg(not(windows))]
        {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            command
        }
    }

    #[test]
    fn descendant_holding_pipe_does_not_hang_run() {
        // The shell exits at once, but a background descendant keeps the
        // stdout pipe open for several seconds. Joining the reader thread
        // (the old behavior) would block until the descendant exits.
        #[cfg(windows)]
        let script = "echo hello & start /b ping -n 6 127.0.0.1";
        #[cfg(not(windows))]
        let script = "echo hello; sleep 5 &";
        let directory = tempfile::tempdir().unwrap();
        let (_work, cancelled, _ack) = cancel_channel();
        let started = Instant::now();
        let (status, log, code) = run_bounded(
            &mut shell(script),
            Duration::from_secs(30),
            &cancelled,
            directory.path(),
            Duration::from_millis(300),
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(status, "passed");
        assert_eq!(code, Some(0));
        assert!(log.contains("hello"), "log: {log}");
        assert!(log.contains("日志已截断"), "log: {log}");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "run took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn normal_run_collects_output_without_truncation_note() {
        let directory = tempfile::tempdir().unwrap();
        let (_work, cancelled, _ack) = cancel_channel();
        let (status, log, code) = run_bounded(
            &mut shell("echo hello"),
            Duration::from_secs(30),
            &cancelled,
            directory.path(),
            Duration::from_millis(300),
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(status, "passed");
        assert_eq!(code, Some(0));
        assert!(log.contains("hello"), "log: {log}");
        assert!(!log.contains("日志已截断"), "log: {log}");
        let raw = fs::read_to_string(directory.path().join("stdout.log")).unwrap();
        assert!(raw.contains("hello"), "raw: {raw}");
    }

    #[test]
    fn drain_available_caps_each_call_under_continuous_output() {
        // A reader that never blocks and never ends: the channel refills as
        // fast as it is drained, so an uncapped drain would never return
        // and the caller's deadline checks would never run.
        struct Flood(Arc<std::sync::atomic::AtomicUsize>);
        impl Read for Flood {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                buffer.fill(b'x');
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(buffer.len())
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let raw_path = directory.path().join("stdout.log");
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut collector =
            PipeCollector::spawn(Flood(reads.clone()), File::create(&raw_path).unwrap());
        // Wait until the bounded channel is full (64 queued, reader blocked
        // sending the next chunk) before draining.
        let deadline = Instant::now() + Duration::from_secs(5);
        while reads.load(std::sync::atomic::Ordering::SeqCst) <= PIPE_CHANNEL_CAPACITY {
            assert!(Instant::now() < deadline, "reader never filled channel");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(collector.drain_available(), "cap should be hit");
        assert_eq!(
            fs::metadata(&raw_path).unwrap().len(),
            (MAX_DRAIN_CHUNKS * 8192) as u64
        );
        assert!(collector.tail.len() <= 48_000);
        collector.detach();
    }

    #[test]
    fn raw_log_is_capped_but_tail_keeps_updating() {
        // Issue #167: the tail was bounded but the raw log file grew
        // without limit. Past the cap the file must stop growing while
        // draining continues and the tail still reflects the latest
        // output. A small cap keeps the test fast; production uses
        // MAX_RAW_LOG_BYTES.
        let directory = tempfile::tempdir().unwrap();
        let raw_path = directory.path().join("stdout.log");
        let mut input = vec![b'a'; 50_000];
        input.extend(vec![b'b'; 50_000]);
        let mut collector = PipeCollector::spawn(
            std::io::Cursor::new(input),
            File::create(&raw_path).unwrap(),
        );
        collector.raw_cap = 10_000;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !collector.closed {
            collector.drain_available();
            assert!(Instant::now() < deadline, "collector never closed");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(fs::metadata(&raw_path).unwrap().len(), 10_000);
        assert!(collector.raw_truncated);
        assert!(collector.error.is_none(), "{:?}", collector.error);
        let tail = collector.text();
        assert!(tail.len() <= 48_000);
        assert!(tail.ends_with('b'), "tail lost latest output");
        collector.detach();
    }

    #[test]
    fn descendant_flooding_pipe_still_settles_after_grace() {
        // The shell exits at once, but a background descendant keeps writing
        // to stdout. Draining must stay capped per round so the grace
        // deadline is reached and the run settles with a truncation note
        // instead of spinning in the drain loop.
        #[cfg(windows)]
        let script =
            "echo hello & start /b cmd /c for /L %i in (1,1,2000000) do @echo floodfloodflood";
        #[cfg(not(windows))]
        let script =
            "echo hello; sh -c 'i=0; while [ $i -lt 2000000 ]; do echo floodfloodflood; i=$((i+1)); done' &";
        let directory = tempfile::tempdir().unwrap();
        let (_work, cancelled, _ack) = cancel_channel();
        let started = Instant::now();
        let (status, log, code) = run_bounded(
            &mut shell(script),
            Duration::from_secs(30),
            &cancelled,
            directory.path(),
            Duration::from_millis(300),
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(status, "passed");
        assert_eq!(code, Some(0));
        // The flood pushes "hello" out of the retained tail; the raw log
        // still starts with it.
        let raw = fs::read(directory.path().join("stdout.log")).unwrap();
        assert!(raw.starts_with(b"hello"), "raw log lost initial output");
        assert!(log.contains("日志已截断"), "log: {log}");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "run took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn terminate_wait_covers_supervisor_cleanup_deadline() {
        // Issue #433: the verify terminate grace must outlast the Linux
        // supervisor's descendant-cleanup deadline, with margin, or the
        // force kill orphans descendants mid-cleanup. Both sides derive
        // from the shared constants in workspace.rs; this locks the
        // relationship if either value is ever retuned.
        assert!(
            TERMINATE_WAIT >= workspace::SUPERVISOR_CLEANUP_DEADLINE + Duration::from_secs(5),
            "terminate grace {TERMINATE_WAIT:?} must exceed cleanup deadline {:?} plus margin",
            workspace::SUPERVISOR_CLEANUP_DEADLINE
        );
    }

    /// A supervisor stand-in whose SIGTERM cleanup takes longer than the
    /// old 5s grace: it must be allowed to finish (marker written) rather
    /// than being force-killed mid-cleanup (issue #433). Uses the
    /// production `run` so the real `TERMINATE_WAIT` is exercised.
    #[cfg(not(windows))]
    #[test]
    fn slow_supervisor_cleanup_is_not_force_killed() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("cleaned");
        let script = format!(
            "trap 'sleep 6; echo done > {}; exit 0' TERM; \
             while true; do sleep 1; done",
            marker.display()
        );
        let (_work, cancelled, _ack) = cancel_channel();
        let started = Instant::now();
        let (status, _log, _code) = run(
            &mut shell(&script),
            Duration::from_secs(2),
            &cancelled,
            directory.path(),
        )
        .unwrap();
        assert_eq!(status, "timeout");
        assert!(
            marker.exists(),
            "cleanup was force-killed before finishing after {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn timeout_terminates_long_running_process() {
        #[cfg(windows)]
        let script = "ping -n 30 127.0.0.1";
        #[cfg(not(windows))]
        let script = "sleep 30";
        let directory = tempfile::tempdir().unwrap();
        let (_work, cancelled, _ack) = cancel_channel();
        let started = Instant::now();
        let (status, _log, _code) = run_bounded(
            &mut shell(script),
            Duration::from_millis(200),
            &cancelled,
            directory.path(),
            Duration::from_millis(300),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(status, "timeout");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "run took {:?}",
            started.elapsed()
        );
    }
}
