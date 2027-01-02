use crate::{stdio_rpc, workspace, McpServer};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    io::{BufRead, Write},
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

/// An inherited directory-valued environment variable, accepted only
/// when it is an absolute path to an existing directory outside the
/// workspace `cwd` (issue #274). `UV_CACHE_DIR` and
/// `PLAYWRIGHT_BROWSERS_PATH` name locations whose contents get
/// executed (uvx tool environments, browser binaries); a relative path
/// would resolve against the workspace, and an in-workspace path lets
/// repository content plant what runs. Anything else returns `None` and
/// the caller substitutes its own default. Comparison uses canonical
/// paths (so symlinks/junctions cannot smuggle the workspace back in),
/// but the original spelling is returned for the child.
fn validated_inherited_dir(name: &str, cwd: &Path) -> Option<std::path::PathBuf> {
    let value = std::path::PathBuf::from(std::env::var_os(name)?);
    if !value.is_absolute() {
        return None;
    }
    let canonical = value.canonicalize().ok()?;
    if !canonical.is_dir() {
        return None;
    }
    let cwd = cwd.canonicalize().ok()?;
    if canonical.starts_with(&cwd) {
        return None;
    }
    Some(value)
}

/// Serena `ignored_paths`：凭据/配置名单由 kernel 的
/// `protected_ignored_patterns` 同源生成（issue #290，含 #123 备份
/// 变体），此处只补与凭据无关的构建目录。全树搜索不带路径时不走
/// `validate` 的 `safe_read_path`，这份名单是唯一防线。
fn serena_ignored_paths() -> Vec<String> {
    let mut paths = crate::kernel::protected_ignored_patterns();
    paths.push("node_modules".into());
    paths.push("target".into());
    paths
}

