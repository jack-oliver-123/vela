use crate::{workspace, Core};
use anyhow::{ensure, Context, Result};
use base64::Engine as _;
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::windows::process::CommandExt,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};
use vt100::Parser;

pub struct Terminal {
    pid: u32,
    stdin: Mutex<ChildStdin>,
    parser: Arc<Mutex<Parser>>,
    child: Child,
    reader: JoinHandle<()>,
    errors: JoinHandle<()>,
}

impl Terminal {
    pub fn open(core: &Arc<Core>, task: &crate::Task, rows: u16, cols: u16) -> Result<Self> {
        ensure!(
            (2..=500).contains(&rows) && (2..=500).contains(&cols),
            "终端尺寸无效"
        );
        let config = if task.managed {
            core.trusted_config(&task.repo)?
        } else {
            workspace::Config::default()
        };
        let mut command = Command::new(workspace::helper()?);
        command
            .args([
                "terminal",
                &std::process::id().to_string(),
                &task.path.to_string_lossy(),
                &rows.to_string(),
                &cols.to_string(),
            ])
            .current_dir(&task.path)
            .envs(config.environment(task))
            .env("LANG", "C.UTF-8")
            .env("LC_ALL", "C.UTF-8")
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().context("无法启动终端")?;
        let stdin = child.stdin.take().context("终端输入不可用")?;
        let stdout = BufReader::new(child.stdout.take().context("终端输出不可用")?);
        let stderr = child.stderr.take().context("终端错误输出不可用")?;
        let mut stdout = stdout;
        let mut line = String::new();
        stdout.read_line(&mut line)?;
        let info: serde_json::Value = serde_json::from_str(&line).context("终端启动响应无效")?;
        let pid = info["pid"].as_u64().context("终端缺少进程编号")? as u32;
        let parser = Arc::new(Mutex::new(Parser::new(rows, cols, 2000)));
        let output = parser.clone();
        let reader = thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            while let Ok(count) = stdout.read(&mut buffer) {
                if count == 0 {
                    break;
                }
                if let Ok(mut parser) = output.lock() {
                    parser.process(&buffer[..count]);
                }
            }
        });
        let errors = thread::spawn(move || drain(stderr));
        Ok(Self {
            pid,
            stdin: Mutex::new(stdin),
            parser,
            child,
            reader,
            errors,
        })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn write(&self, bytes: &[u8]) -> Result<()> {
        let message = json!({"data":base64::engine::general_purpose::STANDARD.encode(bytes)});
        let mut input = self
            .stdin
            .lock()
            .map_err(|_| anyhow::anyhow!("终端输入锁异常"))?;
        writeln!(input, "{message}")?;
        input.flush()?;
        Ok(())
    }

    pub fn resize(&self, rows: u16, cols: u16) -> Result<()> {
        ensure!(
            (2..=500).contains(&rows) && (2..=500).contains(&cols),
            "终端尺寸无效"
        );
        self.parser
            .lock()
            .map_err(|_| anyhow::anyhow!("终端解析锁异常"))?
            .screen_mut()
            .set_size(rows, cols);
        let message = json!({"resize":true,"rows":rows,"cols":cols});
        let mut input = self
            .stdin
            .lock()
            .map_err(|_| anyhow::anyhow!("终端输入锁异常"))?;
        writeln!(input, "{message}")?;
        input.flush()?;
        Ok(())
    }

    pub fn snapshot(&self) -> Result<String> {
        Ok(self
            .parser
            .lock()
            .map_err(|_| anyhow::anyhow!("终端解析锁异常"))?
            .screen()
            .contents())
    }

    pub fn frame(&self) -> Result<Option<crate::TerminalFrame>> {
        let parser = self
            .parser
            .lock()
            .map_err(|_| anyhow::anyhow!("终端解析锁异常"))?;
        Ok(crate::TerminalFrame::from_screen(parser.screen()))
    }

    pub fn size(&self) -> Result<(u16, u16)> {
        let parser = self
            .parser
            .lock()
            .map_err(|_| anyhow::anyhow!("终端解析锁异常"))?;
        Ok((parser.screen().size().0, parser.screen().size().1))
    }

    pub fn close(mut self) {
        let _ = self.stdin.get_mut().map(|input| input.write_all(b"\x03"));
        let _ = self.child.kill();
        let _ = self.child.wait();
        drop(self.stdin);
        let _ = self.reader.join();
        let _ = self.errors.join();
    }
}

fn drain(mut pipe: impl Read) {
    let mut buffer = [0u8; 8192];
    while pipe.read(&mut buffer).is_ok_and(|count| count > 0) {}
}

pub fn process_alive(pid: u32) -> bool {
    let output = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .creation_flags(0x08000000)
        .output();
    output
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\"")))
}
