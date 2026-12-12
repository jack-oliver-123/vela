use crate::Core;
use anyhow::{Context, Result};
use serde_json::json;
use std::{
    process::{Child, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

pub trait Work: Send {
    fn begin(&mut self, _core: &Arc<Core>, _task: &str) {}
    fn cancel(&mut self);
    fn join(self);
}

fn output_tail(child: &mut Child) -> String {
    use std::io::Read;
    let mut bytes = Vec::new();
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_end(&mut bytes);
    }
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_end(&mut bytes);
    }
    let text = String::from_utf8_lossy(&bytes).replace('\r', "");
    text.chars()
        .rev()
        .take(12_000)
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

pub fn verify(core: Arc<Core>, key: String, tier: String) -> Result<()> {
    let task = core.task(&key)?;
    let config = core.trusted_config(&task.repo)?;
    let steps = config
        .verify
        .get(&tier)
        .context("未配置验收步骤")?
        .iter()
        .enumerate()
        .map(|(index, step)| {
            (
                index,
                step.name.clone(),
                step.run.clone(),
                step.cwd.clone(),
                step.timeout_sec.unwrap_or(120),
            )
        })
        .collect::<Vec<_>>();
    if steps.is_empty() {
        anyhow::bail!("未配置验收步骤");
    }
    let (cancel, cancelled) = std::sync::mpsc::channel::<()>();
    core.start(&key, Box::new(Cancel(cancel)))?;
    core.state(&key, "VERIFYING", "开始验收")?;
    let run_id = crate::id();
    for (index, name, command, cwd, timeout) in steps {
        let _ = cwd;
        core.event(&key,"verify.result",json!({"tier":tier,"stepName":name,"status":"running","durationMs":0,"logTail":"","artifactPaths":[],"runId":run_id,"stepIndex":index}))?;
        let mut child = crate::workspace::job(&task.path, "shell")?
            .arg(&command)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            if cancelled.try_recv().is_ok() {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            if started.elapsed() > Duration::from_secs(timeout) {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            thread::sleep(Duration::from_millis(50));
        };
        let log = output_tail(&mut child);
        let passed = status.as_ref().is_some_and(|status| status.success());
        core.event(&key,"verify.result",json!({"tier":tier,"stepName":name,"status":if passed{"passed"}else{"failed"},"durationMs":started.elapsed().as_millis() as u64,"logTail":if passed{log}else{format!("{log}\n验收失败或超时")},"artifactPaths":[],"runId":run_id,"stepIndex":index}))?;
        if !passed {
            core.state(&key, "NEEDS_YOU", "验收失败")?;
            core.finish(&key);
            return Ok(());
        }
    }
    core.state(&key, "READY_FOR_REVIEW", "验收通过")?;
    core.finish(&key);
    Ok(())
}

pub struct Cancel(pub std::sync::mpsc::Sender<()>);
impl Work for Cancel {
    fn cancel(&mut self) {
        let _ = self.0.send(());
    }
    fn join(self) {}
}