/// Serena 全局配置的 YAML 文本（写入运行目录的
/// `serena_config.yml`）。抽成独立函数供往返测试解析同一份生产
/// 字节：模式含 `[aA]` 字符类、`*.pem…` 与尾随 `*` 等 YAML 敏感
/// 形态，引用或转义一旦漂移，Serena 读到的名单就与生成名单不
/// 一致（issue #437）。
fn serena_config_yaml(dir: &Path) -> Result<String> {
    let config = json!({
        "projects":[],
        "project_serena_folder_location":dir.join("project"),
        "trusted_project_path_patterns":[],
        "ignored_paths":serena_ignored_paths()
    });
    Ok(serde_yaml::to_string(&config)?)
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
                std::fs::write(dir.join("serena_config.yml"), serena_config_yaml(dir)?)?;
                command
                    .env("SERENA_HOME", dir)
                    .env("UV_TOOL_DIR", home.join("uv-tools"))
                    .env("UV_PYTHON_DOWNLOADS", "never")
                    .env("UV_NO_PROGRESS", "1");
                // job() cleared the inherited environment, so a configured
                // cache location must be passed explicitly or replaced
                // with the Vela-local default. The inherited value is
                // validated first (issue #274): uvx executes tool
                // environments out of this cache, so a relative path or
                // one inside the workspace — where repository content
                // could plant a poisoned cache — falls back to the
                // Vela-local default instead of being trusted as-is.
                match validated_inherited_dir("UV_CACHE_DIR", cwd) {
                    Some(cache) => {
                        command.env("UV_CACHE_DIR", cache);
                    }
                    None => {
                        command.env("UV_CACHE_DIR", home.join("uv-cache"));
                    }
                }
            } else {
                // Same validation as UV_CACHE_DIR (issue #274): this
                // path names browser executables Playwright launches,
                // so a relative or in-workspace inherited value is not
                // trusted; fall back to the standard per-user location.
                match validated_inherited_dir("PLAYWRIGHT_BROWSERS_PATH", cwd) {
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
                // The one restricted child that legitimately needs the
                // desktop session: a headed browser. Hand DISPLAY /
                // WAYLAND_DISPLAY to this preset explicitly instead of
                // whitelisting them for every third-party child
                // (issue #274); SSH_AUTH_SOCK stays withheld.
                for name in ["DISPLAY", "WAYLAND_DISPLAY"] {
                    if let Some(value) = std::env::var_os(name) {
                        command.env(name, value);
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
        let errors = stdio_rpc::spawn_drain(stderr, messages.consumer_gone_signal());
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
            // The direct child may be the Linux supervisor: wait out
            // its descendant cleanup before force-killing (issue #514).
            crate::workspace::terminate_and_wait(
                &mut child,
                crate::workspace::SUPERVISOR_TERMINATE_GRACE,
            );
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
    fn validated_inherited_dir_rejects_relative_and_in_workspace_paths() {
        // Issue #274: inherited UV_CACHE_DIR / PLAYWRIGHT_BROWSERS_PATH
        // values are execution surfaces and must not resolve into the
        // workspace. (Env mutation is process-global; the suite runs
        // single-threaded per AGENTS.md.)
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let inside = workspace.path().join("cache");
        std::fs::create_dir(&inside).unwrap();
        let name = "VELA_TEST_VALIDATED_DIR_274";

        std::env::set_var(name, "relative/cache");
        assert_eq!(validated_inherited_dir(name, workspace.path()), None);
        std::env::set_var(name, &inside);
        assert_eq!(validated_inherited_dir(name, workspace.path()), None);
        std::env::set_var(name, workspace.path());
        assert_eq!(validated_inherited_dir(name, workspace.path()), None);
        std::env::set_var(name, outside.path().join("missing"));
        assert_eq!(validated_inherited_dir(name, workspace.path()), None);
        std::env::set_var(name, outside.path());
        assert_eq!(
            validated_inherited_dir(name, workspace.path()),
            Some(outside.path().to_path_buf())
        );
        std::env::remove_var(name);
        assert_eq!(validated_inherited_dir(name, workspace.path()), None);
    }

    /// 单段 gitignore 风格匹配（`*`、`[ab]` 字符类与 `\#` 转义），
    /// 仅供下面的覆盖断言：模式不含 `/`，按任意层级路径段逐段
    /// 判定。行首未转义的 `#` 按 gitignore 语义是注释、永不匹配，
    /// `\#` 才是字面量 `#`（PR #432 审核 P1）。模式数量随名单
    /// 增长，用动态规划避免多 `*` 模式递归回溯爆炸。
    ///
    /// 证据边界（issue #437）：这个匹配器预设了「无斜杠模式匹配
    /// 任意层级、目录段命中排除子内容」等语义，用它断言覆盖只
    /// 证明模式生成与 kernel 名单一致，不证明真实 Serena/pathspec
    /// 按同样语义解释。真实语义只能由 tests.rs 的 live Serena
    /// 测试（#[ignore]，手动跑）验证；CI 内可守护的是配置 YAML
    /// 往返（见 `serena_config_yaml_round_trips_ignored_paths`）。
    fn glob_segment_matches(pattern: &[char], text: &[char]) -> bool {
        if pattern.first() == Some(&'#') {
            return false;
        }
        enum Token {
            Star,
            Class(Vec<char>),
            Literal(char),
        }
        let mut tokens = Vec::new();
        let mut index = 0;
        while index < pattern.len() {
            match pattern[index] {
                '*' => {
                    tokens.push(Token::Star);
                    index += 1;
                }
                '\\' if index + 1 < pattern.len() => {
                    tokens.push(Token::Literal(pattern[index + 1]));
                    index += 2;
                }
                '[' => match pattern[index..].iter().position(|ch| *ch == ']') {
                    Some(end) if end > 1 => {
                        tokens.push(Token::Class(pattern[index + 1..index + end].to_vec()));
                        index += end + 1;
                    }
                    _ => {
                        tokens.push(Token::Literal('['));
                        index += 1;
                    }
                },
                literal => {
                    tokens.push(Token::Literal(literal));
                    index += 1;
                }
            }
        }
        // dp[token][text]：从该位置起模式与文本后缀是否匹配。
        let mut dp = vec![vec![false; text.len() + 1]; tokens.len() + 1];
        dp[tokens.len()][text.len()] = true;
        for token_index in (0..tokens.len()).rev() {
            for text_index in (0..=text.len()).rev() {
                dp[token_index][text_index] = match &tokens[token_index] {
                    Token::Star => {
                        dp[token_index + 1][text_index]
                            || (text_index < text.len() && dp[token_index][text_index + 1])
                    }
                    Token::Class(chars) => {
                        text_index < text.len()
                            && chars.contains(&text[text_index])
                            && dp[token_index + 1][text_index + 1]
                    }
                    Token::Literal(literal) => {
                        text_index < text.len()
                            && text[text_index] == *literal
                            && dp[token_index + 1][text_index + 1]
                    }
                };
            }
        }
        dp[0][0]
    }

    #[test]
    fn serena_config_yaml_round_trips_ignored_paths() {
        // Issue #437：覆盖断言的自制匹配器预设了 Serena/pathspec
        // 语义，CI 里真正能守护的是写给 Serena 的配置字节本身——
        // 生成 YAML 后解析回来，ignored_paths 必须逐条（顺序与
        // 内容）与生成名单相等，含 [aA] 字符类、*.pem… 与尾随 *
        // 等 YAML 敏感形态的引用/转义往返。真实 Serena 语义仍只
        // 由 live 测试手动验证（tests.rs，#[ignore]）。
        let dir = tempfile::tempdir().unwrap();
        let yaml = serena_config_yaml(dir.path()).unwrap();
        let parsed: serde_yaml::Value = serde_yaml::from_str(&yaml).unwrap();
        let round_tripped: Vec<String> = parsed["ignored_paths"]
            .as_sequence()
            .expect("ignored_paths 必须是序列")
            .iter()
            .map(|pattern| {
                pattern
                    .as_str()
                    .expect("ignored_paths 条目必须是字符串")
                    .to_owned()
            })
            .collect();
        assert_eq!(round_tripped, serena_ignored_paths());
        assert_eq!(
            parsed["projects"].as_sequence().map(|seq| seq.len()),
            Some(0)
        );
        assert_eq!(
            parsed["trusted_project_path_patterns"]
                .as_sequence()
                .map(|seq| seq.len()),
            Some(0)
        );
        let location = dir.path().join("project").to_string_lossy().into_owned();
        assert_eq!(
            parsed["project_serena_folder_location"].as_str(),
            Some(location.as_str())
        );
        // 模式形态守卫：覆盖断言的单段语义与 gitignore 解释都以
        // 「非空、无 /、不以未转义 #（注释）或 !（否定）开头」为
        // 前提；生成口径若漂移出这些形态，先在这里响亮失败，
        // 而不是让 Serena 静默按注释/否定/路径模式解释。
        for pattern in serena_ignored_paths() {
            assert!(!pattern.is_empty(), "空 ignored_paths 模式");
            assert!(!pattern.contains('/'), "{pattern}");
            assert!(
                !pattern.starts_with(['#', '!']),
                "{pattern} 会被 gitignore 解释为注释/否定"
            );
        }
    }

    #[test]
    fn serena_ignored_paths_cover_protected_and_backup_variants() {
        // Issue #290/#291：Serena 全树搜索只靠 ignored_paths，必须与
        // kernel 的 protected/hidden_from_model 覆盖一致，含 #123
        // 备份变体、#291 swap/副本变体与标准凭据名、嵌套层级与
        // 大小写变体。
        let patterns: Vec<Vec<char>> = serena_ignored_paths()
            .iter()
            .map(|pattern| pattern.chars().collect())
            .collect();
        let ignored = |path: &str| {
            path.split('/').any(|segment| {
                let segment: Vec<char> = segment.chars().collect();
                patterns
                    .iter()
                    .any(|pattern| glob_segment_matches(pattern, &segment))
            })
        };
        for path in [
            "auth.json",
            "auth.json.bak",
            "nested/auth.json.1",
            "auth.json~",
            "auth.json:stream",
            "AUTH.JSON.BAK",
            ".npmrc.old",
            ".netrc.bak.txt",
            ".pgpass.bak",
            ".pypirc.txt",
            ".git-credentials.bak",
            "server.pem.bak",
            "a/b/server.PEM.BAK",
            "cert.pfx.bak",
            "release.p12.old",
            "release.keystore.bak",
            "signing.key~",
            ".kube.bak/config",
            ".ssh.bak/id_rsa",
            ".aws.old/credentials",
            ".claude.bak/settings.json",
            ".git.bak/config",
            ".env.bak",
            ".env.production",
            "credentials.json.bak",
            "credentials.yaml",
            "Credentials.JSON.BAK",
            "id_rsa.txt",
            "id_ed25519-old",
            "id_ecdsa2",
            ".vela.yaml.bak",
            ".vela.yml~",
            ".vela.local.yaml.bak",
            "sub/.vela/hooks/run.sh",
            "auth.json ",
            ".npmrc ",
            ".kube /config",
            "server.pem ",
            ".vela.yaml ",
            "auth.json .",
            "auth.json :stream",
            // issue #291 变体：swap 前导点、Emacs、空格副本、
            // 编号备份词、.rej 与日期后缀，与 kernel 同步命中
            ".credentials.json.swp",
            ".auth.json.swp",
            "..vela.yaml.swp",
            "#auth.json#",
            "#.vela.yaml#",
            ".#auth.json",
            "auth.json.bak1",
            "auth.json (1)",
            "id_rsa (1)",
            "credentials (1).json",
            "auth (1).json",
            "copy of credentials.json",
            "Copy of AUTH.JSON",
            "copy of .vela.yaml",
            "auth.json-2024",
            "server.pem-2024",
            "auth.json.rej",
            "server.pem.rej",
            "auth - copy.json",
            "auth copy 2.json",
            // issue #445：中文 Windows 副本命名，kernel 与
            // Serena 同步命中（无扩展名的靠词干/精确名+空格
            // 边界，带扩展名的靠词干副本形态）
            "auth - 副本.json",
            "auth - 副本 (2).json",
            "auth 副本.json",
            "auth 副本 2.json",
            "auth.json - 副本",
            "secrets - 副本.yaml",
            "credentials - 副本.json",
            "id_rsa - 副本",
            "kubeconfig - 副本",
            ".npmrc - 副本",
            ".vela - 副本.yaml",
            "auth (1) 副本.json",
            "auth (1) - 副本.json",
            "secrets (1) 副本.yaml",
            ".vela (1)/hooks/run.sh",
            // PR #432 审核：Emacs 组合形态（`\#` 转义后仍命中）、
            // `copy of`+空格副本、旧 Windows 编号副本与 GNOME
            // `(copy)` 形态，逐样本与 hidden_from_model 一致
            "#auth.json.bak#",
            "#kubeconfig.bak#",
            "#auth.json-2024#",
            "#.env.local#",
            "copy of auth (1).json",
            "Copy (2) of auth.json",
            "auth (copy).json",
            "auth.json (copy)",
            "auth (another copy).json",
            // PR #432 审核第二轮：两层组合（前缀+前缀、前缀+
            // Emacs/点、Emacs/锁/点+空格副本、`copy (*) of`+
            // copy 词）由边界闭包模式覆盖，逐样本与
            // hidden_from_model 一致
            "copy of copy of auth.json",
            "copy of copy of .vela.yaml",
            "copy (2) of copy of auth.json",
            "Copy (2) of auth copy.json",
            "Copy (2) of auth - copy.json",
            "copy of #auth.json#",
            "copy of .auth.json",
            "#copy of auth.json#",
            "#auth (1).json#",
            ".#auth (1).json",
            ".auth (1).json",
            ".auth (1).json.swp",
            "...npmrc",
            "prod.env.local",
            // PR #432 审核第三轮：词干空格副本两层组合（括号标记
            // 后接 copy 词）与标记边界前缀，逐样本与
            // hidden_from_model 一致
            "auth (1) copy.json",
            "auth (1) copy 2.json",
            "auth (1) - copy.json",
            "#auth (1) copy.json#",
            "secrets (1) copy.yaml",
            "auth (1) (2) (3) (4) (5) (6) (7) (8) copy.json",
            // PR #432 审核第四轮：前导点过剥 + 空格副本洪泛，
            // kernel 与 Serena 同步命中
            "..npmrc (1) (2) (3) (4) (5) (6) (7) (8)",
            "..vela.yaml (1) (2) (3) (4) (5) (6) (7) (8)",
            // PR #432 审核第五轮：多前导点 + 空格副本洪泛，
            // kernel 与 Serena 同步命中
            "......npmrc (1) (2) (3) (4) (5) (6) (7) (8)",
            "copy of ....npmrc (1) (2) (3) (4) (5) (6) (7) (8)",
            "copy of auth (1) copy.json",
            ".auth (1) copy.json",
            "auth (1) copy (2).json",
            ".vela (1) copy.yaml",
            "kubeconfig (1) copy",
            "credentials (1) copy.json",
            "id_rsa (1) copy",
            // issue #291 标准凭据名与扩展名
            "application_default_credentials.json",
            "nested/application_default_credentials.json.bak",
            "service-account.json",
            "service_account_key.json",
            "prod.env",
            "production.env.bak",
            "copy of prod.env",
            "#prod.env#",
            "kubeconfig",
            ".kubeconfig",
            "kubeconfig.bak",
            "copy of kubeconfig",
            "cert.ppk",
            "keystore.jks",
            "krb5.keytab",
            "vault.kdbx",
            "terraform.tfstate",
            "terraform.tfstate.backup",
            "prod.tfvars",
            "prod.tfvars.json",
            "secrets.yaml",
            "secrets.yml",
            ".secrets/config",
            "node_modules/pkg/index.js",
            "target/debug/build.log",
        ] {
            assert!(ignored(path), "{path}");
            if !path.starts_with("node_modules") && !path.starts_with("target") {
                assert!(
                    path.split('/').any(crate::kernel::hidden_from_model),
                    "{path}"
                );
            }
        }
        for path in [
            "README.md",
            "src/auth.ts",
            "src/main.rs",
            "dockerfile",
            "claude.md",
            "notes.txt",
            "version.1",
            ".github/workflows/ci.yml",
            "src/key.rs",
            // issue #291 变体模式不误伤普通文件
            "copy of notes.md",
            "#notes.md#",
            ".notes.md.swp",
            "notes (1).md",
            "notes (copy).md",
            "copy (2) of notes.md",
            "my.environment",
            "secrets-guide.md",
            "auth copycat.json",
            "auth 副本cat.json",
            "notes - 副本.md",
            "notes 副本.md",
            // PR #432 审核第三轮：精确名/词干模式只认标记边界
            // 前缀，受保护名之前不是空格/`#`/`.` 的普通文件不
            // 误拦，kernel 同步不拦截
            "oauth.json",
            "foo.git/config",
            "app.secrets",
            "x.npmrc",
            "my.vela.yaml",
            "company-credentials",
            "backup-auth.json",
        ] {
            assert!(!ignored(path), "{path}");
            assert!(
                !path.split('/').any(crate::kernel::hidden_from_model),
                "{path}"
            );
        }
    }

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
        let errors = stdio_rpc::spawn_drain(stderr, messages.consumer_gone_signal());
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
