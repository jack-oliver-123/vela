mod acp;
pub(crate) mod approvals;
pub use approvals::Approval;
pub(crate) use approvals::{content_approval_detail, DecisionSource};
mod agent;
mod archive;
mod bots;
pub mod bridge;
mod catalog;
mod core_context;
mod core_terminal;
mod delivery;
mod prompt;
mod tasks;
pub use delivery::{IntegrationPreflight, PreflightWorkingTree, PreflightWorkingTreeReason};
mod event_log;
mod evidence;
mod jobs;
pub mod kernel;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod mcp;
#[cfg(windows)]
pub mod mcp_pipe;
pub mod mcp_server;
pub mod merge_queue;
mod operations;
mod personal;
mod projection;
pub use personal::{MemorySave, MemoryStatus};
pub mod provider;
mod skills;
pub use skills::{SkillInstallPreview, SkillPreview, SkillStatus};
mod queue;
pub mod scheduler_model;
pub mod scheduler_rehearsal;
mod stdio_rpc;
pub mod task_graph;
#[cfg(windows)]
mod terminal;
#[cfg(any(windows, test))]
mod terminal_frame;
mod turn_lifecycle;
pub(crate) use turn_lifecycle::Active;
pub mod verification_batch;
#[cfg(target_os = "linux")]
use linux as terminal;
#[cfg(windows)]
pub use terminal_frame::TerminalFrame;
pub mod workspace;

use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, OnceLock,
    },
    time::{SystemTime, UNIX_EPOCH},
};
use workspace::Ports;

pub use acp::run_fixture;
pub use agent::run_mock_agent;
pub use evidence::EvidenceEntry;
pub use jobs::{verify, FollowUpDelivery, Work};
pub use mcp::run_fixture as run_mcp_fixture;
pub use terminal::process_alive;
pub const VERSION: &str = env!("VELA_BUILD_VERSION");
pub const BUILD_CHANNEL: &str = env!("VELA_BUILD_CHANNEL");
pub const IS_PREVIEW: bool = cfg!(vela_preview);

pub fn app_name() -> &'static str {
    if IS_PREVIEW {
        "Vela Preview"
    } else {
        "Vela"
    }
}

pub fn data_dir_name() -> &'static str {
    if IS_PREVIEW {
        ".vela-preview"
    } else {
        ".vela"
    }
}

pub fn home() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("VELA_HOME").filter(|value| !value.is_empty()) {
        return Ok(std::path::absolute(path)?);
    }
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    Ok(PathBuf::from(std::env::var_os(variable).context("缺少用户主目录")?).join(data_dir_name()))
}

#[cfg(test)]
mod channel_tests {
    use super::*;

