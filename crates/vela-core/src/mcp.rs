use crate::{stdio_rpc, workspace, McpServer};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    io::{BufRead, Read, Write},
    path::Path,
    process::{Child, ChildStdin, Stdio},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

pub const PROTOCOL: &str = "2026-07-28";

pub const SERENA_TOOLS: &[&str] = &[
    "search_for_pattern",
    "get_symbols_overview",
    "find_symbol",
    "find_referencing_symbols",
    "find_implementations",
    "find_declaration",
    "get_diagnostics_for_file",
];

pub(super) fn validate(
    server: &McpServer,
    cwd: &Path,
    tool: &str,
    arguments: &Value,
) -> Result<()> {
    ensure!(
        !tool.is_empty() && arguments.is_object(),
        "MCP 需要工具名和 JSON 对象参数"
    );
    if server.preset == "serena" {
        ensure!(SERENA_TOOLS.contains(&tool), "Serena 只开放只读检索工具");
        if let Some(path) = arguments.get("relative_path") {
            let path = path.as_str().context("Serena 路径必须为字符串")?;
            if !matches!(path, "" | ".") {
                crate::kernel::safe_read_path(cwd, path)?;
            }
        }
    }
    Ok(())
}

pub struct Probe {
    pub protocol: String,
    pub tools: usize,
    pub server: String,
}

pub(super) struct Process {
    pub(super) child: Arc<Mutex<Child>>,
    stdin: Arc<Mutex<ChildStdin>>,
    messages: Option<stdio_rpc::MessageReceiver>,
    readers: Vec<thread::JoinHandle<()>>,
    _runtime: Option<tempfile::TempDir>,
}

