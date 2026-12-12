use crate::Core;
use anyhow::{Context, Result};
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, ChildStdout},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

pub fn engine() -> Result<String> {
    let command = std::env::var("VELA_AGENT_COMMAND").ok();
    let args = std::env::var("VELA_AGENT_ARGS").ok();
    if command.is_some() != args.is_some() {
        anyhow::bail!("VELA_AGENT_COMMAND 与 VELA_AGENT_ARGS 必须同时配置");
    }
    if command.is_some() {
        anyhow::bail!("原生版尚未通过外部适配器审批覆盖自检，禁止启动外部 Agent");
    }
    Ok("mock-acp".into())
}

pub struct Mock {
    stdin: Arc<Mutex<ChildStdin>>,
    child: Child,
    text: String,
    reader: Option<thread::JoinHandle<()>>,
}

impl Mock {
    pub fn spawn(text: String, cwd: &std::path::Path) -> Result<Self> {
        let exe = std::env::var_os("VELA_MOCK_AGENT_EXE")
            .map(std::path::PathBuf::from)
            .unwrap_or(std::env::current_exe()?);
        let mut child = crate::workspace::job(cwd, "run")?
            .args([exe.to_string_lossy().as_ref(), "--mock-agent"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        let stdin = Arc::new(Mutex::new(child.stdin.take().context("Agent stdin")?));
        Ok(Self {
            stdin,
            child,
            text,
            reader: None,
        })
    }
}

fn read(
    core: Arc<Core>,
    task: String,
    stdout: BufReader<ChildStdout>,
    stdin: Arc<Mutex<ChildStdin>>,
) {
    for line in stdout.lines().map_while(Result::ok) {
        let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        if message["type"] == "chunk" {
            let _ = core.event(
                &task,
                "message.delta",
                json!({"role":"agent","chunk":message["text"],"turnId":message["turn"]}),
            );
        } else if message["type"] == "approval" {
            let req = crate::id();
            let reply = stdin.clone();
            let core = core.clone();
            let task = task.clone();
            thread::spawn(move || {
                let decision = core
                    .ask(&task, &req, message["target"].as_str().unwrap_or_default())
                    .unwrap_or_else(|_| "deny".into());
                let _ = reply.lock().map(|mut input| {
                    writeln!(input, "{}", json!({"reqId":req,"decision":decision}))
                });
            });
        } else if message["type"] == "done" {
            let _ = core.state(&task, "READY_FOR_REVIEW", "回复完成");
            core.finish(&task);
        }
    }
}

impl crate::Work for Mock {
    fn begin(&mut self, core: &Arc<Core>, task: &str) {
        let stdout = BufReader::new(self.child.stdout.take().expect("Agent stdout"));
        let output = self.stdin.clone();
        let core = core.clone();
        let task = task.to_owned();
        self.reader = Some(thread::spawn(move || read(core, task, stdout, output)));
        let _ = self
            .stdin
            .lock()
            .map(|mut input| writeln!(input, "{}", json!({"type":"prompt","text":self.text})));
    }
    fn cancel(&mut self) {
        let _ = self
            .stdin
            .lock()
            .map(|mut input| writeln!(input, "{}", json!({"type":"cancel"})));
        thread::sleep(Duration::from_millis(300));
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
    fn join(mut self) {
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

pub fn run_mock_agent() -> Result<()> {
    let mut turn = 0;
    let stdin = std::io::stdin();
    let mut replies = stdin.lock().lines();
    while let Some(Ok(line)) = replies.next() {
        let message: serde_json::Value = serde_json::from_str(&line)?;
        if message["type"] == "cancel" {
            break;
        }
        turn += 1;
        let text = message["text"].as_str().unwrap_or_default();
        let answer = if text.contains("写文件") {
            println!(
                "{}",
                json!({"type":"approval","target":"src/demo.ts","turn":turn})
            );
            let _ = std::io::stdout().flush();
            let decision = replies
                .next()
                .transpose()?
                .map(|line| serde_json::from_str::<serde_json::Value>(&line))
                .transpose()?
                .unwrap_or_default();
            if decision["decision"] == "deny" {
                "已拒绝写入，目标文件未改变。".to_owned()
            } else {
                "已获批准（原生模拟，不会写入文件）。".to_owned()
            }
        } else if text.contains("mvn") || text.contains("测试") {
            "模拟模式未执行构建或测试。请配置受信验收步骤后运行。".to_owned()
        } else {
            format!("已收到：{text}\n\n这是原生模拟回复。配置外部 Agent 前不会调用模型。")
        };
        let chars = answer.chars().collect::<Vec<_>>();
        for chunk in chars.chunks(12) {
            println!(
                "{}",
                json!({"type":"chunk","text":chunk.iter().collect::<String>(),"turn":turn})
            );
            let _ = std::io::stdout().flush();
            thread::sleep(Duration::from_millis(18));
        }
        println!("{}", json!({"type":"done","turn":turn}));
        let _ = std::io::stdout().flush();
    }
    Ok(())
}