    #[test]
    fn default_channel_paths_match_build_channel() {
        if IS_PREVIEW {
            assert_eq!(app_name(), "Vela Preview");
            assert_eq!(data_dir_name(), ".vela-preview");
        } else {
            assert_eq!(app_name(), "Vela");
            assert_eq!(data_dir_name(), ".vela");
        }
        assert!(!VERSION.is_empty());
        assert!(!VERSION.contains("CARGO_PKG_VERSION"));
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

static PROVIDER_SECRETS: OnceLock<Mutex<BTreeMap<String, Option<String>>>> = OnceLock::new();

fn provider_secrets() -> &'static Mutex<BTreeMap<String, Option<String>>> {
    PROVIDER_SECRETS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

pub(crate) fn cached_provider_secret(provider_id: &str) -> Option<Option<String>> {
    provider_secrets()
        .lock()
        .ok()
        .and_then(|secrets| secrets.get(provider_id).cloned())
}

pub(crate) fn sync_providers_from_host(
    core: &Core,
    providers: Vec<provider::Provider>,
    secrets: Vec<provider::ProviderSecret>,
    default_model: Option<provider::ModelSelection>,
) -> Result<()> {
    // 密钥可能只出现在 secrets 里而 api_key_configured 标志为假，
    // 明文 HTTP 校验必须按实际将缓存的密钥判断，不能只看标志。
    let secret_ids: Vec<&str> = secrets
        .iter()
        .filter(|secret| {
            secret
                .api_key
                .as_deref()
                .is_some_and(|key| !key.trim().is_empty())
        })
        .map(|secret| secret.provider_id.as_str())
        .collect();
    let mut validated = Vec::with_capacity(providers.len());
    for item in &providers {
        let (_, base_url) = provider::model::validate_provider_fields(
            &item.name,
            &item.base_url,
            &item.wire_api,
            item.auth_header.as_deref(),
            &item.extra_headers,
            &item.extra_query,
            &item.extra_body,
        )?;
        provider::model::validate_plain_http_credentials(
            &base_url,
            item.api_key_configured || secret_ids.contains(&item.id.as_str()),
            &item.extra_headers,
            &item.extra_query,
            &item.extra_body,
        )?;
        for model in &item.models {
            anyhow::ensure!(!model.id.trim().is_empty(), "模型 ID 不能为空");
        }
        validated.push(base_url);
    }
    // 先取缓存锁再写库：锁异常时 DB 不变；先替换缓存、提交失败则恢复缓存，
    // 避免新 provider 配旧密钥或 DB 与缓存不一致。
    let mut cache = provider_secrets()
        .lock()
        .map_err(|_| anyhow::anyhow!("提供商密钥缓存锁异常"))?;
    let previous = cache.clone();
    cache.clear();
    for secret in secrets {
        if let Some(key) = secret.api_key.filter(|key| !key.is_empty()) {
            cache.insert(secret.provider_id, Some(key));
        } else {
            cache.insert(secret.provider_id, None);
        }
    }
    let result = (|| -> Result<()> {
        let mut db = core.db()?;
        let tx = db.transaction()?;
        tx.execute("DELETE FROM providers", [])?;
        for (item, base_url) in providers.iter().zip(&validated) {
            tx.execute(
                "INSERT INTO providers(id,name,base_url,wire_api,preset,api_key_configured,auth_header,extra_headers_json,extra_query_json,extra_body_json,send_reasoning,models_json,status,reason,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
                rusqlite::params![
                    item.id,
                    item.name,
                    base_url,
                    item.wire_api,
                    item.preset,
                    item.api_key_configured as i64,
                    item.auth_header,
                    serde_json::to_string(&item.extra_headers)?,
                    serde_json::to_string(&item.extra_query)?,
                    serde_json::to_string(&item.extra_body)?,
                    item.send_reasoning as i64,
                    serde_json::to_string(&item.models)?,
                    item.status,
                    item.reason,
                    now()
                ],
            )?;
        }
        if let Some(selection) = &default_model {
            tx.execute(
                "INSERT INTO app_settings(key,value) VALUES('default_model',?1)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [serde_json::to_string(selection)?],
            )?;
        } else {
            tx.execute("DELETE FROM app_settings WHERE key='default_model'", [])?;
        }
        tx.commit()?;
        Ok(())
    })();
    if result.is_err() {
        *cache = previous;
        return result;
    }
    drop(cache);
    core.changed();
    Ok(())
}
fn id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn json_column<T: serde::de::DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    column: usize,
) -> rusqlite::Result<T> {
    serde_json::from_str(row.get_ref(column)?.as_str()?).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Bot {
    pub id: String,
    pub name: String,
    pub role: String,
    pub model: Option<String>,
    pub permission: String,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BotTask {
    pub bot_id: String,
    pub task_id: String,
    pub repo_id: String,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Repository {
    pub id: String,
    pub name: String,
    pub root: PathBuf,
    pub trusted: Option<String>,
    #[serde(rename = "isGit")]
    pub is_git: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Task {
    pub id: String,
    pub repo: String,
    pub title: String,
    pub state: String,
    pub path: PathBuf,
    pub branch: String,
    pub base: String,
    pub slot: Option<u16>,
    pub ports: Ports,
    pub managed: bool,
    pub engine: String,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub updated: i64,
    pub accepting_prompts: bool,
    #[serde(default)]
    pub accepting_steers: bool,
    pub terminal_open: bool,
}

/// 任务日志用的一行最近活动，由归一化事件流派生（不暴露原始 ACP 报文）。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct TaskActivity {
    pub task: String,
    pub seq: i64,
    pub kind: String,
    pub label: String,
    pub elapsed_ms: i64,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Engine {
    pub id: String,
    pub name: String,
    pub command: Option<PathBuf>,
    pub args: Vec<String>,
    #[serde(skip)]
    pub env: BTreeMap<String, String>,
    pub status: String,
    pub protocol: Option<u64>,
    pub version: Option<String>,
    pub digest: String,
    pub reason: String,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct McpServer {
    pub id: String,
    pub name: String,
    pub command: PathBuf,
    pub args: Vec<String>,
    pub preset: String,
    pub status: String,
    pub protocol: Option<String>,
    pub digest: String,
    pub reason: String,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct McpTemplate {
    pub preset: String,
    pub name: String,
    pub command: Option<PathBuf>,
    pub args: Vec<String>,
    pub note: String,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Event {
    pub seq: i64,
    pub task: String,
    pub kind: String,
    pub data: Value,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PromptDispatchResult {
    Dispatched {
        turn: String,
    },
    PendingApproval {
        #[serde(rename = "reqId")]
        req_id: String,
        #[serde(rename = "ruleName")]
        rule: String,
        reason: String,
    },
    Denied {
        #[serde(rename = "ruleName")]
        rule: String,
        reason: String,
    },
}

#[derive(Debug)]
pub(crate) struct SkillInvalidated(pub String);
impl std::fmt::Display for SkillInvalidated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for SkillInvalidated {}

pub struct Core {
    _lock: File,
    home: PathBuf,
    db: Mutex<Connection>,
    active: Mutex<HashMap<String, Active>>,
    memory_candidates: Mutex<HashMap<(String, String), String>>,
    skill_headers: Mutex<skills::SkillHeaders>,
    // 值带代次 id：stop 只关它捕获的那一代终端，teardown 窗口内
    // 新开的终端代次不同，不会被误关（issue #271）。
    terminals: Mutex<HashMap<String, (String, Arc<terminal::Terminal>)>>,
    revision: AtomicU64,
    workspace_lock: Mutex<()>,
    // 串行化提供商密钥的设置/撤销/待清理重试（issue #470），
    // 避免自动清理与重新设置新密钥并发时误删新密钥。
    provider_key_lock: Mutex<()>,
    // 串行化提供商快照推送（issue #470）：读快照、RPC、待重试标记
    // 更新全程持锁，避免旧快照在新撤销之后落到 WSL 并误清标记。
    provider_sync_lock: Mutex<()>,
    verification_batch: Mutex<()>,
    verification_batch_executing: AtomicBool,
    // 合并队列当前正在集成的 (repo_id, branch)，仅用于快照展示与并发互斥。
    merge_merging: Mutex<Option<(String, String)>>,
}

/// 事件追加的唯一入口在 event_log module（issue #238），此处转发
/// 保持既有调用点不变。
pub(crate) use event_log::append;

fn transition(db: &Connection, task: &str, state: &str, reason: &str) -> Result<()> {
    transition_with_code(db, task, state, reason, "other")
}

fn transition_with_code(
    db: &Connection,
    task: &str,
    state: &str,
    reason: &str,
    code: &str,
) -> Result<()> {
    let prev: String = db.query_row("SELECT state FROM tasks WHERE id=?", [task], |row| {
        row.get(0)
    })?;
    db.execute(
        "UPDATE tasks SET state=?1,updated_at=?2,unread_attention=(?1='NEEDS_YOU') WHERE id=?3",
        params![state, now(), task],
    )?;
    append(
        db,
        task,
        "task.state_changed",
        json!({"prevState":prev,"nextState":state,"reason":reason,"reasonCode":code,"unreadAttention":i32::from(state=="NEEDS_YOU")}),
    )
}

impl Core {
    pub fn open(home: PathBuf) -> Result<Arc<Self>> {
        Self::open_with_probe(home, false)
    }

    pub fn open_with_probe(home: PathBuf, _prefer_profile: bool) -> Result<Arc<Self>> {
        #[cfg(target_os = "linux")]
        linux::native_path(&home)?;
        fs::create_dir_all(&home)?;
        #[cfg(target_os = "linux")]
        for name in ["native.db", "native.lock", "wt"] {
            workspace::safe_path(&home, name)?;
        }
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(home.join("native.lock"))?;
        lock.try_lock().context("Vela 已在运行，请从托盘恢复")?;
        let db = Connection::open(home.join("native.db"))?;
        db.execute_batch(include_str!("../sql/001_init.sql"))?;
        db.execute_batch(include_str!("../sql/002_providers.sql"))?;
        db.execute_batch(include_str!("../sql/003_merge_queue_report.sql"))?;
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('engine_profiles') WHERE name='env_json')", [], |row| row.get::<_, bool>(0))? {
            db.execute("ALTER TABLE engine_profiles ADD COLUMN env_json TEXT NOT NULL DEFAULT '{}'", [])?;
        }
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('engine_profiles') WHERE name='adapter_version')", [], |row| row.get::<_, bool>(0))? {
            db.execute("ALTER TABLE engine_profiles ADD COLUMN adapter_version TEXT", [])?;
        }
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('operator_policies') WHERE name='pattern_syntax')", [], |row| row.get::<_, bool>(0))? {
            db.execute("ALTER TABLE operator_policies ADD COLUMN pattern_syntax INTEGER NOT NULL DEFAULT 0", [])?;
        }
        if !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name='provider_id')",
            [],
            |row| row.get::<_, bool>(0),
        )? {
            db.execute("ALTER TABLE sessions ADD COLUMN provider_id TEXT", [])?;
        }
        if !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('repositories') WHERE name='is_git')",
            [],
            |row| row.get::<_, bool>(0),
        )? {
            db.execute(
                "ALTER TABLE repositories ADD COLUMN is_git INTEGER NOT NULL DEFAULT 1",
                [],
            )?;
        }
        approvals::migrate_legacy_policy_patterns(&db)?;
        // 已删除 Bot 的历史任务补墓碑（issue #476）：据
        // bot.session 事件恢复曾属 Bot 标记。
        bots::backfill_bot_task_tombstones(&db)?;
        db.execute("UPDATE engine_profiles SET status='unverified', reason='缺少已核验的适配器版本，请重新探针' WHERE status='verified' AND adapter_version IS NULL", [])?;
        Self::seed_engine_profiles(&db, &home)?;
        let core = Arc::new(Self {
            _lock: lock,
            home,
            db: Mutex::new(db),
            active: Mutex::default(),
            memory_candidates: Mutex::default(),
            skill_headers: Mutex::default(),
            terminals: Mutex::default(),
            revision: AtomicU64::new(1),
            workspace_lock: Mutex::new(()),
            provider_key_lock: Mutex::new(()),
            provider_sync_lock: Mutex::new(()),
            verification_batch: Mutex::new(()),
            verification_batch_executing: AtomicBool::new(false),
            merge_merging: Mutex::default(),
        });
        core.recover_archives()?;
        let mut db = core.db()?;
        let tx = db.transaction()?;
        approvals::clear_session_grants(&tx)?;
        tx.execute(
            "UPDATE verification_batch SET phase='interrupted' WHERE phase='running'",
            [],
        )?;
        queue::reconcile_unconfirmed(&tx)?;
        let interrupted = tx
            .prepare("SELECT id,engine_id,state FROM tasks WHERE worktree_path IS NOT NULL AND state IN ('WORKING','VERIFYING','NEEDS_YOU')")?
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (task, engine, state) in interrupted {
            let pending = approvals::pending_requests(&tx, Some(&task))?;
            // NEEDS_YOU 也用于验收/审查失败等已结算、等用户处理的停点，
            // 并非进程中断：无待审审批时保留原状态（evidence repair
            // 要求 NEEDS_YOU），只结算队列与 steering 遗留，不发中断
            // 消息、不翻状态。等待批准的 NEEDS_YOU 有待审审批，等待方
            // 已随进程退出，仍按中断恢复（issue #105）。
            let settled_needs_you = state == "NEEDS_YOU" && pending.is_empty();
            let steering = event_log::unresolved_steers(&tx, &task)?;
            for (turn, request) in steering {
                append(
                    &tx,
                    &task,
                    "prompt.steer_rejected",
                    json!({"turnId":turn,"steerId":request,"reason":"进程中断，未收到引擎确认"}),
                )?;
            }
            queue::recover(&tx, &task)?;
            if settled_needs_you {
                continue;
            }
            for (_, data) in pending {
                let request = data["reqId"].as_str().context("审批事件缺少 reqId")?;
                approvals::record_decision(
                    &tx,
                    &task,
                    request,
                    "deny",
                    "timeout",
                    json!({"note":"进程中断"}),
                )?;
            }
            let last_turn = event_log::last_turn_id(&tx, &task)?;
            if engine == kernel::ENGINE_ID {
                append(
                    &tx,
                    &task,
                    "kernel.interrupt",
                    json!({"turnId":last_turn,"kind":"crash_reopen","reason":"上次任务已中断，未重放写入或命令。"}),
                )?;
            }
            append(
                &tx,
                &task,
                "message.delta",
                json!({"role":"system","chunk":"上次任务已中断，未重放写入或命令。","turnId":id()}),
            )?;
            transition(&tx, &task, "READY_FOR_REVIEW", "任务中断")?;
        }
        tx.commit()?;
        drop(db);
        if let Err(error) = core.refresh_skills() {
            eprintln!("技能目录不可用：{error:#}");
        }
        Ok(core)
    }

    fn db(&self) -> Result<MutexGuard<'_, Connection>> {
        self.db.lock().map_err(|_| anyhow::anyhow!("数据库锁异常"))
    }
    fn active(&self) -> Result<MutexGuard<'_, HashMap<String, Active>>> {
        self.active
            .lock()
            .map_err(|_| anyhow::anyhow!("运行时锁异常"))
    }

    fn changed(&self) {
        self.revision.fetch_add(1, Ordering::Release);
    }
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    fn event(&self, task: &str, kind: &str, data: Value) -> Result<()> {
        let db = self.db()?;
        append(&db, task, kind, data)?;
        self.changed();
        Ok(())
    }

    fn state(&self, task: &str, state: &str, reason: &str) -> Result<()> {
        self.state_with_code(task, state, reason, "other")
    }

    fn state_with_code(&self, task: &str, state: &str, reason: &str, code: &str) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        transition_with_code(&tx, task, state, reason, code)?;
        tx.commit()?;
        self.changed();
        Ok(())
    }
}

#[cfg(test)]
mod recovery_tests;
#[cfg(all(test, windows))]
mod tests;
