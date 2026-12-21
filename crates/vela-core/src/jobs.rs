use crate::{workspace, Core, Task};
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

fn output_tail(mut pipe: impl Read, mut raw: File) -> Result<String> {
    let mut tail = VecDeque::new();
    let mut buffer = [0u8; 8192];
    loop {
        let count = pipe.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        raw.write_all(&buffer[..count])?;
        tail.extend(&buffer[..count]);
        tail.drain(..tail.len().saturating_sub(48_000));
    }
    Ok(String::from_utf8_lossy(tail.make_contiguous()).replace('\r', ""))
}

pub(crate) fn run(
    command: &mut Command,
    timeout: Duration,
    cancelled: &mpsc::Receiver<()>,
    directory: &Path,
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
    let output = thread::spawn(move || output_tail(stdout, out_file));
    let errors = thread::spawn(move || output_tail(stderr, err_file));
    let (status, code) = loop {
        if let Some(exit) = child.try_wait()? {
            break (
                if exit.success() { "passed" } else { "failed" },
                exit.code(),
            );
        }
        let stopped = cancelled.recv_timeout(Duration::from_millis(30)).is_ok();
        if stopped || started.elapsed() >= timeout {
            workspace::terminate(&mut child)?;
            let exit = child.wait()?;
            break (if stopped { "cancelled" } else { "timeout" }, exit.code());
        }
    };
    let output = output
        .join()
        .map_err(|_| anyhow::anyhow!("验收输出读取线程异常"))??;
    let errors = errors
        .join()
        .map_err(|_| anyhow::anyhow!("验收错误读取线程异常"))??;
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
    Ok((status, log, code))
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
    let mut config = load_config()?;
    let mut steps = config.verify.remove(&tier).context("未配置验收步骤")?;
    ensure!(!steps.is_empty(), "未配置验收步骤");
    let changed = if steps.iter().any(|step| !step.when.is_empty()) {
        workspace::changed_files(&task)?
    } else {
        vec![]
    };
    let hook = |event: &str| {
        config.hooks.get(event).map(|command| workspace::Step {
            name: event.into(),
            run: command.clone(),
            cwd: None,
            timeout_sec: Some(60),
            when: vec![],
            optional: false,
            artifacts: vec![],
        })
    };
    let pre = hook("PreTaskExec");
    let post = hook("PostTaskExec");
    let start = usize::from(pre.is_some());
    let end = start + steps.len();
    if let Some(pre) = pre {
        steps.insert(0, pre);
    }
    steps.extend(post);
    let (cancel, cancelled) = mpsc::channel();
    let (_done, stopped) = mpsc::channel();
    core.start_locked(&key, Box::new(Cancel(cancel, stopped)), run_id.clone())?;
    let result = (|| -> Result<bool> {
        core.state(&key, "VERIFYING", "开始验收")?;
        drop(guard);
        let mut passed = true;
        let mut checked = false;
        for (index, step) in steps.iter().enumerate() {
            if cancelled.try_recv().is_ok() {
                return Ok(false);
            }
            if !passed && index < end {
                continue;
            }
            let relative = format!("evidence/{key}/{run_id}/{index}");
            let directory = workspace::safe_path(&core.home, &relative)?;
            let artifacts = directory.join("artifacts");
            let is_hook = index < start || index >= end;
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
                    let target = format!("hook:{}:{}", step.name, step.run);
                    let reply =
                        core.request_approval(&key, Some(&run_id), &crate::id(), &target)?;
                    let decision = reply.blocking_recv().context("钩子审批已取消")?;
                    ensure!(
                        matches!(decision.as_str(), "allow_once" | "allow_session"),
                        "钩子审批已拒绝"
                    );
                    core.state(&key, "VERIFYING", "钩子审批通过")?;
                }
                let latest = load_config()?;
                ensure!(latest.hooks == config.hooks, "钩子已变更，停止本轮验收");
                ensure!(
                    core.active()?
                        .get(&key)
                        .is_some_and(|entry| entry.turn == run_id),
                    "验收已停止"
                );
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
    let mut active = core.active()?;
    if active.get(&key).is_some_and(|entry| entry.turn == run_id) {
        active.remove(&key);
        if matches!(result, Ok(true)) {
            core.state(&key, "READY_FOR_REVIEW", "验收通过")?;
        } else {
            core.state(&key, "NEEDS_YOU", "验收失败")?;
        }
    } else {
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
    let mut command = workspace::job(&cwd, "shell")?;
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

pub struct Cancel(pub mpsc::Sender<()>, pub mpsc::Receiver<()>);
impl Work for Cancel {
    fn cancel(&mut self) {
        if self.0.send(()).is_ok() {
            let _ = self.1.recv();
        }
    }
    fn join(self) {}
}