impl Process {
    pub(super) fn spawn(server: &McpServer, cwd: &Path, home: &Path) -> Result<Self> {
        let mut command = workspace::job_exec(cwd, &server.command, &server.args)?;
        let runtime = if matches!(server.preset.as_str(), "serena" | "playwright") {
            let runtime = tempfile::Builder::new()
                .prefix("mcp-run-")
                .tempdir_in(home)?;
            let dir = runtime.path();
            command.env("TEMP", dir).env("TMP", dir);
            if server.preset == "serena" {
                let config = json!({
                    "projects":[],
                    "project_serena_folder_location":dir.join("project"),
                    "trusted_project_path_patterns":[],
                    "ignored_paths":[".env*", ".git", ".ssh", ".aws", ".codex", ".kube", ".gnupg", ".docker", ".azure", ".claude", ".npmrc", ".netrc", ".git-credentials", ".pypirc", ".pgpass", ".vela.local.yaml", ".vela.yaml", ".vela.yml", ".vela", "*.key", "*.pem", "*.pfx", "*.p12", "*.keystore", "auth.json", "credential*", "credentials*", "id_rsa*", "id_ed25519*", "id_ecdsa*", "id_dsa*", "node_modules", "target"]
                });
                std::fs::write(
                    dir.join("serena_config.yml"),
                    serde_yaml::to_string(&config)?,
                )?;
                command
                    .env("SERENA_HOME", dir)
                    .env("UV_TOOL_DIR", home.join("uv-tools"))
                    .env("UV_PYTHON_DOWNLOADS", "never")
                    .env("UV_NO_PROGRESS", "1");
                // job() cleared the inherited environment, so a configured
                // cache location must be passed explicitly or replaced
                // with the Vela-local default.
                match std::env::var_os("UV_CACHE_DIR") {
                    Some(cache) => {
                        command.env("UV_CACHE_DIR", cache);
                    }
                    None => {
                        command.env("UV_CACHE_DIR", home.join("uv-cache"));
                    }
                }
            } else {
                match std::env::var_os("PLAYWRIGHT_BROWSERS_PATH") {
                    Some(browsers) => {
                        command.env("PLAYWRIGHT_BROWSERS_PATH", browsers);
                    }
                    None => {
                        if let Some(cache) = std::env::var_os("LOCALAPPDATA") {
                            command.env(
                                "PLAYWRIGHT_BROWSERS_PATH",
                                Path::new(&cache).join("ms-playwright"),
                            );
                        }
                    }
                }
                command
                    .env("LOCALAPPDATA", dir)
                    .env("PLAYWRIGHT_MCP_OUTPUT_DIR", dir.join("output"));
            }
            Some(runtime)
        } else {
            None
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("无法启动 MCP 服务器")?;
        let stdin = Arc::new(Mutex::new(child.stdin.take().context("MCP stdin 不可用")?));
        let stdout = std::io::BufReader::new(child.stdout.take().context("MCP stdout 不可用")?);
        let stderr = child.stderr.take().context("MCP stderr 不可用")?;
        // Bounded line size + bounded queue: a runaway server blocks on
        // its stdout pipe or is disconnected with an explicit error
        // instead of exhausting memory (see stdio_rpc).
        let (messages, reader) = stdio_rpc::spawn_reader(stdout, "MCP 服务器");
        let errors = thread::spawn(move || drain(stderr));
        Ok(Self {
            child: Arc::new(Mutex::new(child)),
            stdin,
            messages: Some(messages),
            readers: vec![reader, errors],
            _runtime: runtime,
        })
    }

    fn send(&self, value: Value) -> Result<()> {
        let mut input = self
            .stdin
            .lock()
            .map_err(|_| anyhow::anyhow!("MCP stdin 锁异常"))?;
        writeln!(input, "{value}")?;
        input.flush()?;
        Ok(())
    }

    fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> std::result::Result<stdio_rpc::Message, mpsc::RecvTimeoutError> {
        // The receiver is only taken in Drop, after the last request.
        self.messages
            .as_ref()
            .expect("MCP messages receiver taken before drop")
            .recv_timeout(timeout)
    }

    fn request(&mut self, id: u64, method: &str, params: Value) -> Result<Value> {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let deadline =
            Instant::now() + Duration::from_secs(if method == "initialize" { 120 } else { 30 });
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            ensure!(!left.is_zero(), "MCP 响应超时");
            let value = match self.recv_timeout(left) {
                Ok(Ok(value)) => value,
                Ok(Err(error)) => bail!("MCP {method} 期间{error}"),
                Err(mpsc::RecvTimeoutError::Timeout) => bail!("MCP {method} 响应超时"),
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("MCP {method} 期间服务器已退出"),
            };
            if value.get("method").is_none() && value["id"].as_u64() == Some(id) {
                if let Some(error) = value.get("error") {
                    bail!(
                        "MCP 错误：{}",
                        error["message"].as_str().unwrap_or("未知错误")
                    );
                }
                return value.get("result").cloned().context("MCP 响应缺少 result");
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Bounded wait, then force-kill: a server ignoring SIGTERM must
        // not hang teardown (and with it the task's `entry.mcp`
        // bookkeeping) forever.
        if let Ok(mut child) = self.child.lock() {
            crate::workspace::terminate_and_wait(&mut child, Duration::from_secs(5));
        }
        // Drop the receiver before joining so a reader blocked sending
        // into the full bounded queue fails its send and exits; then
        // join with a grace period and detach any reader a descendant
        // holding the pipe keeps from EOF (issue #166).
        self.messages.take();
        stdio_rpc::join_readers_bounded(
            std::mem::take(&mut self.readers),
            stdio_rpc::READER_JOIN_GRACE,
        );
    }
}

fn drain(mut pipe: impl Read) {
    let mut buffer = [0u8; 4096];
    while pipe.read(&mut buffer).is_ok_and(|count| count > 0) {}
}

fn initialize(process: &mut Process) -> Result<Value> {
    let initialized = process.request(
        1,
        "initialize",
        json!({
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name":"Vela","version":crate::VERSION}
        }),
    )?;
    let protocol = initialized["protocolVersion"].as_str().unwrap_or_default();
    ensure!(
        matches!(
            protocol,
            PROTOCOL | "2025-11-25" | "2025-06-18" | "2025-03-26"
        ),
        "不支持的 MCP 协议版本：{protocol}"
    );
    ensure!(
        initialized["capabilities"]["tools"].is_object(),
        "服务器没有声明 MCP 工具能力"
    );
    process.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
    Ok(initialized)
}

pub(super) fn probe(server: &McpServer, cwd: &Path, home: &Path) -> Result<Probe> {
    let mut process = Process::spawn(server, cwd, home)?;
    let initialized = initialize(&mut process)?;
    let protocol = initialized["protocolVersion"]
        .as_str()
        .context("缺少 MCP 协议版本")?;
    let tools = process.request(2, "tools/list", json!({}))?;
    let tools = tools["tools"]
        .as_array()
        .context("MCP tools/list 缺少 tools")?;
    ensure!(!tools.is_empty(), "MCP 未提供可用工具");
    if server.preset == "serena" {
        ensure!(
            tools
                .iter()
                .any(|tool| tool["name"] == "search_for_pattern"),
            "Serena 未提供检索工具，请使用 tools 接口"
        );
    }
    let server = initialized["serverInfo"]["name"]
        .as_str()
        .unwrap_or("unknown")
        .to_owned();
    Ok(Probe {
        protocol: protocol.into(),
        tools: tools.len(),
        server,
    })
}

pub(crate) fn call(
    mut process: Process,
    protocol: &str,
    tool: &str,
    arguments: Value,
) -> Result<Value> {
    let initialized = initialize(&mut process)?;
    ensure!(
        initialized["protocolVersion"] == protocol,
        "MCP 协议版本不匹配"
    );
    let result = process.request(2, "tools/call", json!({"name":tool,"arguments":arguments}))?;
    if result["isError"] == true {
        let detail = result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_lowercase();
        let reason = [
            "access is denied",
            "eacces",
            "eperm",
            "permission denied",
            "executable doesn't exist",
            "not found",
            "timeout",
            "browser has been closed",
            "failed to launch",
            "invalid arguments",
            "browser closed",
            "browser is not installed",
            "enoent",
        ]
        .into_iter()
        .find(|message| detail.contains(message))
        .unwrap_or("服务器返回错误");
        let operation = [
            "mkdir",
            "spawn",
            "unlink",
            "symlink",
            "open",
            "rename",
            "readlink",
            "rmdir",
            "scandir",
            "ms-playwright",
            "launch",
        ]
        .into_iter()
        .find(|op| detail.contains(op))
        .unwrap_or("tools/call");
        bail!("MCP 工具执行失败：{tool} ({operation} {reason})");
    }
    ensure!(result["content"].is_array(), "MCP 工具结果缺少 content");
    Ok(result)
}

pub fn run_fixture() -> Result<()> {
    let stdin = std::io::stdin();
    let replies = stdin.lock().lines();
    for line in replies {
        let message: Value = serde_json::from_str(&line?)?;
        let id = message["id"].clone();
        match message["method"].as_str() {
            Some("initialize") => println!(
                "{}",
                json!({"jsonrpc":"2.0","id":id,"result":{
                    "protocolVersion":PROTOCOL,
                    "capabilities":{"tools":{}},
                    "serverInfo":{"name":"vela-mcp-fixture","version":"1"}
                }})
            ),
            Some("tools/list") => println!(
                "{}",
                json!({"jsonrpc":"2.0","id":id,"result":{"tools":[
                    {"name":"echo","description":"echo text","inputSchema":{"type":"object"}}
                ]}})
            ),
            Some("tools/call") => {
                let text = message["params"]["arguments"]["text"]
                    .as_str()
                    .unwrap_or_default();
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","id":id,"result":{
                        "content":[{"type":"text","text":format!("echo:{text}")}],
                        "isError":false
                    }})
                );
            }
            Some("notifications/initialized") => {}
            _ => println!(
                "{}",
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"method not found"}})
            ),
        }
        std::io::stdout().flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_detaches_readers_when_a_descendant_holds_the_pipes() {
        // The direct child exits at once, but a background descendant
        // inherits stdout/stderr and holds them open, so the reader
        // threads never see EOF. Drop must detach them after the grace
        // period instead of joining forever and wedging the task
        // (issue #166).
        #[cfg(windows)]
        let mut command = {
            let mut command = std::process::Command::new("cmd");
            command.args(["/c", "start /b ping -n 30 127.0.0.1"]);
            command
        };
        #[cfg(not(windows))]
        let mut command = {
            let mut command = std::process::Command::new("sh");
            command.args(["-c", "sleep 30 &"]);
            command
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = Arc::new(Mutex::new(child.stdin.take().unwrap()));
        let stdout = std::io::BufReader::new(child.stdout.take().unwrap());
        let stderr = child.stderr.take().unwrap();
        let (messages, reader) = stdio_rpc::spawn_reader(stdout, "MCP 服务器");
        let errors = thread::spawn(move || drain(stderr));
        let process = Process {
            child: Arc::new(Mutex::new(child)),
            stdin,
            messages: Some(messages),
            readers: vec![reader, errors],
            _runtime: None,
        };
        let started = Instant::now();
        drop(process);
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "drop hung on descendant-held pipes: {:?}",
            started.elapsed()
        );
    }
}
