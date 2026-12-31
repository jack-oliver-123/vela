use super::{Message, ModelConfig, TurnBudget};
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Stdio},
    sync::{mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Control {
    child: Mutex<Option<Child>>,
    cancelled: std::sync::atomic::AtomicBool,
}

pub(super) struct Reply {
    pub text: String,
    pub tool: Option<(String, Value)>,
    pub usage: TurnBudget,
}

impl Control {
    pub fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Release);
        self.terminate();
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::Acquire)
    }

    fn terminate(&self) {
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = crate::workspace::terminate(&mut child);
            let _ = child.wait();
        }
    }

    pub fn generate(
        &self,
        config: &ModelConfig,
        cwd: &Path,
        messages: &[Message],
        chunk: impl FnMut(&str) -> Result<()>,
    ) -> Result<Reply> {
        self.generate_with_timeout(
            config,
            cwd,
            messages,
            chunk,
            || Ok(()),
            Duration::from_secs(120),
        )
    }

    pub fn generate_with_timeout(
        &self,
        config: &ModelConfig,
        cwd: &Path,
        messages: &[Message],
        mut chunk: impl FnMut(&str) -> Result<()>,
        mut tick: impl FnMut() -> Result<()>,
        timeout: Duration,
    ) -> Result<Reply> {
        let input = serde_json::to_vec(messages)?;
        ensure!(
            input.len() <= super::REQUEST_HARD_LIMIT,
            "上下文超过 1 MiB，请先执行 /compact"
        );
        let mut slot = self.child.lock().unwrap();
        ensure!(
            !self.cancelled.load(std::sync::atomic::Ordering::Acquire),
            "模型已取消"
        );
        let mut command = crate::workspace::job_exec(cwd, &config.command, &config.args)?;
        // Test fixture only: the capture path is read by the fixture model
        // process, and job() no longer inherits it from the parent env.
        #[cfg(any(debug_assertions, test, feature = "test-fixture"))]
        if let Some(capture) = std::env::var_os("VELA_KERNEL_FIXTURE_CAPTURE") {
            command.env("VELA_KERNEL_FIXTURE_CAPTURE", capture);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("无法启动模型命令")?;
        let mut stdin = child.stdin.take().context("模型输入管道不可用")?;
        let stdout = child.stdout.take().context("模型输出管道不可用")?;
        *slot = Some(child);
        drop(slot);
        let deadline = Instant::now() + timeout;
        thread::scope(|scope| {
            let writer = scope.spawn(move || -> std::io::Result<()> {
                stdin.write_all(&input)?;
                stdin.write_all(b"\n")
            });
            let (sender, receiver) = mpsc::sync_channel(16);
            scope.spawn(move || {
                for line in BufReader::new(stdout.take(2_097_153)).lines() {
                    if sender.send(line).is_err() {
                        break;
                    }
                }
            });
            let result = (|| {
                let mut text = String::new();
                let mut tool = None;
                let mut usage = None;
                let mut bytes = 0;
                let mut next_flush = Instant::now() + super::CHUNK_FLUSH_INTERVAL;
                loop {
                    let now = Instant::now();
                    ensure!(now < deadline, "模型响应超时");
                    ensure!(!self.cancelled(), "模型已取消");
                    if now >= next_flush {
                        tick()?;
                        next_flush = now + super::CHUNK_FLUSH_INTERVAL;
                    }
                    let wait = deadline
                        .min(next_flush)
                        .saturating_duration_since(Instant::now());
                    let line = match receiver.recv_timeout(wait) {
                        Ok(line) => line?,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    };
                    bytes += line.len() + 1;
                    ensure!(bytes <= 2_097_152, "模型输出超过 2 MiB");
                    ensure!(usage.is_none(), "模型结束后仍返回数据");
                    let event: Value =
                        serde_json::from_str(&line).context("模型 JSONL 格式无效")?;
                    match event["type"].as_str() {
                        Some("chunk") => {
                            let value = event["text"].as_str().context("模型缺少文本")?;
                            chunk(value)?;
                            text.push_str(value);
                        }
                        Some("tool_call") => {
                            ensure!(tool.is_none(), "模型重复返回工具请求");
                            tool = Some((
                                event["name"].as_str().context("缺少工具名")?.to_owned(),
                                event["arguments"].clone(),
                            ));
                        }
                        Some("done") => {
                            let counts = &event["usage"];
                            usage = Some(parse_usage(counts)?);
                        }
                        _ => bail!("模型返回了不支持的事件"),
                    }
                }
                loop {
                    let status = self
                        .child
                        .lock()
                        .unwrap()
                        .as_mut()
                        .context("模型已取消")?
                        .try_wait()?;
                    if let Some(status) = status {
                        ensure!(status.success(), "模型命令退出失败：{status}");
                        break;
                    }
                    ensure!(Instant::now() < deadline, "模型退出超时");
                    thread::sleep(Duration::from_millis(10));
                }
                ensure!(!text.is_empty() || tool.is_some(), "模型返回为空");
                Ok(Reply {
                    text,
                    tool,
                    usage: usage.context("模型未正常结束")?,
                })
            })();
            drop(receiver);
            self.terminate();
            let reply = result?;
            writer
                .join()
                .map_err(|_| anyhow::anyhow!("写入模型消息失败"))??;
            Ok(reply)
        })
    }
}

pub(super) fn parse_usage(counts: &Value) -> Result<TurnBudget> {
    let input = counts["input_tokens"].as_u64().context("缺少输入用量")?;
    let output = counts["output_tokens"].as_u64().context("缺少输出用量")?;
    let cached = match counts.get("cached_input_tokens") {
        Some(count) => count.as_u64().context("缓存用量无效")?,
        None => counts
            .get("cache_read_input_tokens")
            .map(|count| count.as_u64().context("缓存用量无效"))
            .transpose()?
            .unwrap_or_default(),
    };
    let cache_creation = counts
        .get("cache_creation_input_tokens")
        .map(|count| count.as_u64().context("缓存写入用量无效"))
        .transpose()?;
    ensure!(
        cached <= input
            && input <= i64::MAX as u64
            && output <= i64::MAX as u64
            && cache_creation.is_none_or(|value| value <= i64::MAX as u64),
        "模型用量无效"
    );
    Ok(TurnBudget {
        input,
        cached,
        output,
        measured: true,
        cache_creation,
        ..Default::default()
    })
}
