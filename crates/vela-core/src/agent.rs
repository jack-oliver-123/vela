use crate::Core;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, ChildStdout},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::Duration,
};

pub fn engine() -> Result<String> {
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
            .unwrap_or(if cfg!(test) {
                crate::workspace::desktop()?
            } else {
                std::env::current_exe()?
            });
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

fn send(stdin: &Mutex<ChildStdin>, message: Value) -> Result<()> {
    let mut input = stdin
        .lock()
        .map_err(|_| anyhow::anyhow!("Agent stdin 异常"))?;
    writeln!(input, "{message}")?;
    Ok(())
}

fn read(
    core: &Arc<Core>,
    task: &str,
    turn: &mut String,
    stdout: BufReader<ChildStdout>,
    stdin: Arc<Mutex<ChildStdin>>,
) -> Result<()> {
    for line in stdout.lines() {
        let message: Value = serde_json::from_str(&line?)?;
        ensure!(message["turn"] == turn.as_str(), "模拟引擎轮次不符");
        if message["type"] == "approval" {
            let req = crate::id();
            let target = message["target"].as_str().context("审批缺少目标")?;
            let answer = core.request_approval(task, Some(turn), &req, target, true)?;
            let reply = stdin.clone();
            let core = core.clone();
            let task = task.to_owned();
            let turn = turn.clone();
            thread::spawn(move || {
                let Ok(decision) = answer.blocking_recv() else {
                    return;
                };
                if let Err(error) = send(&reply, json!({"reqId":req,"decision":decision})) {
                    if let Err(stop) =
                        core.interrupt(&task, Some(&turn), &format!("审批回传失败：{error}"))
                    {
                        eprintln!("{error}：{stop}");
                    }
                }
            });
        } else if message["type"] == "done" {
            let Some(next) = core.complete(task, turn)? else {
                return Ok(());
            };
            *turn = next;
        } else {
            core.agent_update(task, turn, &message)?;
        }
    }
    bail!("引擎未发送结束事件就退出了")
}

impl crate::Work for Mock {
    fn begin(&mut self, core: &Arc<Core>, task: &str, turn: &str) -> Result<()> {
        let stdout = BufReader::new(self.child.stdout.take().context("Agent stdout")?);
        let mut turn = turn.to_owned();
        let output = self.stdin.clone();
        let core = core.clone();
        let task = task.to_owned();
        send(
            &self.stdin,
            json!({"type":"prompt","turn":turn,"text":self.text}),
        )?;
        self.reader = Some(thread::spawn(move || {
            if let Err(error) = read(&core, &task, &mut turn, stdout, output) {
                if let Err(stop) = core.interrupt(&task, Some(&turn), &format!("引擎中断：{error}"))
                {
                    eprintln!("{error}：{stop}");
                }
            }
        }));
        Ok(())
    }
    fn accepts_follow_up(&self) -> bool {
        true
    }
    fn follow_up(&mut self, turn: &str, text: &str) -> Result<crate::FollowUpDelivery> {
        // The mock process is already running and this write is the actual
        // transmission, so delivery is confirmed synchronously.
        send(
            &self.stdin,
            json!({"type":"prompt","turn":turn,"text":text}),
        )?;
        Ok(crate::FollowUpDelivery::Confirmed)
    }
    fn accepts_steer(&self) -> bool {
        true
    }
    fn steer(&mut self, request: &str, text: &str) -> Result<()> {
        send(
            &self.stdin,
            json!({"type":"steer","steerId":request,"text":text}),
        )
    }
    fn cancel(&mut self) {
        let _ = self
            .stdin
            .lock()
            .map(|mut input| writeln!(input, "{}", json!({"type":"cancel"})));
        let _ = crate::workspace::terminate(&mut self.child);
        let _ = self.child.wait();
    }
    fn join(mut self) {
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn accept_steer(message: &Value, turn: &Value, output: &mut VecDeque<char>) -> Result<()> {
    let text = message["text"].as_str().context("缺少插话内容")?;
    output.extend(format!("\n\n收到插话：{text}").chars());
    println!(
        "{}",
        json!({"type":"steered", "steerId":message["steerId"], "turn":turn})
    );
    std::io::stdout().flush()?;
    Ok(())
}

pub fn run_mock_agent() -> Result<()> {
    let (sender, messages) = mpsc::channel::<Value>();
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(message) =
                line.and_then(|line| serde_json::from_str(&line).map_err(std::io::Error::other))
            else {
                break;
            };
            if sender.send(message).is_err() {
                break;
            }
        }
    });
    while let Ok(message) = messages.recv() {
        if message["type"] == "cancel" {
            break;
        }
        if message["type"] != "prompt" {
            continue;
        }
        let turn = &message["turn"];
        let mut steered = VecDeque::new();
        let text = message["text"].as_str().unwrap_or_default();
        let answer = if text.contains("写文件") {
            println!(
                "{}",
                json!({"type":"approval","target":"src/demo.ts","turn":turn})
            );
            std::io::stdout().flush()?;
            let decision = loop {
                match messages.recv()? {
                    value if value["type"] == "cancel" => return Ok(()),
                    value if value["type"] == "steer" => {
                        accept_steer(&value, turn, &mut steered)?;
                    }
                    value => break value,
                }
            };
            if !matches!(
                decision["decision"].as_str(),
                Some("allow_once" | "allow_session")
            ) {
                "已拒绝写入，目标文件未改变。".to_owned()
            } else {
                "已获批准（原生模拟，不会写入文件）。".to_owned()
            }
        } else if text.contains("mvn") || text.contains("测试") {
            "模拟模式未执行构建或测试。请配置受信验收步骤后运行。".to_owned()
        } else {
            format!("已收到：{text}\n\n这是原生模拟回复。配置外部 Agent 前不会调用模型。")
        };
        let mut chars: VecDeque<_> = answer.chars().chain(steered).collect();
        while !chars.is_empty() {
            let chunk: String = chars.drain(..chars.len().min(12)).collect();
            println!("{}", json!({"type":"chunk","text":chunk,"turn":turn}));
            std::io::stdout().flush()?;
            match messages.recv_timeout(Duration::from_millis(18)) {
                Ok(value) if value["type"] == "steer" => accept_steer(&value, turn, &mut chars)?,
                Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        println!("{}", json!({"type":"done","turn":turn}));
        std::io::stdout().flush()?;
    }
    Ok(())
}
