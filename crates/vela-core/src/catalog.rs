//! 仓库/引擎/MCP 目录：注册与信任、引擎与 MCP 的增删探针、doctor（issue #240 从 lib.rs 拆出）。

use super::{
    acp, id, json_column, kernel, mcp, now, workspace, Core, Engine, McpServer, McpTemplate,
    Repository, VERSION,
};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::Arc,
};
use workspace::{git, Config};

impl Core {
    pub fn repositories(&self) -> Result<Vec<Repository>> {
        let db = self.db()?;
        let mut stmt = db.prepare("SELECT id,name,root_path,trusted_config_hash,is_git FROM repositories ORDER BY created_at DESC")?;
        let rows = stmt.query_map([], |row| {
            Ok(Repository {
                id: row.get(0)?,
                name: row.get(1)?,
                root: PathBuf::from(row.get::<_, String>(2)?),
                trusted: row.get(3)?,
                is_git: row.get::<_, i64>(4)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn engines(&self) -> Result<Vec<Engine>> {
        let mut engines = vec![Engine {
            id: "mock-acp".into(),
            name: "Vela Mock".into(),
            command: None,
            args: vec![],
            status: "verified".into(),
            protocol: Some(1),
            version: Some(VERSION.into()),
            digest: "builtin".into(),
            reason: "内置模拟器，只验证协议与界面行为。".into(),
            env: BTreeMap::new(),
        }];
        engines.insert(
            0,
            Engine {
                id: kernel::ENGINE_ID.into(),
                name: "Vela".into(),
                command: None,
                args: vec![],
                env: BTreeMap::new(),
                status: "verified".into(),
                protocol: None,
                version: Some(VERSION.into()),
                digest: "builtin".into(),
                reason: "内置 Agent：稳定前缀、工具目录与任务工作区工具。".into(),
            },
        );
        let db = self.db()?;
        let mut stmt = db.prepare("SELECT id,name,command,args_json,env_json,status,protocol_version,digest,reason,adapter_version FROM engine_profiles ORDER BY updated_at DESC")?;
        let rows = stmt.query_map([], |row| {
            Ok(Engine {
                id: row.get(0)?,
                name: row.get(1)?,
                command: Some(PathBuf::from(row.get::<_, String>(2)?)),
                args: json_column(row, 3)?,
                env: json_column(row, 4)?,
                status: row.get(5)?,
                protocol: row.get(6)?,
                digest: row.get(7)?,
                reason: row.get(8)?,
                version: row.get(9)?,
            })
        })?;
        engines.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);
        Ok(engines)
    }

    pub(crate) fn seed_engine_profiles(db: &Connection, home: &Path) -> Result<()> {
        if !cfg!(windows) {
            return Ok(());
        }
        let Some(node) = find_executable("node.exe").or_else(|| {
            Some(PathBuf::from(r"C:\Program Files\nodejs\node.exe")).filter(|path| path.is_file())
        }) else {
            return Ok(());
        };
        Self::seed_claude(db, &node)?;
        Self::seed_codex(db, home, &node)
    }

    pub(crate) fn seed_claude(db: &Connection, node: &Path) -> Result<()> {
        let claude_root = || {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|path| path.join(".vela").join("acp").join("claude"))
        };
        let Some(root) = std::env::var_os("VELA_CLAUDE_ACP_DIR")
            .map(PathBuf::from)
            .into_iter()
            .chain(claude_root())
            .chain([PathBuf::from(r"C:\Tools\vela-claude")])
            .find(|root| root.is_absolute() && root.join("node_modules").is_dir())
        else {
            return Ok(());
        };
        let adapter = root
            .join("node_modules")
            .join("@agentclientprotocol")
            .join("claude-agent-acp")
            .join("dist")
            .join("index.js");
        if !adapter.is_file() {
            return Ok(());
        }
        let sdk = root
            .join("node_modules")
            .join("@anthropic-ai")
            .join("claude-agent-sdk")
            .join("sdk.mjs");
        let executable = root
            .join("node_modules")
            .join("@anthropic-ai")
            .join("claude-agent-sdk-win32-x64")
            .join("claude.exe");
        if !sdk.is_file() || !executable.is_file() {
            return Ok(());
        }
        let args = vec![adapter.to_string_lossy().to_string()];
        let env = json!({
            "CLAUDE_CODE_EXECUTABLE": executable.to_string_lossy(),
            "CLAUDE_AGENT_ACP_PROTOCOL": "v1"
        });
        Self::seed_profile(db, "claude-acp", "Claude Agent", node, &args, env)
    }

    pub(crate) fn seed_codex(db: &Connection, home: &Path, node: &Path) -> Result<()> {
        let codex_root = std::env::var_os("VELA_CODEX_ACP_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Tools\vela-codex"));
        let codex_adapter = codex_root
            .join("node_modules")
            .join("@agentclientprotocol")
            .join("codex-acp")
            .join("dist")
            .join("index.js");
        if !codex_adapter.is_absolute() || !codex_adapter.is_file() {
            return Ok(());
        }
        let codex_args = vec![codex_adapter.to_string_lossy().to_string()];
        let codex_home = home.join("codex-home");
        fs::create_dir_all(&codex_home)?;
        let codex_env = serde_json::to_value(acp::codex_env(home))?;
        Self::seed_profile(db, "codex-acp", "Codex Agent", node, &codex_args, codex_env)
    }

    pub(crate) fn seed_profile(
        db: &Connection,
        id: &str,
        name: &str,
        node: &Path,
        args: &[String],
        env: Value,
    ) -> Result<()> {
        db.execute(
            "INSERT INTO engine_profiles(id,name,command,args_json,env_json,status,digest,reason,updated_at)
             VALUES(?1,?2,?3,?4,?5,'unverified','','等待准入探针',?6)
             ON CONFLICT(id) DO UPDATE SET command=excluded.command,args_json=excluded.args_json,env_json=excluded.env_json,status='unverified',protocol_version=NULL,adapter_version=NULL,digest='',reason=excluded.reason,updated_at=excluded.updated_at
             WHERE command<>excluded.command OR args_json<>excluded.args_json OR env_json<>excluded.env_json",
            params![id, name, node.to_string_lossy(), serde_json::to_string(args)?, env.to_string(), now()],
        )?;
        Ok(())
    }

    pub(crate) fn engine(&self, id: &str) -> Result<Engine> {
        self.engines()?
            .into_iter()
            .find(|engine| engine.id == id)
            .with_context(|| format!("引擎不存在：{id}"))
    }

    pub(crate) fn engine_digest(command: &Path, args: &[String]) -> Result<String> {
        Self::profile_digest("", command, args, &BTreeMap::new())
    }

    pub(crate) fn profile_digest(
        id: &str,
        command: &Path,
        args: &[String],
        env: &BTreeMap<String, String>,
    ) -> Result<String> {
        ensure!(command.is_absolute() && command.is_file(), "程序路径无效");
        let mut hash = Sha256::new();
        hash.update(serde_json::to_vec(&(command, args, env))?);
        let mut files = vec![command.to_owned()];
        files.extend(
            args.iter()
                .map(PathBuf::from)
                .filter(|path| path.is_absolute() && path.is_file()),
        );
        if matches!(id, "claude-acp" | "codex-acp") {
            let adapter = args.first().context("缺少 ACP 入口")?;
            let modules = Path::new(adapter)
                .ancestors()
                .nth(4)
                .context("无效的适配器路径")?;
            ensure!(Path::new(adapter).is_file(), "找不到 ACP 入口");
            files.push(
                Path::new(adapter)
                    .ancestors()
                    .nth(2)
                    .context("适配器目录无效")?
                    .join("package.json"),
            );
            if id == "claude-acp" {
                hash.update(serde_json::to_vec(&acp::claude_profile())?);
                files.push(modules.join(r"@anthropic-ai\claude-agent-sdk\sdk.mjs"));
                files.push(PathBuf::from(
                    env.get("CLAUDE_CODE_EXECUTABLE")
                        .context("缺少 Claude CLI")?,
                ));
            } else {
                files.push(
                    modules.join(
                        r"@openai\codex-win32-x64\vendor\x86_64-pc-windows-msvc\bin\codex.exe",
                    ),
                );
            }
        }
        for path in files {
            #[cfg(target_os = "linux")]
            crate::linux::native_path(&path)?;
            let mut file = File::open(&path)
                .with_context(|| format!("无法打开程序组件 {}", path.display()))?;
            hash.update(file.metadata()?.len().to_le_bytes());
            let mut buffer = [0u8; 8192];
            loop {
                match file.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => hash.update(&buffer[..n]),
                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                    Err(err) => return Err(err.into()),
                }
            }
        }
        Ok(hex::encode(hash.finalize()))
    }

    pub fn add_engine(&self, name: &str, command: &Path, args: &[String]) -> Result<String> {
        self.add_engine_with_env(name, command, args, &BTreeMap::new())
    }

    pub fn add_engine_with_env(
        &self,
        name: &str,
        command: &Path,
        args: &[String],
        env: &BTreeMap<String, String>,
    ) -> Result<String> {
        ensure!(!name.trim().is_empty(), "引擎名称不能为空");
        ensure!(
            command.is_absolute() && command.is_file(),
            "引擎命令必须是绝对文件路径"
        );
        ensure!(
            args.iter().all(|arg| !arg.contains('\0')),
            "参数包含非法字符"
        );
        let digest = Self::profile_digest("", command, args, env)?;
        let id = format!("acp-{}", &id()[..8]);
        self.db()?.execute(
            "INSERT INTO engine_profiles(id,name,command,args_json,env_json,status,digest,reason,updated_at) VALUES(?1,?2,?3,?4,?5,'unverified',?6,'尚未运行准入探针',?7)",
            params![id, name.trim(), command.to_string_lossy(), serde_json::to_string(args)?, serde_json::to_string(env)?, digest, now()],
        )?;
        self.changed();
        Ok(id)
    }

    pub fn remove_engine(&self, id: &str) -> Result<()> {
        ensure!(
            id != "mock-acp" && id != kernel::ENGINE_ID,
            "内置引擎不可删除"
        );
        let removed = self
            .db()?
            .execute("DELETE FROM engine_profiles WHERE id=?", [id])?;
        ensure!(removed == 1, "引擎不存在：{id}");
        self.changed();
        Ok(())
    }

    pub fn probe_engine(&self, id: &str) -> Result<Engine> {
        let engine = self.engine(id)?;
        if id == "mock-acp" || id == kernel::ENGINE_ID {
            return Ok(engine);
        }
        let command = engine.command.context("引擎缺少命令")?;
        let env = engine.env;
        let before = Self::profile_digest(id, &command, &engine.args, &env)?;
        ensure!(
            matches!(id, "claude-acp" | "codex-acp") || before == engine.digest,
            "引擎文件已变化，请重新注册"
        );
        self.db()?.execute(
            "UPDATE engine_profiles SET status='unverified', reason='正在重新探针' WHERE id=?",
            [id],
        )?;
        fs::create_dir_all(self.home.join("acp-probe"))?;
        let probe_dir = tempfile::Builder::new()
            .prefix("probe-")
            .tempdir_in(self.home.join("acp-probe"))?;
        let profile = if id == "claude-acp" {
            Some(acp::claude_profile())
        } else {
            None
        };
        let installed = acp::installed_version(id, &engine.args)?;
        let result = acp::probe(
            &command,
            &engine.args,
            probe_dir.path(),
            &env,
            profile.as_ref(),
            installed.as_deref(),
        );
        let after = Self::profile_digest(id, &command, &engine.args, &env)?;
        ensure!(after == before, "探针期间引擎文件发生变化");
        let (status, protocol, version, reason) = match result {
            Ok(probe) => (
                "verified",
                Some(probe.protocol),
                Some(probe.version.clone()),
                format!(
                    "{} {}；登录={}；{}；session={}；写入审批={}",
                    probe.name,
                    probe.version,
                    probe.authentication,
                    probe.detail,
                    probe.session,
                    probe.write_approval
                ),
            ),
            Err(error) => ("failed", None, None, format!("{error:#}")),
        };
        self.db()?.execute(
            "UPDATE engine_profiles SET status=?,protocol_version=?,adapter_version=?,reason=?,updated_at=?,digest=? WHERE id=?",
            params![status, protocol, version, reason, now(), after, id],
        )?;
        self.changed();
        self.engine(id)
    }

    pub fn mcp_servers(&self) -> Result<Vec<McpServer>> {
        let db = self.db()?;
        let mut stmt = db.prepare("SELECT id,name,command,args_json,preset,status,protocol_version,digest,reason FROM mcp_profiles ORDER BY updated_at DESC")?;
        let rows = stmt.query_map([], |row| {
            Ok(McpServer {
                id: row.get(0)?,
                name: row.get(1)?,
                command: PathBuf::from(row.get::<_, String>(2)?),
                args: json_column(row, 3)?,
                preset: row.get(4)?,
                status: row.get(5)?,
                protocol: row.get(6)?,
                digest: row.get(7)?,
                reason: row.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(crate) fn mcp(&self, id: &str) -> Result<McpServer> {
        self.mcp_servers()?
            .into_iter()
            .find(|server| server.id == id)
            .context("MCP 服务器不存在")
    }

    pub fn mcp_templates(&self) -> Vec<McpTemplate> {
        let (browser_command, mut browser_args) = match std::env::var_os("VELA_PLAYWRIGHT_CLI") {
            Some(cli) => {
                let cli = PathBuf::from(cli);
                (
                    find_executable(if cfg!(windows) { "node.exe" } else { "node" })
                        .filter(|_| cli.is_absolute() && cli.is_file()),
                    vec![cli.to_string_lossy().into_owned()],
                )
            }
            None => (
                if cfg!(windows) {
                    find_any(&["npx.exe", "npx.cmd"])
                } else {
                    find_executable("npx")
                },
                vec!["-y".into(), "@playwright/mcp@0.0.82".into()],
            ),
        };
        browser_args.extend(["--isolated".into(), "--headless".into(), "--sandbox".into()]);
        if let Ok(browser) = std::env::var("PLAYWRIGHT_MCP_BROWSER") {
            browser_args.extend(["--browser".into(), browser]);
        }
        vec![
            McpTemplate {
                preset: "serena".into(),
                name: "Serena".into(),
                command: find_executable(if cfg!(windows) { "uvx.exe" } else { "uvx" }),
                args: vec![
                    "--no-config".into(),
                    "--from".into(),
                    "serena-agent==2.1.0".into(),
                    "serena".into(),
                    "start-mcp-server".into(),
                    "--context".into(),
                    "ide".into(),
                    "--project".into(),
                    ".".into(),
                    "--agent-interface".into(),
                    "tools".into(),
                    "--mode".into(),
                    "planning".into(),
                    "--mode".into(),
                    "no-onboarding".into(),
                    "--mode".into(),
                    "no-memories".into(),
                    "--enable-web-dashboard".into(),
                    "false".into(),
                    "--enable-gui-log-window".into(),
                    "false".into(),
                ],
                note: "只读代码检索，需 uv 和 Python 3.11–3.14，首次运行需联网。".into(),
            },
            McpTemplate {
                preset: "playwright".into(),
                name: "Playwright".into(),
                command: browser_command,
                args: browser_args,
                note: "隔离浏览器巡检，需 Playwright CLI 或 npx 和对应浏览器。".into(),
            },
        ]
    }

    /// 环境体检走当前 core 实例的 home（issue #152）：本地 core 查
    /// Windows 本地 home，WSL core 查 WSL home，报告自带 home 标识，
    /// 不得在桌面层绕过 endpoint 固定查本地。
    pub fn doctor(&self) -> Result<Value> {
        Self::doctor_report(self.home.clone())
    }

    pub fn doctor_report(home: PathBuf) -> Result<Value> {
        let empty =
            json!({"status":"unconfigured","verified":0,"failed":0,"unverified":0,"profiles":[]});
        let mut report = json!({"home":home.to_string_lossy(),"acp":empty,"mcp":empty});
        let path = home.join("native.db");
        if !path.try_exists()? {
            return Ok(report);
        }
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let has_version = db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('engine_profiles') WHERE name='adapter_version')", [], |row| row.get::<_,bool>(0))?;
        let version_column = if has_version {
            "adapter_version"
        } else {
            "NULL"
        };
        let mut stmt = db.prepare(&format!("SELECT 'acp',id,command,args_json,env_json,status,digest,protocol_version,{version_column} FROM engine_profiles
            UNION ALL SELECT 'mcp',id,command,args_json,'{{}}',status,digest,protocol_version,NULL FROM mcp_profiles"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let kind: String = row.get(0)?;
            let id: String = row.get(1)?;
            let command = PathBuf::from(row.get::<_, String>(2)?);
            let args: Vec<String> = json_column(row, 3)?;
            let env = json_column(row, 4)?;
            let mut status: String = row.get(5)?;
            let stored: String = row.get(6)?;
            let probed_version: Option<String> = row.get(8)?;
            let installed = acp::installed_version(&id, &args);
            let probed_id = matches!(id.as_str(), "claude-acp" | "codex-acp");
            if (probed_id && installed.is_err())
                || (kind == "acp"
                    && status == "verified"
                    && (probed_version.is_none()
                        || (probed_id
                            && installed.as_ref().is_ok_and(|version| {
                                version.is_some() && *version != probed_version
                            }))))
            {
                status = "failed".into();
            }
            let installed = installed.ok().flatten();
            let protocol: rusqlite::types::Value = row.get(7)?;
            let protocol = match protocol {
                rusqlite::types::Value::Integer(version) => version.to_string(),
                rusqlite::types::Value::Text(version) => version,
                _ => String::new(),
            };
            let digest = Self::profile_digest(&id, &command, &args, &env);
            let integrity = match digest {
                Err(_) => "missing",
                Ok(_) if stored.is_empty() => "unverified",
                Ok(actual) if actual == stored => "matched",
                Ok(_) => "changed",
            };
            if matches!(integrity, "missing" | "changed")
                || (status == "verified" && integrity != "matched")
            {
                status = "failed".into();
            }
            let group = &mut report[&kind];
            group[&status] = json!(group[&status].as_u64().context("未知探针状态")? + 1);
            group["profiles"]
                .as_array_mut()
                .context("诊断格式无效")?
                .push(json!({"id":id,"status":status,"digest":integrity,"protocol":protocol,"installedVersion":installed,"probedVersion":probed_version}));
            group["status"] = json!(if group["failed"] != 0 {
                "failed"
            } else if group["unverified"] != 0 {
                "unverified"
            } else {
                "verified"
            });
        }
        Ok(report)
    }

    pub fn add_mcp_template(&self, preset: &str) -> Result<String> {
        let template = self
            .mcp_templates()
            .into_iter()
            .find(|template| template.preset == preset)
            .context("MCP 模板不存在")?;
        let command = template.command.context("模板命令未就绪")?;
        self.add_mcp(&template.name, &command, &template.args, &template.preset)
    }

    pub fn add_mcp(
        &self,
        name: &str,
        command: &Path,
        args: &[String],
        preset: &str,
    ) -> Result<String> {
        ensure!(!name.trim().is_empty(), "MCP 名称不能为空");
        ensure!(
            command.is_absolute() && command.is_file(),
            "MCP 命令必须是绝对文件路径"
        );
        let digest = Self::engine_digest(command, args)?;
        let id = format!("mcp-{}", &id()[..8]);
        self.db()?.execute(
            "INSERT INTO mcp_profiles(id,name,command,args_json,preset,status,digest,reason,updated_at) VALUES(?1,?2,?3,?4,?5,'unverified',?6,'尚未运行 MCP 探针',?7)",
            params![id, name.trim(), command.to_string_lossy(), serde_json::to_string(args)?, preset, digest, now()],
        )?;
        self.changed();
        Ok(id)
    }

    pub fn remove_mcp(&self, id: &str) -> Result<()> {
        let removed = self
            .db()?
            .execute("DELETE FROM mcp_profiles WHERE id=?", [id])?;
        ensure!(removed == 1, "MCP 服务器不存在：{id}");
        self.changed();
        Ok(())
    }

    pub fn probe_mcp(&self, id: &str) -> Result<McpServer> {
        let server = self.mcp(id)?;
        let before = Self::engine_digest(&server.command, &server.args)?;
        ensure!(before == server.digest, "MCP 文件已变化，请重新注册");
        fs::create_dir_all(self.home.join("mcp-probe"))?;
        let probe_dir = tempfile::Builder::new()
            .prefix("probe-")
            .tempdir_in(self.home.join("mcp-probe"))?;
        let result = mcp::probe(&server, probe_dir.path(), &self.home);
        let after = Self::engine_digest(&server.command, &server.args)?;
        ensure!(after == before, "探针期间 MCP 文件发生变化");
        let (status, protocol, reason) = match result {
            Ok(probe) => (
                "verified",
                Some(probe.protocol),
                format!("server={}；tools={}", probe.server, probe.tools),
            ),
            Err(error) => ("failed", None, format!("{error:#}")),
        };
        self.db()?.execute(
            "UPDATE mcp_profiles SET status=?,protocol_version=?,reason=?,updated_at=? WHERE id=?",
            params![status, protocol, reason, now(), id],
        )?;
        self.changed();
        self.mcp(id)
    }

    pub fn mcp_call(
        self: &Arc<Self>,
        task: &str,
        server: &str,
        tool: &str,
        arguments: &Value,
    ) -> Result<Value> {
        let server = self.mcp(server)?;
        let current = self.task(task)?;
        self.check_managed_task_directory(&current)?;
        let turn = self.active_turn(task).context("任务未运行")?;
        ensure!(
            self.trusted(&current.repo)?
                .mcp_servers
                .contains(&server.id),
            "仓库未启用此 MCP 服务器"
        );
        ensure!(server.status == "verified", "MCP 服务器未通过探针");
        mcp::validate(&server, &current.path, tool, arguments)?;
        ensure!(
            Self::engine_digest(&server.command, &server.args)? == server.digest,
            "MCP 文件已变化，请重新探针"
        );
        let request = id();
        let target = format!(
            "mcp:{}:{}:{}",
            server.id,
            tool,
            serde_json::to_string(arguments)?
        );
        // MCP 工具语义不可判定读写，按 agent 写操作保守处理：
        // 「仅讨论」Bot 一律拒绝（issue #475）。
        let answer = self.request_approval(task, Some(&turn), &request, &target, true)?;
        let decision = answer.blocking_recv().unwrap_or_else(|_| "deny".into());
        if !matches!(decision.as_str(), "allow_once" | "allow_session") {
            let denied = crate::approvals::denied(self, task, &request)?;
            return Err(anyhow::anyhow!(denied).context("MCP 工具调用被拒绝"));
        }
        let (process, protocol) = {
            let _guard = self.workspace_lock()?;
            self.check_turn_skills(task, &turn, true)?;
            let refreshed = self.task(task)?;
            ensure!(
                refreshed.path == current.path && refreshed.repo == current.repo,
                "审批后任务目录已变化"
            );
            self.check_managed_task_directory(&refreshed)?;
            let approved_server = self.mcp(&server.id)?;
            ensure!(
                approved_server.status == "verified"
                    && approved_server.digest == server.digest
                    && approved_server.command == server.command
                    && approved_server.args == server.args
                    && approved_server.preset == server.preset
                    && approved_server.protocol == server.protocol,
                "审批后 MCP 服务器已变化，请重新确认"
            );
            // 审批等待期间路径组件可能被换成指向 worktree 外的链接
            // （已运行终端/外部进程可做，workspace_lock 挡不住），
            // spawn 前必须重跑 validate，与 kernel write 审批后重做
            // safe_path 同口径（issue #191）。
            mcp::validate(&approved_server, &refreshed.path, tool, arguments)?;
            ensure!(
                self.trusted(&refreshed.repo)?
                    .mcp_servers
                    .contains(&server.id),
                "仓库未启用此 MCP 服务器"
            );
            ensure!(
                Self::engine_digest(&approved_server.command, &approved_server.args)?
                    == approved_server.digest,
                "MCP 文件已变化，请重新探针"
            );
            let protocol = approved_server
                .protocol
                .clone()
                .context("缺少 MCP 协议版本")?;
            let mut active = self.active()?;
            let entry = active
                .get_mut(task)
                .filter(|entry| entry.turn == turn && entry.is_live())
                .context("MCP 轮次已结束")?;
            ensure!(entry.mcp.is_none(), "MCP 正在执行");
            let process = mcp::Process::spawn(&approved_server, &refreshed.path, &self.home)?;
            entry.mcp = Some(process.child.clone());
            (process, protocol)
        };
        let result = mcp::call(process, &protocol, tool, arguments.clone());
        let mut active = self.active()?;
        let entry = active
            .get_mut(task)
            .filter(|entry| entry.turn == turn && entry.is_live())
            .context("MCP 轮次已结束")?;
        entry.mcp = None;
        let result = result?;
        self.event(
            task,
            "mcp.tool_result",
            json!({"server":server.name,"tool":tool,"decision":decision}),
        )?;
        Ok(result)
    }

    pub(crate) fn repo(&self, repo: &str) -> Result<Repository> {
        self.repositories()?
            .into_iter()
            .find(|entry| entry.id == repo)
            .context("仓库不存在")
    }

    /// 注册一个工作目录：Git 仓库走原有根目录识别，非仓库目录按普通文件夹接入（is_git=0）。
    /// Git 探测失败但目录树上存在仓库标记时必须响亮报错，绝不把真实仓库降级成普通文件夹。
    pub fn register(&self, path: &Path) -> Result<String> {
        ensure!(path.is_dir(), "目录不存在或不是文件夹：{}", path.display());
        let (root, is_git) = match git(path, &["rev-parse", "--show-toplevel"]) {
            Ok(top) => {
                let root = PathBuf::from(top);
                // 选子目录不得静默扩大成仓库根：信任预览与 Agent 工作范围
                // 都以登记根为准，用户须明确选择仓库根接入（issue #462）。
                // 按 canonical 比较，符号链接/junction 指向根目录仍放行。
                let selected = canonical_root(path)
                    .with_context(|| format!("无法访问目录：{}", path.display()))?;
                let canonical = canonical_root(&root)
                    .with_context(|| format!("无法访问仓库根目录：{}", root.display()))?;
                ensure!(
                    selected == canonical,
                    "所选目录是 Git 仓库的子目录，仓库根为 {}；请直接选择仓库根目录接入",
                    root.display()
                );
                (root, true)
            }
            Err(error) => {
                // 先 canonicalize 再查祖先：经符号链接/junction 指向真实仓库时，
                // 词法祖先上看不到 .git，真实祖先才作数（issue #457）。
                let root = canonical_root(path)
                    .with_context(|| format!("无法访问目录：{}", path.display()))?;
                ensure!(
                    !has_git_marker_ancestor(&root)?,
                    "Git 仓库探测失败：{error:#}"
                );
                ensure_writable_dir(&root)?;
                (root, false)
            }
        };
        // separate git dir / linked worktree 的公共目录可能与 root 不在
        // 同一文件系统：root 在 Linux 原生 fs、common dir 在 /mnt 时，
        // 后续 worktree 操作会跨文件系统。仅 Git 仓库需要这道校验，
        // 普通文件夹没有 common dir（issue #459，#448 抽取时丢失）。
        // 放在拿 workspace_lock 之前：git 子进程是慢 IO，不能持锁跑。
        #[cfg(target_os = "linux")]
        if is_git {
            ensure_native_git_common_dir(&root)?;
        }
        // 与建任务/归档串行：翻转检查与写入之间不能插入新任务，
        // 否则新任务会按旧类型建、登记却已翻成新类型（issue #458）。
        let _guard = self.workspace_lock()?;
        self.insert_repository(&root, is_git)
    }

    fn insert_repository(&self, root: &Path, is_git: bool) -> Result<String> {
        #[cfg(target_os = "linux")]
        crate::linux::native_path(root)?;
        let environment = if cfg!(windows) { "windows" } else { "wsl" };
        let name = root.file_name().context("无效目录")?.to_string_lossy();
        let root_text = root.to_string_lossy().into_owned();
        // 同一物理目录可能以不同字符串形态登记（普通文件夹是 canonical
        // 路径，Git 根是 rev-parse 输出，Windows 上斜杠/短路径都可能不同），
        // 只按 root_path 字符串认同一目录会漏掉翻转、还会建重复行。
        // canonicalize 是慢 IO（已删除的 UNC/映射盘/WSL 路径在 Windows
        // 上可长时间超时），不能持 db Mutex 做全表扫描，否则所有 DB 读
        // 都被挡住（PR #530 审核 P2）：先在 db 锁内快照登记行，释放 db
        // 锁再逐行 canonicalize，重新拿锁后复核快照未变，再做翻转检查
        // 与写入；快照变了就重扫。register 路径另有 workspace_lock 挡住
        // 建任务插入，计数与 UPDATE 之间不会插入新任务。
        let canonical = canonical_root(root).ok();
        loop {
            let snapshot = {
                let db = self.db()?;
                repository_rows(&db)?
            };
            let mut existing: Vec<(String, bool)> = Vec::new();
            let mut exact: Option<String> = None;
            for (row_id, row_root, row_is_git) in &snapshot {
                let same = *row_root == root_text
                    || canonical.as_ref().is_some_and(|canonical| {
                        canonical_root(Path::new(row_root)).is_ok_and(|other| &other == canonical)
                    });
                if same {
                    if *row_root == root_text {
                        exact = Some(row_id.clone());
                    }
                    existing.push((row_id.clone(), *row_is_git));
                }
            }
            let db = self.db()?;
            if repository_rows(&db)? != snapshot {
                continue;
            }
            let preferred = exact.or_else(|| existing.first().map(|(row_id, _)| row_id.clone()));
            if let Some(repo_id) = preferred {
                // 类型翻转（普通文件夹 git init / Git 仓库删 .git）会让存量
                // 任务的门禁错位：普通任务被要求受管工作树、受管任务被挡在
                // Diff/归档/Checkpoint 之外。仍有未归档任务时拒绝翻转并给出
                // 出路；无任务时允许翻转，但必须清信任哈希重新信任。
                for (row_id, row_is_git) in &existing {
                    if *row_is_git == is_git {
                        continue;
                    }
                    let active: i64 = db.query_row(
                        "SELECT COUNT(*) FROM tasks WHERE repo_id=? AND worktree_path IS NOT NULL",
                        [row_id],
                        |row| row.get(0),
                    )?;
                    if active > 0 {
                        let (from, to, remedy) = if is_git {
                            (
                                "普通文件夹",
                                "Git 仓库",
                                "请先归档这些任务后重新添加，或移走 .git 恢复普通文件夹",
                            )
                        } else {
                            (
                                "Git 仓库",
                                "普通文件夹",
                                "请恢复 .git 后归档这些任务再重新添加，或恢复 .git 继续按仓库使用",
                            )
                        };
                        anyhow::bail!(
                            "该目录已登记为{from}，现检测为{to}；仍有 {active} 个未归档任务，拒绝变更登记类型，以免存量任务门禁错位。{remedy}"
                        );
                    }
                }
                // 保留原 root_path 字符串：存量任务的 path 与 entry.root 做
                // 字符串相等校验，换形态会让它们对不上。
                db.execute(
                    "UPDATE repositories SET name=?1,\
                     trusted_config_hash=CASE WHEN is_git<>?2 THEN NULL ELSE trusted_config_hash END,\
                     trusted_at=CASE WHEN is_git<>?2 THEN NULL ELSE trusted_at END,\
                     is_git=?2 WHERE id=?3",
                    params![name, i64::from(is_git), repo_id],
                )?;
                drop(db);
                self.changed();
                return Ok(repo_id);
            }
            let repo: String = db.query_row("INSERT INTO repositories(id,name,root_path,env_kind,default_base_ref,is_git,created_at) VALUES(?1,?2,?3,?4,'HEAD',?5,?6) ON CONFLICT(root_path) DO UPDATE SET name=excluded.name,trusted_config_hash=CASE WHEN repositories.is_git<>excluded.is_git THEN NULL ELSE repositories.trusted_config_hash END,trusted_at=CASE WHEN repositories.is_git<>excluded.is_git THEN NULL ELSE repositories.trusted_at END,is_git=excluded.is_git RETURNING id",params![id(),name,root_text,environment,i64::from(is_git),now()],|row|row.get(0))?;
            drop(db);
            self.changed();
            return Ok(repo);
        }
    }

    /// 无仓库时按首条任务懒建会话工作区（普通文件夹，不依赖 Git）。
    pub fn session_workspace(&self, hint: &str) -> Result<String> {
        let slug: String = hint
            .trim()
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
            .take(24)
            .collect::<String>()
            .trim()
            .replace(' ', "-");
        let slug = if slug.is_empty() {
            "session".into()
        } else {
            slug
        };
        let sessions = workspace::safe_path(&self.home, "sessions")?;
        fs::create_dir_all(&sessions)?;
        // 独占创建本次目录：撞上已有条目（含链接/文件）换后缀重试，
        // 绝不把已有目录当作本次新建的来用或清理（issue #461）。
        let mut dir = None;
        for _ in 0..16 {
            let candidate = sessions.join(format!("{slug}-{}", &id()[..6]));
            match fs::create_dir(&candidate) {
                Ok(()) => {
                    dir = Some(candidate);
                    break;
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        }
        let dir = dir.context("无法创建会话工作区目录：名称反复冲突")?;
        let created = (|| -> Result<String> {
            for sub in ["outputs", "work", "tmp"] {
                fs::create_dir(dir.join(sub))?;
            }
            // 跳过 Git 探测，避免数据目录位于祖先 Git 仓库内时被劫持成无关仓库根。
            let root = canonical_root(&dir)?;
            self.insert_repository(&root, false)
        })();
        match created {
            Ok(repo_id) => Ok(repo_id),
            Err(error) => {
                // 登记失败不得留下孤儿目录；清理也失败时两个错误都报。
                match fs::remove_dir_all(&dir) {
                    Ok(()) => Err(error),
                    Err(cleanup) => Err(anyhow::anyhow!(
                        "{error:#}；清理刚建的会话目录 {} 失败：{cleanup}",
                        dir.display()
                    )),
                }
            }
        }
    }

    /// 回滚一个尚未建任务的会话工作区：删登记行与目录（issue #461）。
    /// 只接受 home/sessions 直下的非链接普通文件夹，且没有任何任务、
    /// Bot 任务或合并队列引用，目录内容仍只是刚建的空骨架
    /// （outputs/work/tmp 空子目录）；其余一律拒绝，绝不删用户目录，
    /// 调用方把拒绝当回滚失败留待复用。登记行已不存在时视为已回滚
    /// （响应丢失后重试安全）。
    pub fn discard_session_workspace(&self, repo: &str) -> Result<()> {
        let _guard = self.workspace_lock()?;
        self.discard_session_workspace_locked(repo)
    }

    pub(crate) fn discard_session_workspace_locked(&self, repo: &str) -> Result<()> {
        let Some(entry) = self
            .repositories()?
            .into_iter()
            .find(|entry| entry.id == repo)
        else {
            return Ok(());
        };
        ensure!(
            !entry.is_git,
            "只能回滚会话工作区，Git 仓库登记不能这样删除"
        );
        let sessions = match canonical_root(&self.home.join("sessions")) {
            Ok(path) => path,
            Err(_) => canonical_root(&self.home)?.join("sessions"),
        };
        ensure!(
            entry.root.parent() == Some(sessions.as_path()),
            "只能回滚会话工作区，该目录不在会话目录下：{}",
            entry.root.display()
        );
        let other_roots: Vec<String> = {
            let db = self.db()?;
            let references: i64 = db.query_row(
                "SELECT (SELECT COUNT(*) FROM tasks WHERE repo_id=?1)
                      + (SELECT COUNT(*) FROM bot_tasks WHERE repo_id=?1)
                      + (SELECT COUNT(*) FROM merge_queue WHERE repo_id=?1)
                      + (SELECT COUNT(*) FROM merge_queue_report WHERE repo_id=?1)",
                [repo],
                |row| row.get(0),
            )?;
            ensure!(
                references == 0,
                "会话工作区已有任务或队列引用，不能回滚删除"
            );
            // 先在 db 锁内快照其他登记行，释放锁再逐行 canonicalize
            // （慢 IO 不能持 db Mutex，理由同 insert_repository）。
            let mut stmt = db.prepare("SELECT root_path FROM repositories WHERE id<>?1")?;
            let rows = stmt.query_map([repo], |row| row.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        // 同一物理目录可能以不同字符串形态登记（canonical / Git 根
        // 输出 / Windows 斜杠、短路径），只按 root_path 字符串比对会
        // 漏掉重复行：删目录后另一行及其任务悬空，引用检查也被绕过
        // （PR #543 审核 P2-2）。按 canonical 路径比对，任一相同
        // 即拒绝；目录已不存在时 canonicalize 失败，退回字符串比对。
        let root_text = entry.root.to_string_lossy().into_owned();
        let canonical = canonical_root(&entry.root).ok();
        let same_root = other_roots.iter().any(|other| {
            *other == root_text
                || canonical.as_ref().is_some_and(|canonical| {
                    canonical_root(Path::new(other)).is_ok_and(|other| &other == canonical)
                })
        });
        ensure!(!same_root, "同一目录还有其他登记行，不能回滚删除");
        match fs::symlink_metadata(&entry.root) {
            Ok(meta) => {
                ensure!(
                    meta.is_dir() && !meta.file_type().is_symlink(),
                    "会话工作区不是普通目录，拒绝删除：{}",
                    entry.root.display()
                );
                ensure!(
                    canonical_root(&entry.root)? == entry.root,
                    "会话工作区路径已被换成链接，拒绝删除：{}",
                    entry.root.display()
                );
                // 内容校验（PR #543 审核 P2-1）：只删仍是刚建空骨架
                // 的目录。手动登记的 sessions 直下文件夹、或回滚失败
                // 留待复用期间被放了文件的目录，内容超出空骨架即
                // 拒绝，调用方留待复用，绝不递归删用户文件。
                let scaffold = empty_session_scaffold(&entry.root)?;
                // 先删目录再删行：任一步失败都保留登记行，重试可继续；
                // 反过来会留下看不见的孤儿目录。只用 remove_dir 逐个
                // 删空子目录与根目录，不用 remove_dir_all：校验后竞态
                // 放入的文件会让 remove_dir 失败而不是被连带删除。
                for sub in &scaffold {
                    fs::remove_dir(sub).with_context(|| {
                        format!("删除会话工作区目录失败：{}", entry.root.display())
                    })?;
                }
                fs::remove_dir(&entry.root)
                    .with_context(|| format!("删除会话工作区目录失败：{}", entry.root.display()))?;
            }
            // 目录已被外部删除时只清登记行，仍算回滚完成。
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        let removed = self
            .db()?
            .execute("DELETE FROM repositories WHERE id=?1", [repo])?;
        ensure!(removed == 1, "会话工作区登记行已变化，请刷新后重试");
        self.changed();
        Ok(())
    }

    pub fn trust(&self, repo: &str, hash: &str) -> Result<()> {
        let entry = self.repo(repo)?;
        ensure!(entry.is_git, "普通文件夹没有仓库配置，无需信任");
        ensure!(
            workspace::load(&entry.root)?.1 == hash,
            "配置已变化，请重新核对"
        );
        self.db()?.execute(
            "UPDATE repositories SET trusted_config_hash=?,trusted_at=? WHERE id=?",
            params![hash, now(), repo],
        )?;
        self.changed();
        Ok(())
    }

    pub(crate) fn trusted(&self, repo: &str) -> Result<Config> {
        let entry = self.repo(repo)?;
        if !entry.is_git {
            // 普通文件夹不加载 .vela.yaml 与钩子，一律使用空配置（fail-closed）。
            return Ok(Config::default());
        }
        let (config, hash) = workspace::load(&entry.root)?;
        ensure!(
            entry.trusted.as_deref() == Some(&hash),
            "仓库未信任或配置已变更，请核对 .vela.yaml 后重新信任"
        );
        Ok(config)
    }

    pub fn trusted_config(&self, repo: &str) -> Result<Config> {
        self.trusted(repo)
    }

    pub fn preview(&self, repo: &str) -> Result<(String, String)> {
        let entry = self.repo(repo)?;
        ensure!(entry.is_git, "普通文件夹没有仓库配置预览");
        let (_, hash) = workspace::load(&entry.root)?;
        Ok((hash, entry.trusted.unwrap_or_default()))
    }
}

/// 目录树上是否存在 Git 仓库标记（`.git` 条目或 bare 布局）；存在但探测失败
/// 必须报错，防止降级成普通文件夹。调用方须传 canonicalize 后的路径，
/// 否则符号链接指向的真实仓库在词法祖先上看不见。
pub(crate) fn has_git_marker_ancestor(path: &Path) -> Result<bool> {
    for dir in path.ancestors() {
        if marker_present(&dir.join(".git"))? || is_bare_repo_dir(dir)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 标记条目是否存在：不存在返回 false，悬空链接仍算存在（损坏仓库），
/// 权限等其他错误响亮传播，绝不 fail-open 成「没有仓库」。
fn marker_present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => {
            Err(error).with_context(|| format!("无法检查 Git 仓库标记：{}", path.display()))
        }
    }
}

/// bare 仓库没有 `.git` 子目录，靠 HEAD 文件 + objects/refs 目录识别；
/// 三者齐全且类型对才算，缺一不误伤普通文件夹，悬空链接按损坏仓库算标记存在。
fn is_bare_repo_dir(dir: &Path) -> Result<bool> {
    Ok(git_marker_is(&dir.join("HEAD"), false)?
        && git_marker_is(&dir.join("objects"), true)?
        && git_marker_is(&dir.join("refs"), true)?)
}

fn git_marker_is(path: &Path, want_dir: bool) -> Result<bool> {
    match fs::metadata(path) {
        Ok(meta) => Ok(if want_dir {
            meta.is_dir()
        } else {
            meta.is_file()
        }),
        // metadata 跟随链接：悬空链接报 NotFound，但条目本身存在即损坏标记。
        Err(error) if error.kind() == ErrorKind::NotFound => marker_present(path),
        Err(error) => {
            Err(error).with_context(|| format!("无法检查 Git 仓库标记：{}", path.display()))
        }
    }
}

/// Linux（WSL 核心）下 Git 公共目录必须与 root 一样落在原生文件系统：
/// separate git dir / linked worktree 的 common dir 在 /mnt 时拒绝注册，
/// 避免后续 worktree 操作跨文件系统（issue #459）。
#[cfg(target_os = "linux")]
fn ensure_native_git_common_dir(root: &Path) -> Result<()> {
    let common = git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    crate::linux::native_path(Path::new(&common))
        .with_context(|| format!("Git 公共目录不在 Linux 原生文件系统：{common}"))
}

/// 写探针：只创建并立即删除一个隐藏临时文件，读得见不代表能写。
/// 注册、普通文件夹建任务与 wake 共用同一口径（issue #460）：tempfile
/// 用随机后缀独占创建（O_EXCL / CREATE_NEW），并发探针互不撞名，
/// NamedTempFile 析构即删，不留残留文件；只读判定以真实创建结果为准，
/// 不看权限位（Windows 目录只读属性不挡建文件、ACL 拒绝才算数，
/// Unix root 等特权下权限位同样不作数）。
pub(crate) fn ensure_writable_dir(path: &Path) -> Result<()> {
    let probe = tempfile::Builder::new()
        .prefix(".vela-probe-")
        .tempfile_in(path)
        .with_context(|| format!("目录不可写：{}，请恢复该目录的写权限后重试", path.display()))?;
    drop(probe);
    Ok(())
}

/// 登记行快照（id, root_path, is_git）；按 id 排序，两次快照可直接比较，
/// 供 insert_repository 在 db 锁外 canonicalize 后复核登记表未变。
fn repository_rows(db: &Connection) -> Result<Vec<(String, String, bool)>> {
    let mut stmt = db.prepare("SELECT id,root_path,is_git FROM repositories ORDER BY id")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)? != 0,
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 校验会话工作区仍是刚建的空骨架：顶层条目只能是 outputs/work/tmp
/// 空子目录（非链接），返回实际存在的子目录供逐个 remove_dir。
/// 出现任何其他条目、子目录里有内容、或条目是链接/文件都拒绝，
/// 防止 discard 递归删掉用户文件（PR #543 审核 P2-1）。
fn empty_session_scaffold(root: &Path) -> Result<Vec<PathBuf>> {
    let mut scaffold = Vec::new();
    for entry in
        fs::read_dir(root).with_context(|| format!("读取会话工作区目录失败：{}", root.display()))?
    {
        let entry = entry?;
        let name = entry.file_name();
        ensure!(
            matches!(name.to_str(), Some("outputs" | "work" | "tmp")),
            "会话工作区已有文件内容，不能回滚删除：{}",
            root.display()
        );
        let meta = fs::symlink_metadata(entry.path())?;
        ensure!(
            meta.is_dir() && !meta.file_type().is_symlink(),
            "会话工作区已有文件内容，不能回滚删除：{}",
            root.display()
        );
        let mut inner = fs::read_dir(entry.path())?;
        ensure!(
            inner.next().is_none(),
            "会话工作区已有文件内容，不能回滚删除：{}",
            root.display()
        );
        scaffold.push(entry.path());
    }
    Ok(scaffold)
}

/// Windows 的 canonicalize 会带 `\\?\` 前缀，与 git 输出的普通路径不一致；
/// 只剥盘符形式，UNC 转回 `\\server\share`。剥后长度达到 MAX_PATH
/// （260，含结尾 NUL）时保留 verbatim 前缀，否则长路径语义丢失、
/// 后续文件操作会失败（issue #462）。
pub(crate) fn canonical_root(path: &Path) -> Result<PathBuf> {
    let canonical = fs::canonicalize(path)?;
    #[cfg(windows)]
    if let Some(text) = canonical.to_str() {
        return Ok(normalize_windows_canonical(text));
    }
    Ok(canonical)
}

#[cfg(windows)]
pub(crate) fn normalize_windows_canonical(text: &str) -> PathBuf {
    // MAX_PATH=260 含结尾 NUL：普通形式须短于 260 个 UTF-16 单元。
    let fits_max_path = |candidate: &str| candidate.encode_utf16().count() < 260;
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        let unc = format!(r"\\{rest}");
        if fits_max_path(&unc) {
            return PathBuf::from(unc);
        }
        return PathBuf::from(text);
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && fits_max_path(rest)
        {
            return PathBuf::from(rest);
        }
    }
    PathBuf::from(text)
}

pub(crate) fn port_open(port: &u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", *port)).is_err()
}

pub(crate) fn find_executable(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|path| path.join(name))
            .find(|path| path.is_file())
    })
}

pub(crate) fn find_any(names: &[&str]) -> Option<PathBuf> {
    names.iter().find_map(|name| find_executable(name))
}
