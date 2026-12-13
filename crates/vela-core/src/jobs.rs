use crate::{workspace, Core, Task};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::{
    collections::VecDeque,
    io::Read,
    process::{Command, Stdio},
    sync::{mpsc, Arc},
    thread,
    time::{Duration, Instant},
};

pub trait Work: Send {
    fn begin(&mut self, _core: &Arc<Core>, _task: &str, _turn: &str) -> Result<()> {
        Ok(())
    }
    fn accepts_follow_up(&self) -> bool {
        false
    }
    fn follow_up(&mut self, _turn: &str, _text: &str) -> Result<()> {
        anyhow::bail!("当前执行不支持排队")
    }
    fn steer(&mut self, _request: &str, _text: &str) -> Result<()> {
        anyhow::bail!("当前引擎不支持当前轮插话")
    }
    fn cancel(&mut self);
    fn join(self);
}

fn output_tail(mut pipe: impl Read) -> Result<String> {
    let mut tail = VecDeque::new();
    let mut buffer = [0u8; 8192];
    loop {
        let count = pipe.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        tail.extend(&buffer[..count]);
        tail.drain(..tail.len().saturating_sub(48_000));
    }
    Ok(String::from_utf8_lossy(tail.make_contiguous()).replace('\r', ""))
}

fn run(
    command: &mut Command,
    timeout: Duration,
    cancelled: &mpsc::Receiver<()>,
) -> Result<(&'static str, String)> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let started = Instant::now();
    let stdout = child.stdout.take().context("缺少验收标准输出")?;
    let stderr = child.stderr.take().context("缺少验收错误输出")?;
    let output = thread::spawn(move || output_tail(stdout));
    let errors = thread::spawn(move || output_tail(stderr));
    let status = loop {
        if let Some(exit) = child.try_wait()? {
            break if exit.success() { "passed" } else { "failed" };
        }
        let stopped = cancelled.recv_timeout(Duration::from_millis(30)).is_ok();
        if stopped || started.elapsed() >= timeout {
            child.kill()?;
            child.wait()?;
            break if stopped { "cancelled" } else { "timeout" };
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
    Ok((status, log))
}

pub fn verify(core: Arc<Core>, key: String, tier: String) -> Result<()> {
    let guard = core.workspace_lock()?;
    let task = core.task(&key)?;
    ensure!(task.slot.is_some(), "请先唤醒任务");
    if task.managed {
        core.check_worktree(&task)?;
    }
    let config = core.trusted_config(&task.repo)?;
    let steps = config.verify.get(&tier).context("未配置验收步骤")?;
    ensure!(!steps.is_empty(), "未配置验收步骤");
    let (cancel, cancelled) = mpsc::channel();
    let (_done, stopped) = mpsc::channel();
    let run_id = crate::id();
    core.start_locked(&key, Box::new(Cancel(cancel, stopped)), run_id.clone())?;
    let result =
        (|| -> Result<bool> {
            core.state(&key, "VERIFYING", "开始验收")?;
            drop(guard);
            for (index, step) in steps.iter().enumerate() {
                if cancelled.try_recv().is_ok() {
                    return Ok(false);
                }
                let report =
                    |status: &str, duration: u128, log: &str| {
                        core.event(&key, "verify.result", json!({
                "tier":tier,"stepName":step.name,"status":status,"durationMs":duration,
                "logTail":log,"artifactPaths":[],"runId":run_id,"stepIndex":index
            }))
                    };
                report("running", 0, "")?;
                let started = Instant::now();
                let result = step_command(&task, &config, step).and_then(|mut command| {
                    run(
                        &mut command,
                        Duration::from_secs(step.timeout_sec.unwrap_or(120)),
                        &cancelled,
                    )
                });
                let duration = started.elapsed().as_millis();
                match result {
                    Ok((status, log)) => {
                        report(status, duration, &log)?;
                        if status != "passed" {
                            return Ok(false);
                        }
                    }
                    Err(error) => {
                        report("failed", duration, &error.to_string())?;
                        return Err(error);
                    }
                }
            }
            Ok(true)
        })();
    let mut active = core.active()?;
    if active.get(&key).is_some_and(|entry| entry.turn == run_id) {
        active.remove(&key);
        if matches!(result, Ok(true)) {
            core.state(&key, "READY_FOR_REVIEW", "验收通过")?;
        } else {
            core.state(&key, "NEEDS_YOU", "验收失败")?;
        }
    }
    result.map(|_| ())
}

fn step_command(
    task: &Task,
    config: &workspace::Config,
    step: &workspace::Step,
) -> Result<Command> {
    let cwd = match step.cwd.as_deref() {
        None | Some(".") => task.path.clone(),
        Some(relative) => workspace::safe_path(&task.path, relative)?,
    };
    ensure!(cwd.is_dir(), "验收目录不存在：{}", cwd.display());
    let mut command = workspace::job(&cwd, "shell")?;
    command.envs(config.environment(task)).arg(&step.run);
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
