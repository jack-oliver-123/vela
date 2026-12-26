mod acp;
mod agent;
mod archive;
pub mod bridge;
mod delivery;
pub use delivery::{IntegrationPreflight, PreflightWorkingTree, PreflightWorkingTreeReason};
mod evidence;
mod jobs;
pub mod kernel;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod mcp;
#[cfg(windows)]
pub mod mcp_pipe;
pub mod mcp_server;
mod operations;
mod personal;
pub use personal::{MemorySave, MemoryStatus};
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
pub mod verification_batch;
#[cfg(target_os = "linux")]
use linux as terminal;
#[cfg(windows)]
pub use terminal_frame::TerminalFrame;
pub mod workspace;

use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::oneshot;
use workspace::{git, Config, Ports};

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
pub struct Repository {
    pub id: String,
    pub name: String,
    pub root: PathBuf,
    pub trusted: Option<String>,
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
    pub updated: i64,
    pub accepting_prompts: bool,
    pub terminal_open: bool,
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
pub struct Approval {
    pub task: String,
    pub request: String,
    pub target: String,
    pub rule: String,
    pub reason: String,
    pub session: bool,
    /// 内容详情（预览/哈希/大小）：只驻内存并经桌面命令给 GUI，
    /// 落事件时去掉 preview，避免未批准内容进事件库（issue #95）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

/// 审批内容详情：预览截断、完整内容 SHA-256 与字节数。
pub(crate) fn content_approval_detail(kind: &str, content: &str, sensitive: bool) -> Value {
    const PREVIEW_CHARS: usize = 2000;
    let preview: String = content.chars().take(PREVIEW_CHARS).collect();
    json!({
        "kind": kind,
        "preview": preview,
        "previewTruncated": content.chars().count() > PREVIEW_CHARS,
        "bytes": content.len(),
        "sha256": format!("{:x}", Sha256::digest(content.as_bytes())),
        "sensitive": sensitive,
    })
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

impl Approval {
    /// 会话授权键：带内容哈希时绑定到这一份内容，同目标换内容重新审批；
    /// 旧版按裸 target 落的授权因此不再命中（issue #95）。
    fn grant_target(&self) -> String {
        match self
            .detail
            .as_ref()
            .and_then(|detail| detail["sha256"].as_str())
        {
            Some(hash) => format!("{}#sha256:{hash}", self.target),
            None => self.target.clone(),
        }
    }

    fn request(&self, db: &Connection, kernel: Option<(&str, &str)>) -> Result<()> {
        let options = if self.session {
            vec!["allow_once", "allow_session", "deny"]
        } else {
            vec!["allow_once", "deny"]
        };
        let mut data = json!({"reqId":self.request,"riskLevel":"L2","ruleName":self.rule,"target":self.target,"reason":self.reason,"allowSessionOption":self.session,"options":options});
        if let Some(detail) = &self.detail {
            // 事件只记元数据（哈希/大小/敏感标记），预览不落库。
            let mut meta = detail.clone();
            if let Some(object) = meta.as_object_mut() {
                object.remove("preview");
            }
            data["detail"] = meta;
        }
        if let Some((turn, call)) = kernel {
            data["turnId"] = json!(turn);
            data["callId"] = json!(call);
        }
        append(db, &self.task, "permission.request", data)?;
        transition(db, &self.task, "NEEDS_YOU", "等待批准")
    }
}

struct Pending {
    info: Approval,
    reply: oneshot::Sender<String>,
    kernel_call: Option<String>,
    requested_at: std::time::Instant,
}

#[derive(Clone, Copy)]
enum DecisionSource<'a> {
    Gui,
    BuiltinChat { task: &'a str, turn: &'a str },
    Timeout { task: &'a str, turn: &'a str },
}

#[derive(Default)]
struct Active {
    skills: BTreeMap<String, String>,
    kernel_tool: Option<(String, std::time::Instant)>,
    skill_disclosed: BTreeSet<String>,
    skill_monitor: bool,
    pending_skill: Option<String>,
    memory_warned: [bool; 2],
    idle_state: Option<String>,
    retry: Option<String>,
    turn: String,
    mcp: Option<Arc<Mutex<std::process::Child>>>,
    steering: HashMap<String, String>,
    work: Option<Box<dyn Work>>,
    pending: Option<Pending>,
    queued: queue::FollowUps,
    coalescer: Option<kernel::ChunkCoalescer>,
}

impl Active {
    fn reject_steers(&self, db: &Connection, task: &str, reason: &str) -> Result<()> {
        for request in self.steering.keys() {
            append(
                db,
                task,
                "prompt.steer_rejected",
                json!({"turnId":self.turn,"steerId":request,"reason":reason}),
            )?;
        }
        Ok(())
    }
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
    terminals: Mutex<HashMap<String, terminal::Terminal>>,
    revision: AtomicU64,
    workspace_lock: Mutex<()>,
    verification_batch: Mutex<()>,
    verification_batch_executing: AtomicBool,
}

fn append(db: &Connection, task: &str, kind: &str, data: Value) -> Result<()> {
    db.execute("INSERT INTO events(task_id,session_id,kind,payload_json,created_at) VALUES(?1,'session-'||?1,?2,?3,?4)",params![task,kind,data.to_string(),now()])?;
    Ok(())
}

/// 待审项对外摘要：detail 只带事件里的元数据，缺失时不输出该字段。
pub(crate) fn approval_summary(task: &str, data: &Value) -> Value {
    let mut summary = json!({
        "task":task, "reqId":data["reqId"], "target":data["target"],
        "ruleName":data["ruleName"], "reason":data["reason"]
    });
    if !data["detail"].is_null() {
        summary["detail"] = data["detail"].clone();
    }
    summary
}

// Request IDs may be reused after a decision. Match within a task and only
// subtract decisions newer than the latest request for that ID.
fn pending_requests(db: &Connection, task: Option<&str>) -> Result<Vec<(String, Value)>> {
    let mut stmt = db.prepare(
        "WITH requests AS (
            SELECT task_id, json_extract(payload_json,'$.reqId') AS req, MAX(seq) AS seq
            FROM events WHERE kind='permission.request' AND (?1 IS NULL OR task_id=?1)
            GROUP BY task_id, req
         ), pending AS (
            SELECT seq FROM requests
            EXCEPT
            SELECT r.seq FROM requests r JOIN events d ON d.task_id=r.task_id
            WHERE d.kind='permission.decision' AND d.seq>r.seq
              AND json_extract(d.payload_json,'$.reqId')=r.req
         )
         SELECT task_id,payload_json FROM events WHERE seq IN pending ORDER BY seq",
    )?;
    let rows = stmt.query_map([task], |row| Ok((row.get(0)?, json_column(row, 1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn transition(db: &Connection, task: &str, state: &str, reason: &str) -> Result<()> {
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
        json!({"prevState":prev,"nextState":state,"reason":reason,"unreadAttention":i32::from(state=="NEEDS_YOU")}),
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
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('engine_profiles') WHERE name='env_json')", [], |row| row.get::<_, bool>(0))? {
            db.execute("ALTER TABLE engine_profiles ADD COLUMN env_json TEXT NOT NULL DEFAULT '{}'", [])?;
        }
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('engine_profiles') WHERE name='adapter_version')", [], |row| row.get::<_, bool>(0))? {
            db.execute("ALTER TABLE engine_profiles ADD COLUMN adapter_version TEXT", [])?;
        }
        if !db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('operator_policies') WHERE name='pattern_syntax')", [], |row| row.get::<_, bool>(0))? {
            db.execute("ALTER TABLE operator_policies ADD COLUMN pattern_syntax INTEGER NOT NULL DEFAULT 0", [])?;
        }
        migrate_legacy_policy_patterns(&db)?;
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
            verification_batch: Mutex::new(()),
            verification_batch_executing: AtomicBool::new(false),
        });
        core.recover_archives()?;
        let mut db = core.db()?;
        let tx = db.transaction()?;
        tx.execute("DELETE FROM session_grants", [])?;
        tx.execute(
            "UPDATE verification_batch SET phase='interrupted' WHERE phase='running'",
            [],
        )?;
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
            let pending = pending_requests(&tx, Some(&task))?;
            // NEEDS_YOU 也用于验收/审查失败等已结算、等用户处理的停点，
            // 并非进程中断：无待审审批时保留原状态（evidence repair
            // 要求 NEEDS_YOU），只结算队列与 steering 遗留，不发中断
            // 消息、不翻状态。等待批准的 NEEDS_YOU 有待审审批，等待方
            // 已随进程退出，仍按中断恢复（issue #105）。
            let settled_needs_you = state == "NEEDS_YOU" && pending.is_empty();
            let steering = tx.prepare(
                "SELECT json_extract(payload_json,'$.turnId'),json_extract(payload_json,'$.steerId') FROM events
                 WHERE task_id=?1 AND kind='prompt.steer_requested'
                 EXCEPT SELECT json_extract(payload_json,'$.turnId'),json_extract(payload_json,'$.steerId') FROM events
                 WHERE task_id=?1 AND kind IN ('prompt.steered','prompt.steer_rejected')"
            )?.query_map([&task], |row| Ok((row.get::<_,String>(0)?, row.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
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
                append(
                    &tx,
                    &task,
                    "permission.decision",
                    json!({"reqId":request,"decision":"deny","decidedBy":"timeout","note":"进程中断"}),
                )?;
            }
            let last_turn: Option<String> = tx
                .query_row(
                    "SELECT json_extract(payload_json,'$.turnId') FROM events
                     WHERE task_id=?1 AND json_extract(payload_json,'$.turnId') IS NOT NULL
                     ORDER BY seq DESC LIMIT 1",
                    [&task],
                    |row| row.get(0),
                )
                .optional()?;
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

    pub(crate) fn active_turn(&self, task: &str) -> Option<String> {
        self.active()
            .ok()?
            .get(task)
            .filter(|entry| entry.idle_state.is_none())
            .map(|entry| entry.turn.clone())
    }

    pub(crate) fn external_session(&self, task: &str) -> Result<Option<String>> {
        Ok(self
            .db()?
            .query_row(
                "SELECT external_session_id FROM sessions WHERE task_id=?",
                [task],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    fn prior_transcript(&self, task: &str, turn: &str) -> Result<Vec<(String, String)>> {
        let db = self.db()?;
        let mut stmt = db.prepare(
            "SELECT json_extract(payload_json,'$.role'),json_extract(payload_json,'$.chunk')
             FROM events WHERE task_id=? AND kind='message.delta'
             AND json_extract(payload_json,'$.turnId') IS NOT ?2
             AND json_extract(payload_json,'$.role') IN ('user','agent') ORDER BY seq",
        )?;
        let rows = stmt.query_map([task, turn], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(crate) fn record_usage(
        &self,
        task: &str,
        turn: &str,
        budget: &kernel::TurnBudget,
    ) -> Result<()> {
        let source = if budget.measured {
            "model-jsonl"
        } else {
            "vela-builtin-estimate"
        };
        self.record_usage_with_source(task, turn, budget, source)
    }

    pub(crate) fn record_compact_usage(
        &self,
        task: &str,
        turn: &str,
        budget: &kernel::TurnBudget,
    ) -> Result<()> {
        self.record_usage_with_source(task, turn, budget, "compact-summary")
    }

    fn record_usage_with_source(
        &self,
        task: &str,
        turn: &str,
        budget: &kernel::TurnBudget,
        source: &str,
    ) -> Result<()> {
        let active = self.active()?;
        ensure!(
            active.get(task).is_some_and(|entry| entry.turn == turn),
            "用量轮次已失效"
        );
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let cost = personal::cost(budget)?;
        tx.execute(
            "INSERT INTO usage_ledger(task_id,session_id,engine_id,model_id,fresh_input_tokens,cached_input_tokens,output_tokens,created_at,estimated_cost_usd) VALUES(?1,'session-'||?1,?2,?3,?4,?5,?6,?7,?8)",
            params![task, kernel::ENGINE_ID, source, budget.input - budget.cached, budget.cached, budget.output, now(), cost.unwrap_or_default()],
        )?;
        let mut usage = json!({"turnId":turn,"source":source,"input":budget.input,"cached":budget.cached,"output":budget.output,"estimatedCostUsd":cost});
        if let Some(cache_creation) = budget.cache_creation {
            usage["cacheCreation"] = json!(cache_creation);
        }
        append(&tx, task, "kernel.usage", usage)?;
        tx.commit()?;
        let budget_result = personal::check_budget(&db, task);
        self.changed();
        budget_result
    }

    pub fn kernel_usage_series(&self, task_id: &str) -> Result<Vec<Value>> {
        let db = self.db()?;
        let mut stmt = db.prepare(
            "SELECT json_extract(payload_json,'$.turnId'),
                    json_extract(payload_json,'$.input'),
                    json_extract(payload_json,'$.cached'),
                    json_extract(payload_json,'$.output')
             FROM events WHERE task_id=?1 AND kind='kernel.usage' ORDER BY seq",
        )?;
        let rows = stmt.query_map([task_id], |row| {
            let turn: String = row.get::<_, Option<String>>(0)?.unwrap_or_default();
            let input = row.get::<_, Option<i64>>(1)?.unwrap_or_default().max(0) as u64;
            let cached = row.get::<_, Option<i64>>(2)?.unwrap_or_default().max(0) as u64;
            let output = row.get::<_, Option<i64>>(3)?.unwrap_or_default().max(0) as u64;
            let cache_hit_ratio = if input == 0 {
                0.0
            } else {
                cached as f64 / input as f64
            };
            Ok(json!({
                "turnId": turn,
                "input": input,
                "cached": cached,
                "output": output,
                "cacheHitRatio": cache_hit_ratio
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn workspace_lock(&self) -> Result<MutexGuard<'_, ()>> {
        self.workspace_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("工作区锁异常"))
    }
    /// Try to take `workspace_lock` for up to `wait`; `None` means another
    /// operation (possibly a long git/gh run) still holds it. Used by
    /// interrupt so stop is not starved behind that operation.
    fn workspace_lock_try(&self, wait: Duration) -> Option<MutexGuard<'_, ()>> {
        let deadline = std::time::Instant::now() + wait;
        loop {
            match self.workspace_lock.try_lock() {
                Ok(guard) => return Some(guard),
                Err(std::sync::TryLockError::Poisoned(_)) => return None,
                Err(std::sync::TryLockError::WouldBlock) => {
                    if std::time::Instant::now() >= deadline {
                        return None;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }
    pub(crate) fn memory_warning(
        &self,
        task: &str,
        turn: &str,
        project: bool,
        location: &str,
        bytes: u64,
    ) -> Result<()> {
        let mut active = self.active()?;
        let Some(entry) = active
            .get_mut(task)
            .filter(|entry| entry.turn == turn && entry.idle_state.is_none())
        else {
            return Ok(());
        };
        if entry.memory_warned[usize::from(project)] {
            return Ok(());
        }
        append(
            &*self.db()?,
            task,
            "memory.warning",
            json!({"turnId":turn,"location":location,"bytes":bytes}),
        )?;
        entry.memory_warned[usize::from(project)] = true;
        drop(active);
        self.changed();
        Ok(())
    }
    fn validate_activated(
        &self,
        task: &str,
        snapshot: &BTreeMap<String, String>,
        full: bool,
    ) -> Result<()> {
        for (name, digest) in snapshot {
            if let Err(error) = skills::check_skill(self, task, name, digest, full) {
                return Err(SkillInvalidated(format!("技能 {name} 已失效：{error:#}")).into());
            }
        }
        Ok(())
    }
    /// Revalidate only the active turn's snapshot, if that turn is still live.
    /// Callers that require a live turn check it separately; memory candidates
    /// may be resolved after their turn has ended.
    pub(crate) fn check_turn_skills(&self, task: &str, turn: &str, full: bool) -> Result<()> {
        let snapshot = {
            let active = self.active()?;
            match active.get(task).filter(|entry| entry.turn == turn) {
                Some(entry) if !entry.skills.is_empty() => entry.skills.clone(),
                _ => return Ok(()),
            }
        };
        self.validate_activated(task, &snapshot, full)
    }
    pub(crate) fn activate_skill(
        self: &Arc<Self>,
        task: &str,
        turn: &str,
        name: &str,
        trigger: &str,
    ) -> Result<(String, String)> {
        let status = skills::status_for(self, task, name)?;
        if status
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("授权已失效") || reason.contains("变化"))
        {
            return Err(SkillInvalidated(format!(
                "技能 {name} 已失效：{}",
                status.reason.unwrap_or_default()
            ))
            .into());
        }
        let digest = status.digest.clone().context("技能内容摘要缺失")?;
        let content = skills::check_and_read(self, task, name, &digest).map_err(|error| {
            let reason = error.to_string();
            if reason.contains("授权已失效") || reason.contains("清单") || reason.contains("变化")
            {
                anyhow::Error::new(SkillInvalidated(format!("技能 {name} 已失效：{reason}")))
            } else {
                error
            }
        })?;
        let text = content["text"].as_str().context("技能缺少正文")?.to_owned();
        let mut start_monitor = false;
        {
            let mut active = self.active()?;
            let entry = active
                .get_mut(task)
                .filter(|entry| entry.turn == turn && entry.idle_state.is_none())
                .context("轮次已结束")?;
            if !entry.skills.contains_key(name) {
                append(
                    &*self.db()?,
                    task,
                    "skill.activated",
                    json!({"turnId":turn,"name":name,"digest":digest,"version":status.version,
                        "source":status.source,"trigger":trigger}),
                )?;
                entry.skills.insert(name.to_owned(), digest.clone());
                if !entry.skill_monitor {
                    entry.skill_monitor = true;
                    start_monitor = true;
                }
            }
        }
        self.changed();
        if start_monitor {
            self.start_skill_monitor(task.to_owned(), turn.to_owned());
        }
        Ok((text, digest))
    }
    pub(crate) fn activated_digest(
        &self,
        task: &str,
        turn: &str,
        name: &str,
    ) -> Result<Option<String>> {
        let active = self.active()?;
        Ok(active
            .get(task)
            .filter(|entry| entry.turn == turn && entry.idle_state.is_none())
            .and_then(|entry| entry.skills.get(name).cloned()))
    }
    pub(crate) fn set_skill_disclosed(
        &self,
        task: &str,
        turn: &str,
        names: BTreeSet<String>,
    ) -> Result<()> {
        let mut active = self.active()?;
        if let Some(entry) = active
            .get_mut(task)
            .filter(|entry| entry.turn == turn && entry.idle_state.is_none())
        {
            entry.skill_disclosed = names;
        }
        Ok(())
    }
    pub(crate) fn skill_was_disclosed(&self, task: &str, turn: &str, name: &str) -> Result<bool> {
        Ok(self
            .active()?
            .get(task)
            .filter(|entry| entry.turn == turn && entry.idle_state.is_none())
            .is_some_and(|entry| entry.skill_disclosed.contains(name)))
    }
    pub(crate) fn set_pending_skill(
        &self,
        task: &str,
        turn: &str,
        name: Option<String>,
    ) -> Result<()> {
        let mut active = self.active()?;
        if let Some(entry) = active
            .get_mut(task)
            .filter(|entry| entry.turn == turn && entry.idle_state.is_none())
        {
            entry.pending_skill = name;
        }
        Ok(())
    }
    fn start_skill_monitor(self: &Arc<Self>, task: String, turn: String) {
        let weak = Arc::downgrade(self);
        thread::spawn(move || loop {
            let Some(core) = weak.upgrade() else { break };
            let snapshot = core.active().ok().and_then(|active| {
                active
                    .get(&task)
                    .filter(|entry| entry.turn == turn && !entry.skills.is_empty())
                    .map(|entry| entry.skills.clone())
            });
            let Some(snapshot) = snapshot else { break };
            // Metadata-first: a full rehash runs only when the manifest no
            // longer matches; execution boundaries still validate fully.
            if let Err(error) = core.validate_activated(&task, &snapshot, false) {
                let reason = error
                    .downcast_ref::<SkillInvalidated>()
                    .map(|error| error.0.clone())
                    .unwrap_or_else(|| format!("{error:#}"));
                let _ = core.interrupt_with_kind(&task, Some(&turn), "skill_invalidated", &reason);
                break;
            }
            drop(core);
            thread::sleep(Duration::from_secs(1));
        });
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
        let mut db = self.db()?;
        let tx = db.transaction()?;
        transition(&tx, task, state, reason)?;
        tx.commit()?;
        self.changed();
        Ok(())
    }

    pub fn repositories(&self) -> Result<Vec<Repository>> {
        let db = self.db()?;
        let mut stmt = db.prepare("SELECT id,name,root_path,trusted_config_hash FROM repositories ORDER BY created_at DESC")?;
        let rows = stmt.query_map([], |row| {
            Ok(Repository {
                id: row.get(0)?,
                name: row.get(1)?,
                root: PathBuf::from(row.get::<_, String>(2)?),
                trusted: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn engines(&self) -> Result<Vec<Engine>> {
        let mut engines = vec![Engine {
            id: "mock-acp".into(),
            name: "Vela 模拟引擎".into(),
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
                name: "Vela 自研内核".into(),
                command: None,
                args: vec![],
                env: BTreeMap::new(),
                status: "verified".into(),
                protocol: None,
                version: Some(VERSION.into()),
                digest: "builtin".into(),
                reason: "内置内核：稳定前缀、工具目录与任务工作区工具。".into(),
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

    fn seed_engine_profiles(db: &Connection, home: &Path) -> Result<()> {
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

    fn seed_claude(db: &Connection, node: &Path) -> Result<()> {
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

    fn seed_codex(db: &Connection, home: &Path, node: &Path) -> Result<()> {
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

    fn seed_profile(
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

    fn engine(&self, id: &str) -> Result<Engine> {
        self.engines()?
            .into_iter()
            .find(|engine| engine.id == id)
            .with_context(|| format!("引擎不存在：{id}"))
    }

    fn engine_digest(command: &Path, args: &[String]) -> Result<String> {
        Self::profile_digest("", command, args, &BTreeMap::new())
    }

    fn profile_digest(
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
            linux::native_path(&path)?;
            let mut file = File::open(&path)
                .with_context(|| format!("无法打开程序组件 {}", path.display()))?;
            hash.update(file.metadata()?.len().to_le_bytes());
            std::io::copy(&mut file, &mut hash)?;
        }
        Ok(format!("{:x}", hash.finalize()))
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

    fn mcp(&self, id: &str) -> Result<McpServer> {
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
        let answer = self.request_approval(task, Some(&turn), &request, &target)?;
        let decision = answer.blocking_recv().unwrap_or_else(|_| "deny".into());
        ensure!(
            matches!(decision.as_str(), "allow_once" | "allow_session"),
            "MCP 工具调用被拒绝"
        );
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
                .filter(|entry| entry.turn == turn)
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
            .filter(|entry| entry.turn == turn)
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

    fn repo(&self, repo: &str) -> Result<Repository> {
        self.repositories()?
            .into_iter()
            .find(|entry| entry.id == repo)
            .context("仓库不存在")
    }

    pub fn register(&self, path: &Path) -> Result<String> {
        let root = PathBuf::from(git(path, &["rev-parse", "--show-toplevel"])?);
        #[cfg(target_os = "linux")]
        {
            linux::native_path(&root)?;
            linux::native_path(Path::new(&git(
                &root,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )?))?;
        }
        let environment = if cfg!(windows) { "windows" } else { "wsl" };
        let name = root.file_name().context("无效 Git 目录")?.to_string_lossy();
        let repo: String = self.db()?.query_row("INSERT INTO repositories(id,name,root_path,env_kind,default_base_ref,created_at) VALUES(?1,?2,?3,?4,'HEAD',?5) ON CONFLICT(root_path) DO UPDATE SET name=excluded.name RETURNING id",params![id(),name,root.to_string_lossy(),environment,now()],|row|row.get(0))?;
        self.changed();
        Ok(repo)
    }

    pub fn trust(&self, repo: &str, hash: &str) -> Result<()> {
        let root = self.repo(repo)?.root;
        ensure!(workspace::load(&root)?.1 == hash, "配置已变化，请重新核对");
        self.db()?.execute(
            "UPDATE repositories SET trusted_config_hash=?,trusted_at=? WHERE id=?",
            params![hash, now(), repo],
        )?;
        self.changed();
        Ok(())
    }

    fn trusted(&self, repo: &str) -> Result<Config> {
        let entry = self.repo(repo)?;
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
        let (_, hash) = workspace::load(&entry.root)?;
        Ok((hash, entry.trusted.unwrap_or_default()))
    }

    pub fn start(self: &Arc<Self>, task: &str, work: Box<dyn Work>) -> Result<()> {
        let _guard = self.workspace_lock()?;
        ensure!(self.task(task)?.slot.is_some(), "请先唤醒任务");
        self.start_locked(task, work, id())
    }

    fn start_locked(
        self: &Arc<Self>,
        task: &str,
        mut work: Box<dyn Work>,
        turn: String,
    ) -> Result<()> {
        let mut active = self.active()?;
        ensure!(!active.contains_key(task), "任务正在运行");
        let batch_chunks = work.batch_chunks();
        if let Err(error) = work.begin(self, task, &turn) {
            work.cancel();
            self.state(task, "READY_FOR_REVIEW", "启动失败")?;
            return Err(error);
        }
        active.insert(
            task.to_owned(),
            Active {
                turn,
                work: Some(work),
                coalescer: batch_chunks.then(kernel::ChunkCoalescer::default),
                ..Default::default()
            },
        );
        self.changed();
        Ok(())
    }

    pub fn stop(&self, task: &str) -> Result<()> {
        self.interrupt(task, None, "已停止")
    }

    fn interrupt(&self, task: &str, turn: Option<&str>, reason: &str) -> Result<()> {
        self.interrupt_with_kind(task, turn, "user_stop", reason)
    }

    pub(crate) fn interrupt_with_kind(
        &self,
        task: &str,
        turn: Option<&str>,
        kind: &str,
        reason: &str,
    ) -> Result<()> {
        // Stop must not be starved by a long workspace operation holding
        // `workspace_lock` (e.g. a network push). If the lock is not free
        // promptly, cancel the engine/MCP first — that is the actual
        // stop — then take the lock for the bookkeeping below. Holders
        // are themselves bounded (git/gh deadlines), so the wait ends.
        let mut guard = self.workspace_lock_try(Duration::from_millis(500));
        let mut pre_cancelled_turn: Option<String> = None;
        if guard.is_none() {
            let taken = {
                let mut active = self.active()?;
                match active.get_mut(task) {
                    Some(entry) if turn.is_none_or(|expected| entry.turn == expected) => {
                        pre_cancelled_turn = Some(entry.turn.clone());
                        (entry.work.take(), entry.mcp.take())
                    }
                    _ => (None, None),
                }
            };
            if let Some(child) = taken.1 {
                if let Ok(mut child) = child.lock() {
                    workspace::terminate_and_wait(&mut child, Duration::from_secs(5));
                }
            }
            if let Some(mut work) = taken.0 {
                work.cancel();
            }
            guard = Some(self.workspace_lock()?);
        }
        let guard = guard.expect("workspace lock held");
        let mut active = self.active()?;
        if turn
            .is_some_and(|expected| !active.get(task).is_some_and(|entry| entry.turn == expected))
        {
            return Ok(());
        }
        // The pre-cancelled turn may already have settled and been
        // removed (or replaced by a newer turn) while we waited for the
        // lock; that stop already took effect.
        if let Some(cancelled) = &pre_cancelled_turn {
            match active.get(task) {
                Some(entry) if &entry.turn == cancelled => {}
                _ => return Ok(()),
            }
        }
        let entry = active.get_mut(task).context("任务未运行")?;
        let entry_turn = entry.turn.clone();
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let engine: String =
            tx.query_row("SELECT engine_id FROM tasks WHERE id=?1", [task], |row| {
                row.get(0)
            })?;
        if let Some(chunk) = entry
            .coalescer
            .as_mut()
            .and_then(kernel::ChunkCoalescer::take)
        {
            append(
                &tx,
                task,
                "message.delta",
                json!({"role":"agent","chunk":chunk,"turnId":entry_turn}),
            )?;
        }
        entry.reject_steers(&tx, task, reason)?;
        if let Some(pending) = &entry.pending {
            append(
                &tx,
                task,
                "permission.decision",
                json!({"reqId":pending.info.request,"decision":"deny","decidedBy":"user","note":reason,"rule":pending.info.rule,"reason":reason}),
            )?;
        }
        // Cancellation may win after approval, or during a read with no approval.
        let interrupted = entry
            .kernel_tool
            .as_ref()
            .map(|(id, start)| (id, *start))
            .or_else(|| {
                let pending = entry.pending.as_ref()?;
                Some((pending.kernel_call.as_ref()?, pending.requested_at))
            });
        if let Some((call, started)) = interrupted {
            append(
                &tx,
                task,
                "tool.result",
                json!({
                    "turnId":entry_turn, "callId":call, "status":"failed",
                    "durationMs":started.elapsed().as_millis() as u64,
                    "outputPreview":reason, "truncated":false, "previewTruncated":false
                }),
            )?;
        }
        entry.queued.settle(&tx, task, reason)?;
        if engine == kernel::ENGINE_ID {
            append(
                &tx,
                task,
                "kernel.interrupt",
                json!({"turnId":entry_turn,"kind":kind,"reason":reason}),
            )?;
        }
        append(
            &tx,
            task,
            "message.delta",
            json!({"role":"system","chunk":format!("{reason}。"),"turnId":id()}),
        )?;
        transition(
            &tx,
            task,
            entry.idle_state.as_deref().unwrap_or("READY_FOR_REVIEW"),
            reason,
        )?;
        tx.commit()?;
        drop(db);
        let entry = active.remove(task).context("任务未运行")?;
        drop(active);
        drop(entry.pending);
        self.changed();
        // Release the workspace lock before process teardown: an MCP
        // server ignoring SIGTERM must not keep holding it (and thereby
        // block every other workspace operation) while we wait.
        drop(guard);
        if let Some(child) = entry.mcp {
            if let Ok(mut child) = child.lock() {
                workspace::terminate_and_wait(&mut child, Duration::from_secs(5));
            }
        }
        if let Some(mut work) = entry.work {
            work.cancel();
        }
        self.terminal_close(task, reason)?;
        Ok(())
    }

    pub fn ask(&self, task: &str, request: &str, target: &str) -> Result<String> {
        let answer = self.request_approval(task, None, request, target)?;
        Ok(answer.blocking_recv().unwrap_or_else(|_| "deny".into()))
    }

    pub fn policies(&self) -> Result<Vec<serde_json::Value>> {
        let db = self.db()?;
        let mut stmt = db.prepare("SELECT id,scope,action_pattern,decision,reason FROM operator_policies ORDER BY created_at DESC")?;
        let rows = stmt.query_map([], |row| {
            Ok(json!({
                "id":row.get::<_,String>(0)?,
                "scope":row.get::<_,String>(1)?,
                "pattern":row.get::<_,String>(2)?,
                "decision":row.get::<_,String>(3)?,
                "reason":row.get::<_,String>(4)?
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_policy(&self, pattern: &str, decision: &str, reason: &str) -> Result<String> {
        ensure!(matches!(decision, "Allow" | "Ask" | "Deny"), "无效策略决定");
        ensure!(!pattern.trim().is_empty(), "策略目标不能为空");
        ensure!(!reason.trim().is_empty(), "策略原因不能为空");
        let id = id();
        self.db()?.execute(
            "INSERT INTO operator_policies(id,scope,action_pattern,decision,reason,created_at,pattern_syntax) VALUES(?1,'global',?2,?3,?4,?5,1)",
            params![id, pattern.trim(), decision, reason.trim(), now()],
        )?;
        self.changed();
        Ok(id)
    }

    pub fn remove_policy(&self, id: &str) -> Result<()> {
        let removed = self
            .db()?
            .execute("DELETE FROM operator_policies WHERE id=?", [id])?;
        ensure!(removed == 1, "策略不存在：{id}");
        self.changed();
        Ok(())
    }

    pub(crate) fn request_approval(
        &self,
        task: &str,
        turn: Option<&str>,
        request: &str,
        target: &str,
    ) -> Result<oneshot::Receiver<String>> {
        self.request_approval_inner(task, turn, request, target, None, None, true)
    }

    /// 当前待审项（含内容预览），供桌面审批卡展示；无待审返回 None。
    pub fn pending_approval(&self, task: &str) -> Result<Option<Approval>> {
        Ok(self
            .active()?
            .get(task)
            .and_then(|entry| entry.pending.as_ref())
            .map(|pending| pending.info.clone()))
    }

    #[allow(clippy::too_many_arguments)]
    fn request_approval_inner(
        &self,
        task: &str,
        turn: Option<&str>,
        request: &str,
        target: &str,
        kernel_call: Option<&str>,
        detail: Option<Value>,
        session_allowed: bool,
    ) -> Result<oneshot::Receiver<String>> {
        ensure!(
            !target.trim().is_empty() && !target.contains('\0'),
            "审批目标无效"
        );
        let (reply, answer) = oneshot::channel();
        {
            let mut active = self.active()?;
            ensure!(
                !active.values().any(|entry| entry
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.info.request == request)),
                "审批编号重复"
            );
            let entry = active.get_mut(task).context("任务未运行")?;
            ensure!(entry.idle_state.is_none(), "任务等待派发");
            ensure!(turn.is_none_or(|turn| entry.turn == turn), "审批轮次已失效");
            ensure!(entry.pending.is_none(), "已有待处理审批");
            let mut db = self.db()?;
            let tx = db.transaction()?;
            let policy = matching_policy(&tx, target)?;
            // 不允许会话授权的操作（敏感路径等）不查授权表，
            // 旧版裸 target 授权也不能让它免审（issue #95）。
            let grant_target = match detail.as_ref().and_then(|detail| detail["sha256"].as_str()) {
                Some(hash) => format!("{target}#sha256:{hash}"),
                None => target.to_owned(),
            };
            let granted =
                session_allowed && policy.is_none() && session_granted(&tx, task, &grant_target)?;
            let (rule, decision, reason) = policy.unwrap_or_else(|| {
                (
                    "NATIVE_APPROVAL".into(),
                    "Ask".into(),
                    "需要确认后继续。".into(),
                )
            });
            if granted || decision != "Ask" {
                let choice = if granted {
                    "allow_session"
                } else if decision == "Allow" {
                    "allow_once"
                } else {
                    "deny"
                };
                if choice == "deny" {
                    entry.retry = None;
                }
                if granted {
                    append(
                        &tx,
                        task,
                        "permission.decision",
                        json!({"reqId":request,"decision":choice,"decidedBy":"session_grant","rule":grant_target}),
                    )?;
                } else {
                    policy_decision(&tx, task, request, choice, &rule, &reason)?;
                }
                tx.commit()?;
                self.changed();
                let _ = reply.send(choice.into());
                return Ok(answer);
            }
            let info = Approval {
                task: task.into(),
                request: request.into(),
                target: target.into(),
                session: session_allowed && rule == "NATIVE_APPROVAL",
                rule,
                reason,
                detail,
            };
            info.request(&tx, turn.zip(kernel_call))?;
            tx.commit()?;
            entry.pending = Some(Pending {
                info,
                reply,
                kernel_call: kernel_call.map(str::to_owned),
                requested_at: std::time::Instant::now(),
            });
        }
        self.changed();
        Ok(answer)
    }

    pub fn decide(&self, request: &str, choice: &str) -> Result<()> {
        self.decide_from(request, choice, DecisionSource::Gui)
    }

    pub fn decide_builtin_chat(
        &self,
        task: &str,
        turn: &str,
        request: &str,
        text: &str,
    ) -> Result<()> {
        let choice = match text.trim() {
            "允许这一次" => "allow_once",
            "会话允许" => "allow_session",
            "拒绝" => "deny",
            _ => bail!("无效审批指令"),
        };
        self.decide_from(request, choice, DecisionSource::BuiltinChat { task, turn })
    }

    fn decide_from(&self, request: &str, choice: &str, source: DecisionSource<'_>) -> Result<()> {
        ensure!(
            matches!(choice, "allow_once" | "allow_session" | "deny"),
            "无效审批选项"
        );
        let mut choice = choice;
        let pending = {
            let mut active = self.active()?;
            let Some((task, entry)) = active.iter_mut().find(|(_, entry)| {
                entry
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.info.request == request)
            }) else {
                if matches!(source, DecisionSource::Timeout { .. }) {
                    // A click or cancellation already consumed this request.
                    return Ok(());
                }
                bail!("审批已失效");
            };
            let pending = entry.pending.as_ref().context("审批已失效")?;
            if let DecisionSource::BuiltinChat {
                task: expected,
                turn,
            }
            | DecisionSource::Timeout {
                task: expected,
                turn,
            } = source
            {
                // Builtin-chat text answers stay kernel-only, but a
                // timeout must also settle ACP approvals, whose
                // pending entry has no kernel call; both still have
                // to match the running task and turn exactly.
                let kernel_only = matches!(source, DecisionSource::BuiltinChat { .. });
                ensure!(
                    task == expected
                        && entry.turn == turn
                        && entry.idle_state.is_none()
                        && (!kernel_only || pending.kernel_call.is_some()),
                    "审批已失效"
                );
            }
            let decided_by = match source {
                DecisionSource::Gui => "user",
                DecisionSource::BuiltinChat { .. } => "builtin_harness_user",
                DecisionSource::Timeout { .. } => {
                    ensure!(choice == "deny", "无效审批选项");
                    "timeout"
                }
            };
            let mut db = self.db()?;
            let tx = db.transaction()?;
            let info = &pending.info;
            let policy = matching_policy(&tx, &info.target)?;
            if let Some((rule, _, reason)) = policy
                .as_ref()
                .filter(|(_, decision, _)| decision == "Deny")
            {
                choice = "deny";
                if entry.idle_state.is_some() {
                    append(
                        &tx,
                        task,
                        "permission.decision",
                        json!({"reqId":request,"decision":choice,"decidedBy":"operator_policy","rule":rule,"reason":reason}),
                    )?;
                } else {
                    policy_decision(&tx, task, request, choice, rule, reason)?;
                }
            } else {
                if choice == "allow_session" {
                    ensure!(info.session && policy.is_none(), "此操作不允许会话授权");
                    let grant_target = info.grant_target();
                    tx.execute(
                        "INSERT INTO session_grants(id,session_id,action_pattern,granted_at) VALUES(?1,'session-'||?2,?3,?4)",
                        params![id(), task, grant_target, now()],
                    )?;
                    append(
                        &tx,
                        task,
                        "session_grant.created",
                        json!({"sessionId":format!("session-{task}"),"target":grant_target}),
                    )?;
                }
                let mut data = json!({"reqId":request,"decision":choice,"decidedBy":decided_by});
                if choice == "deny" {
                    data["rule"] = json!(info.rule);
                    data["reason"] = json!(if matches!(source, DecisionSource::Timeout { .. }) {
                        "审批超时"
                    } else {
                        "用户拒绝"
                    });
                }
                append(&tx, task, "permission.decision", data)?;
            }
            let remove = match entry.idle_state.as_deref() {
                Some(previous) if choice == "deny" => {
                    transition(&tx, task, previous, "审批已拒绝")?;
                    Some(task.clone())
                }
                Some(_) => None,
                None => {
                    transition(&tx, task, "WORKING", "审批已处理")?;
                    None
                }
            };
            tx.commit()?;
            if choice == "deny" {
                entry.retry = None;
            }
            let pending = entry.pending.take().context("审批已处理")?;
            if let Some(key) = remove {
                active.remove(&key);
            }
            pending
        };
        self.changed();
        pending
            .reply
            .send(choice.into())
            .map_err(|_| anyhow::anyhow!("审批已记录，但等待方已退出"))
    }

    pub fn prompt(self: &Arc<Self>, task: &str, text: &str) -> Result<()> {
        let _guard = self.workspace_lock()?;
        self.prompt_locked(task, text).map(drop)
    }

    fn check_managed_task_directory(&self, task: &Task) -> Result<()> {
        if task.managed {
            self.check_worktree(task)?;
        }
        Ok(())
    }

    fn prompt_task(&self, task: &str, text: &str) -> Result<Task> {
        ensure!(!text.trim().is_empty(), "消息不能为空");
        personal::check_budget(&*self.db()?, task)?;
        let current = self.task(task)?;
        ensure!(current.slot.is_some(), "请先唤醒任务");
        ensure!(!self.active()?.contains_key(task), "任务正在运行");
        Ok(current)
    }

    fn prompt_locked(self: &Arc<Self>, task: &str, text: &str) -> Result<String> {
        let current = self.prompt_task(task, text)?;
        self.check_managed_task_directory(&current)?;
        let work = self.work_for(&current.engine, text, &current.path)?;
        let turn = id();
        self.state(task, "WORKING", "发送消息")?;
        self.event(
            task,
            "message.delta",
            json!({"role":"user","chunk":text,"turnId":turn}),
        )?;
        self.start_locked(task, work, turn.clone())?;
        Ok(turn)
    }

    pub fn prompt_from_mcp(
        self: &Arc<Self>,
        task: &str,
        text: &str,
    ) -> Result<PromptDispatchResult> {
        self.prompt_with_deadline(task, text, std::time::Duration::from_secs(300))
    }

    fn prompt_with_deadline(
        self: &Arc<Self>,
        task: &str,
        text: &str,
        timeout: std::time::Duration,
    ) -> Result<PromptDispatchResult> {
        let _guard = self.workspace_lock()?;
        let current = self.prompt_task(task, text)?;
        if current.engine == kernel::ENGINE_ID && text.trim_start().starts_with("/skill:") {
            return Ok(PromptDispatchResult::Denied {
                rule: "SKILL_USER_ONLY".into(),
                reason: "请在 Vela 对话中显式调用技能".into(),
            });
        }
        let target = format!("mcp:prompt_send:{task}");
        let mut active = self.active()?;
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let policy = matching_policy(&tx, &target)?;
        // 外部指令每次都要人工确认：不提供会话授权，旧版授权也不再免审，
        // 否则一次批准就变成任意文本直达派发的通道（issue #95）。
        // 用户显式配置的全局 Allow 策略仍按策略放行。
        let (rule, decision, reason) = policy.unwrap_or_else(|| {
            (
                "MCP_PROMPT_APPROVAL".into(),
                "Ask".into(),
                "外部工具请求向任务发送指令，需要人工确认。".into(),
            )
        });
        if decision == "Deny" {
            return Ok(PromptDispatchResult::Denied { rule, reason });
        }
        if decision == "Allow" {
            tx.commit()?;
            drop(db);
            drop(active);
            let turn = self.prompt_locked(task, text)?;
            return Ok(PromptDispatchResult::Dispatched { turn });
        }
        let req_id = id();
        let info = Approval {
            task: task.into(),
            request: req_id.clone(),
            target,
            rule: rule.clone(),
            reason: reason.clone(),
            session: false,
            detail: Some(content_approval_detail("prompt", text, false)),
        };
        info.request(&tx, None)?;
        let (reply, mut answer) = oneshot::channel();
        let core = Arc::downgrade(self);
        let key = task.to_owned();
        let request = req_id.clone();
        let text = text.to_owned();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()?;
        std::thread::Builder::new().spawn(move || {
            let result =
                runtime.block_on(async { tokio::time::timeout(timeout, &mut answer).await });
            match result {
                Ok(Ok(choice)) if choice == "deny" => return,
                Ok(Err(_)) => return,
                _ => (),
            }
            if let Some(core) = core.upgrade() {
                if let Err(error) = core.finish_mcp_prompt(&key, &request, &text, result.is_err()) {
                    eprintln!("MCP 审批收口失败：{error:#}");
                }
            }
        })?;
        tx.commit()?;
        let idle_state = if current.state == "WORKING" {
            "READY_FOR_REVIEW".into()
        } else {
            current.state
        };
        active.insert(
            task.into(),
            Active {
                turn: req_id.clone(),
                idle_state: Some(idle_state),
                pending: Some(Pending {
                    info,
                    reply,
                    kernel_call: None,
                    requested_at: std::time::Instant::now(),
                }),
                ..Default::default()
            },
        );
        self.changed();
        Ok(PromptDispatchResult::PendingApproval {
            req_id,
            rule,
            reason,
        })
    }

    fn finish_mcp_prompt(
        self: &Arc<Self>,
        task: &str,
        request: &str,
        text: &str,
        expired: bool,
    ) -> Result<()> {
        if expired {
            let mut active = self.active()?;
            if let Some(entry) = active.get(task).filter(|entry| {
                entry
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.info.request == request)
            }) {
                let previous = entry.idle_state.as_deref().context("缺少审批前状态")?;
                let mut db = self.db()?;
                let tx = db.transaction()?;
                append(
                    &tx,
                    task,
                    "permission.decision",
                    json!({"reqId":request,"decision":"deny","decidedBy":"timeout","reason":"审批超时"}),
                )?;
                transition(&tx, task, previous, "审批超时")?;
                tx.commit()?;
                active.remove(task);
                self.changed();
                return Ok(());
            }
        }
        let _guard = self.workspace_lock()?;
        let mut active = self.active()?;
        let Some(entry) = active
            .get(task)
            .filter(|entry| entry.turn == request && entry.pending.is_none())
        else {
            return Ok(());
        };
        let previous = entry.idle_state.clone().context("缺少审批前状态")?;
        active.remove(task);
        drop(active);
        if let Err(error) = self.prompt_locked(task, text) {
            let mut db = self.db()?;
            let tx = db.transaction()?;
            append(
                &tx,
                task,
                "message.delta",
                json!({"role":"system","chunk":format!("MCP 指令派发失败：{error:#}"),"turnId":request}),
            )?;
            transition(&tx, task, &previous, "派发失败")?;
            tx.commit()?;
            self.changed();
        }
        Ok(())
    }

    fn work_for(&self, engine_id: &str, text: &str, cwd: &Path) -> Result<Box<dyn Work>> {
        if engine_id == "mock-acp" {
            return Ok(Box::new(agent::Mock::spawn(text.to_owned(), cwd)?));
        }
        if engine_id == kernel::ENGINE_ID {
            return Ok(Box::new(kernel::KernelWork::new(
                text.to_owned(),
                cwd.to_owned(),
            )?));
        }
        let engine = self.engine(engine_id)?;
        ensure!(
            engine.status == "verified",
            "引擎未通过准入探针：{}",
            engine.reason
        );
        let command = engine.command.context("引擎缺少命令")?;
        ensure!(
            Self::profile_digest(engine_id, &command, &engine.args, &engine.env)? == engine.digest,
            "引擎文件已变化，请重新探针"
        );
        let mut work = acp::AcpWork::new(
            command,
            engine.args,
            engine.version.context("缺少已核验的适配器版本")?,
            text.to_owned(),
            cwd.to_owned(),
        );
        work.set_env(engine.env);
        if engine_id == "claude-acp" {
            work.set_profile(acp::claude_profile());
        }
        Ok(Box::new(work))
    }

    pub fn steer(&self, task: &str, text: &str) -> Result<()> {
        ensure!(!text.trim().is_empty(), "消息不能为空");
        let mut active = self.active()?;
        let entry = active.get_mut(task).context("任务未运行")?;
        let work = entry.work.as_mut().context("任务未运行")?;
        let request = id();
        self.event(
            task,
            "prompt.steer_requested",
            json!({"turnId":entry.turn,"steerId":request,"text":text.trim()}),
        )?;
        if let Err(error) = work.steer(&request, text.trim()) {
            self.event(
                task,
                "prompt.steer_rejected",
                json!({"turnId":entry.turn,"steerId":request,"reason":error.to_string()}),
            )?;
            return Err(error);
        }
        entry.steering.insert(request, text.trim().into());
        Ok(())
    }

    fn agent_update(&self, task: &str, turn: &str, message: &Value) -> Result<()> {
        let mut active = self.active()?;
        let entry = active.get_mut(task).context("任务已停止")?;
        ensure!(entry.turn == turn, "回复轮次已失效");
        match message["type"].as_str() {
            Some("chunk") => {
                let text = message["text"].as_str().context("缺少消息内容")?;
                if let Some(coalescer) = entry.coalescer.as_mut() {
                    if let Some(chunk) = coalescer.push(text) {
                        self.event(
                            task,
                            "message.delta",
                            json!({"role":"agent","chunk":chunk,"turnId":turn}),
                        )?;
                    }
                } else {
                    self.event(
                        task,
                        "message.delta",
                        json!({"role":"agent","chunk":text,"turnId":turn}),
                    )?;
                }
            }
            Some("steered") => {
                if let Some(chunk) = entry
                    .coalescer
                    .as_mut()
                    .and_then(kernel::ChunkCoalescer::take)
                {
                    self.event(
                        task,
                        "message.delta",
                        json!({"role":"agent","chunk":chunk,"turnId":turn}),
                    )?;
                }
                let request = message["steerId"].as_str().context("缺少插话编号")?;
                if let Some(text) = entry.steering.get(request) {
                    self.event(
                        task,
                        "prompt.steered",
                        json!({"turnId":turn,"steerId":request,"text":text}),
                    )?;
                    entry.steering.remove(request);
                }
            }
            _ => bail!("未知引擎事件"),
        }
        Ok(())
    }

    pub(crate) fn flush_agent_chunks(&self, task: &str, turn: &str) -> Result<()> {
        let mut active = self.active()?;
        let Some(entry) = active
            .get_mut(task)
            .filter(|entry| entry.turn == turn && entry.coalescer.is_some())
        else {
            return Ok(());
        };
        let Some(chunk) = entry
            .coalescer
            .as_mut()
            .and_then(kernel::ChunkCoalescer::take)
        else {
            return Ok(());
        };
        self.event(
            task,
            "message.delta",
            json!({"role":"agent","chunk":chunk,"turnId":turn}),
        )
    }

    pub fn queue(&self, task: &str, text: &str) -> Result<()> {
        ensure!(!text.trim().is_empty(), "消息不能为空");
        let mut active = self.active()?;
        let entry = active.get_mut(task).context("任务未运行")?;
        ensure!(
            entry
                .work
                .as_ref()
                .is_some_and(|work| work.accepts_follow_up()),
            "当前执行不支持排队"
        );
        entry.queued.push(self, task, text.trim())
    }

    /// Confirm that a dispatching queued prompt was actually transmitted to
    /// the engine, so it may be recorded as a sent user message. Workers
    /// whose `follow_up` only hands the prompt to a local channel call this
    /// at the real transmission point (ACP: after `session/prompt` is
    /// written; kernel: once the turn request is assembled for the model).
    /// A stale turn, a stopped task, or an already settled prompt is a
    /// no-op, so a late confirmation never resurrects a settled prompt.
    pub(crate) fn confirm_prompt_delivery(&self, task: &str, turn: &str) -> Result<()> {
        let mut active = self.active()?;
        let Some(entry) = active
            .get_mut(task)
            .filter(|entry| entry.turn == turn && entry.idle_state.is_none())
        else {
            return Ok(());
        };
        entry.queued.confirm(self, task, turn)
    }

    fn complete(self: &Arc<Self>, task: &str, turn: &str) -> Result<Option<String>> {
        let _guard = self.workspace_lock()?;
        let mut active = self.active()?;
        let entry = active.get_mut(task).context("任务已停止")?;
        ensure!(entry.turn == turn, "完成事件轮次已失效");
        ensure!(entry.pending.is_none(), "审批未结算");
        ensure!(entry.mcp.is_none(), "MCP 尚未结束");
        self.validate_activated(task, &entry.skills, true)?;
        if let Some(chunk) = entry
            .coalescer
            .as_mut()
            .and_then(kernel::ChunkCoalescer::take)
        {
            let db = self.db()?;
            append(
                &db,
                task,
                "message.delta",
                json!({"role":"agent","chunk":chunk,"turnId":turn}),
            )?;
        }
        if !entry.steering.is_empty() {
            let db = self.db()?;
            entry.reject_steers(&db, task, "当前轮已结束，未收到引擎确认")?;
            entry.steering.clear();
        }
        if let Some(next) = entry
            .queued
            .dispatch(self, task, entry.work.as_deref_mut())?
        {
            entry.skills.clear();
            entry.skill_disclosed.clear();
            entry.skill_monitor = false;
            entry.pending_skill = None;
            entry.memory_warned = [false; 2];
            entry.turn = next;
            return Ok(Some(entry.turn.clone()));
        }
        self.state(task, "READY_FOR_REVIEW", "回复完成")?;
        let retry = entry.retry.take();
        let work = active.remove(task).and_then(|entry| entry.work);
        drop(active);
        if let Some(mut work) = work {
            work.cancel();
        }
        if let Some(tier) = retry {
            let core = self.clone();
            let key = task.to_owned();
            std::thread::spawn(move || {
                if let Err(error) = verify(core.clone(), key.clone(), tier) {
                    if let Err(record) =
                        core.event(&key, "verify.error", json!({"reason":error.to_string()}))
                    {
                        eprintln!("无法记录复验失败：{record}");
                    }
                }
            });
        }
        Ok(None)
    }

    pub fn cancel(&self, task: &str) -> Result<()> {
        self.interrupt_with_kind(task, None, "user_cancel", "已取消")
    }

    pub fn diff(&self, task: &str) -> Result<String> {
        let entry = self.task(task)?;
        workspace::diff(&entry.path, &entry.base)
    }

    pub fn tasks(&self) -> Result<Vec<Task>> {
        let active = self.active()?;
        let terminals = self
            .terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?;
        let db = self.db()?;
        let mut stmt = db.prepare("SELECT id,repo_id,title,state,worktree_path,branch_name,base_ref,slot,ports_json,owns_worktree,engine_id,updated_at FROM tasks WHERE worktree_path IS NOT NULL ORDER BY updated_at DESC")?;
        let rows = stmt.query_map([], |row| {
            let key: String = row.get(0)?;
            let terminal_open = terminals.contains_key(&key);
            let accepting_prompts = active
                .get(&key)
                .and_then(|entry| entry.work.as_ref())
                .is_some_and(|work| work.accepts_follow_up());
            Ok((
                Task {
                    id: key,
                    repo: row.get(1)?,
                    title: row.get(2)?,
                    state: row.get(3)?,
                    path: PathBuf::from(row.get::<_, String>(4)?),
                    branch: row.get(5)?,
                    base: row.get(6)?,
                    slot: row.get(7)?,
                    ports: Ports::new(),
                    managed: row.get(9)?,
                    engine: row.get(10)?,
                    updated: row.get(11)?,
                    accepting_prompts,
                    terminal_open,
                },
                row.get::<_, String>(8)?,
            ))
        })?;
        rows.map(|row| {
            let (mut task, ports) = row?;
            task.ports = serde_json::from_str(&ports)?;
            Ok(task)
        })
        .collect()
    }

    pub fn task(&self, key: &str) -> Result<Task> {
        self.tasks()?
            .into_iter()
            .find(|task| task.id == key)
            .context("任务不存在或已归档")
    }

    pub fn events(&self, task: &str, cursor: i64) -> Result<Vec<Event>> {
        self.event_page(task, cursor, -1)
    }

    /// One bounded page of events for the desktop frontend (issue #143):
    /// opening a long task must not move its whole history over IPC in a
    /// single reply. The limit is clamped so no caller can ask for an
    /// unbounded page; callers page with the last returned seq as cursor.
    pub fn events_page(&self, task: &str, cursor: i64, limit: i64) -> Result<Vec<Event>> {
        self.event_page(task, cursor, limit.clamp(1, 5_000))
    }

    fn event_page(&self, task: &str, cursor: i64, limit: i64) -> Result<Vec<Event>> {
        Self::query_events(&*self.db()?, task, cursor, limit)
    }

    fn query_events(db: &Connection, task: &str, cursor: i64, limit: i64) -> Result<Vec<Event>> {
        let mut stmt = db.prepare(
            "SELECT seq,kind,payload_json FROM events WHERE task_id=? AND seq>? ORDER BY seq LIMIT ?",
        )?;
        let mut rows = stmt.query(params![task, cursor, limit])?;
        let mut result = vec![];
        while let Some(row) = rows.next()? {
            result.push(Event {
                seq: row.get(0)?,
                task: task.to_string(),
                kind: row.get(1)?,
                data: serde_json::from_str(row.get_ref(2)?.as_str()?)?,
            });
        }
        Ok(result)
    }

    pub fn create(&self, repo: &str, title: &str, managed: bool) -> Result<String> {
        self.create_with_engine(repo, title, managed, None)
    }

    pub fn create_with_engine(
        &self,
        repo: &str,
        title: &str,
        managed: bool,
        requested: Option<&str>,
    ) -> Result<String> {
        let guard = self.workspace_lock()?;
        self.create_with_engine_locked(&guard, repo, title, managed, requested)
    }

    fn create_with_engine_locked(
        &self,
        guard: &MutexGuard<'_, ()>,
        repo: &str,
        title: &str,
        managed: bool,
        requested: Option<&str>,
    ) -> Result<String> {
        self.create_at_branch_locked(guard, repo, title, managed, requested, None)
    }

    pub fn local_branch_refs(&self, repo: &str) -> Result<Vec<String>> {
        workspace::local_branch_refs(&self.repo(repo)?.root)
    }

    pub fn create_at_branch(
        &self,
        repo: &str,
        title: &str,
        managed: bool,
        requested: Option<&str>,
        base_ref: &str,
    ) -> Result<String> {
        let guard = self.workspace_lock()?;
        self.create_at_branch_locked(&guard, repo, title, managed, requested, Some(base_ref))
    }

    fn create_at_branch_locked(
        &self,
        _guard: &MutexGuard<'_, ()>,
        repo: &str,
        title: &str,
        managed: bool,
        requested: Option<&str>,
        base_ref: Option<&str>,
    ) -> Result<String> {
        ensure!(!title.trim().is_empty(), "任务标题不能为空");
        let engine = match requested {
            Some(id) => {
                let engine = self.engine(id)?;
                ensure!(
                    engine.status == "verified",
                    "引擎未通过准入探针：{}（{}）{}",
                    engine.id,
                    engine.status,
                    engine.reason
                );
                if let Some(command) = &engine.command {
                    ensure!(
                        Self::profile_digest(id, command, &engine.args, &engine.env)?
                            == engine.digest,
                        "引擎文件已变化，请重新探针"
                    );
                }
                engine.id
            }
            None => agent::engine()?,
        };
        let root = self.repo(repo)?.root;
        let config = if managed {
            self.trusted(repo)?
        } else {
            Config::default()
        };
        let base = workspace::worktree_base(&root, managed, base_ref)?;
        let (slot, ports) = self.allocate(&config)?;
        let key = id()[..8].to_owned();
        let (path, branch, mode, exec) = if managed {
            let target = workspace::safe_path(&self.home, &format!("wt/{key}"))?;
            ensure!(
                !target.try_exists()? && target.to_string_lossy().len() < 100,
                "工作树路径过长或已存在"
            );
            fs::create_dir_all(target.parent().unwrap())?;
            let branch = format!("vela/task-{key}");
            // 分支名带随机 key，预先存在说明撞名或上次残留：不接管
            // 也不删除不属于本次创建的分支，直接报错让用户重试
            // （issue #169 的清理只删本次新建的分支）。
            ensure!(
                !workspace::local_branch_refs(&root)?.contains(&format!("refs/heads/{branch}")),
                "任务分支已存在：{branch}，请重试"
            );
            if let Err(error) = git(
                &root,
                &[
                    "worktree",
                    "add",
                    "-b",
                    &branch,
                    &target.to_string_lossy(),
                    &base,
                ],
            ) {
                // add 部分失败也可能已建分支/登记工作树，同样清理。
                return Err(Self::with_create_cleanup(error, &root, &target, &branch));
            }
            (target, branch, "agents", "worktree")
        } else {
            let branch = git(&root, &["branch", "--show-current"])?;
            (root.clone(), branch, "vela", "local")
        };
        let result = (|| -> Result<()> {
            // prepare 跳过的 copyFiles/sharedDirectories 必须可见
            // （issue #168）：清单随任务创建同事务写成事件，前端
            // transcript 渲染为系统行，只带路径与原因不带内容。
            let skipped = if managed {
                config.prepare(&root, &path)?
            } else {
                Vec::new()
            };
            let mut db = self.db()?;
            let tx = db.transaction()?;
            tx.execute("INSERT INTO tasks(id,repo_id,mode,exec_mode,sandbox_tier,engine_id,title,branch_name,base_ref,worktree_path,owns_worktree,slot,ports_json,state,created_at,updated_at) VALUES(?1,?2,?3,?4,'workspaceWrite',?5,?6,?7,?8,?9,?10,?11,?12,'WORKING',?13,?13)",params![key,repo,mode,exec,engine,title,branch,base,path.to_string_lossy(),managed,slot,serde_json::to_string(&ports)?,now()])?;
            tx.execute("INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES('session-'||?1,?1,?2,?3)",params![key,engine,now()])?;
            if !skipped.is_empty() {
                append(
                    &tx,
                    &key,
                    "worktree.prepare_skipped",
                    json!({"skipped": skipped
                        .iter()
                        .map(|skip| json!({
                            "kind": skip.kind,
                            "path": skip.path,
                            "reason": skip.reason,
                        }))
                        .collect::<Vec<_>>()}),
                )?;
            }
            tx.commit()?;
            Ok(())
        })();
        if let Err(error) = result {
            if managed {
                return Err(Self::with_create_cleanup(error, &root, &path, &branch));
            }
            return Err(error);
        }
        self.changed();
        Ok(key)
    }

    /// 创建失败后清理本次新建的工作树与分支，保留原始错误
    /// （issue #169）。清理本身失败时把残留位置与原因附在原始
    /// 错误之后，不再像旧代码那样用清理错误掩盖原始错误。
    fn with_create_cleanup(
        error: anyhow::Error,
        root: &Path,
        path: &Path,
        branch: &str,
    ) -> anyhow::Error {
        let failures = Self::cleanup_failed_create(root, path, branch);
        if failures.is_empty() {
            return error;
        }
        let message = format!(
            "创建失败：{error:#}；残留清理未完成（工作树 {}、分支 {branch}）：{}",
            path.display(),
            failures.join("；")
        );
        error.context(message)
    }

    fn cleanup_failed_create(root: &Path, path: &Path, branch: &str) -> Vec<String> {
        let mut failures = Vec::new();
        // prepare 可能已复制未跟踪文件（如 .env.local），普通
        // `worktree remove` 必被拒绝，必须 --force；目录已被手动
        // 删除时 --force 同样能清掉登记。
        if let Err(error) = git(
            root,
            &["worktree", "remove", "--force", &path.to_string_lossy()],
        ) {
            // add 部分失败可能留下未登记的残缺目录：目标路径创建前
            // 已确认不存在，只删这个目录本身（链接只删链接），再
            // 重试 --force 清登记；重试失败由下面的分支删除结果
            // 兜底报告（登记仍在则分支删不掉）。
            match path.symlink_metadata() {
                Ok(meta) => {
                    let removed = if workspace::linked(&meta) {
                        fs::remove_dir(path).or_else(|_| fs::remove_file(path))
                    } else {
                        fs::remove_dir_all(path)
                    };
                    match removed {
                        Ok(()) => {
                            let _ = git(
                                root,
                                &["worktree", "remove", "--force", &path.to_string_lossy()],
                            );
                        }
                        Err(remove_error) => failures.push(format!(
                            "强制移除工作树失败：{error:#}；删除残留目录也失败：{remove_error}"
                        )),
                    }
                }
                Err(metadata_error) if metadata_error.kind() == std::io::ErrorKind::NotFound => {
                    failures.push(format!("强制移除工作树失败：{error:#}"));
                }
                Err(metadata_error) => failures.push(format!(
                    "强制移除工作树失败：{error:#}；无法确认残留目录状态：{metadata_error}"
                )),
            }
        }
        // 分支是本次创建新建的（创建前已确认不存在），失败即删除，
        // 不留孤儿分支；add 在建分支前失败则无分支可删，跳过。
        match workspace::local_branch_refs(root) {
            Ok(refs) if refs.contains(&format!("refs/heads/{branch}")) => {
                if let Err(error) = git(root, &["branch", "-D", branch]) {
                    failures.push(format!("删除新建分支失败：{error:#}"));
                }
            }
            Ok(_) => {}
            Err(error) => failures.push(format!("确认新建分支状态失败：{error:#}")),
        }
        failures
    }

    fn allocate(&self, config: &Config) -> Result<(u16, Ports)> {
        let tasks = self.tasks()?;
        let slot = (0..1000)
            .find(|slot| !tasks.iter().any(|task| task.slot == Some(*slot)))
            .context("无可用槽位")?;
        let reserved = tasks
            .iter()
            .flat_map(|task| task.ports.values().copied())
            .collect();
        Ok((slot, config.allocate(slot, reserved)?))
    }

    fn check_worktree(&self, task: &Task) -> Result<()> {
        ensure!(task.managed, "仅支持受管工作树");
        ensure!(task.path.try_exists()?, "工作树目录已丢失");
        ensure!(
            task.path == self.home.join("wt").join(&task.id)
                && !workspace::linked(&task.path.symlink_metadata()?),
            "无法确认工作树归属"
        );
        let root = self.repo(&task.repo)?.root;
        let common = |path: &Path| {
            git(
                path,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
        };
        ensure!(common(&task.path)? == common(&root)?, "工作树仓库已变更");
        ensure!(
            git(&task.path, &["branch", "--show-current"])? == task.branch,
            "工作树分支已变更"
        );
        Ok(())
    }

    pub fn sleep(&self, key: &str) -> Result<()> {
        let _guard = self.workspace_lock()?;
        let task = self.task(key)?;
        ensure!(!self.active()?.contains_key(key), "请先停止任务");
        ensure!(
            !self
                .terminals
                .lock()
                .map_err(|_| anyhow::anyhow!("终端锁异常"))?
                .contains_key(key),
            "请先关闭终端"
        );
        ensure!(task.state != "SLEEPING_DONE", "任务已休眠或归档");
        ensure!(
            !task.ports.values().any(port_open),
            "任务端口仍被占用，未休眠"
        );
        self.check_worktree(&task)?;
        let mut db = self.db()?;
        let tx = db.transaction()?;
        transition(&tx, key, "SLEEPING_DONE", "已休眠")?;
        tx.execute(
            "UPDATE tasks SET slot=NULL,ports_json='{}' WHERE id=?",
            [key],
        )?;
        tx.commit()?;
        self.changed();
        Ok(())
    }

    pub fn wake(&self, key: &str) -> Result<()> {
        let _guard = self.workspace_lock()?;
        let task = self.task(key)?;
        ensure!(
            task.state == "SLEEPING_DONE" && task.slot.is_none(),
            "任务不可唤醒"
        );
        ensure!(!self.active()?.contains_key(key), "任务正在运行");
        self.check_worktree(&task)?;
        let config = self.trusted(&task.repo)?;
        let (slot, ports) = self.allocate(&config)?;
        let mut db = self.db()?;
        let tx = db.transaction()?;
        transition(&tx, key, "READY_FOR_REVIEW", "已唤醒")?;
        tx.execute(
            "UPDATE tasks SET slot=?,ports_json=? WHERE id=?",
            params![slot, serde_json::to_string(&ports)?, key],
        )?;
        tx.commit()?;
        self.changed();
        Ok(())
    }

    fn commit_task(&self, key: &str) -> Result<Task> {
        self.commit_task_with_config(key).map(|(task, _)| task)
    }

    fn commit_task_with_config(&self, key: &str) -> Result<(Task, Config)> {
        let task = self.task(key)?;
        ensure!(
            task.slot.is_some() && !self.active()?.contains_key(key) && !task.terminal_open,
            "请先唤醒任务、停止执行并关闭终端"
        );
        self.check_worktree(&task)?;
        let config = self.trusted(&task.repo)?;
        ensure!(
            task.branch == format!("vela/task-{key}"),
            "只允许提交受管任务分支"
        );
        Ok((task, config))
    }

    pub fn preview_commit(&self, key: &str) -> Result<workspace::CommitPreview> {
        let _guard = self.workspace_lock()?;
        workspace::preview_commit(&self.commit_task(key)?)
    }

    pub fn commit(&self, preview: &workspace::CommitPreview, message: &str) -> Result<String> {
        let _guard = self.workspace_lock()?;
        let task = self.commit_task(&preview.task)?;
        ensure!(!message.trim().is_empty(), "请输入提交说明");
        let oid = workspace::commit(&task, preview, message.trim())?;
        self.event(
            &task.id,
            "git.committed",
            json!({"commit":oid,"branch":task.branch}),
        )
        .with_context(|| format!("已提交 {oid}，写入审计记录失败"))?;
        Ok(oid)
    }

    fn check_checkpoint_worktree(&self, task: &Task) -> Result<()> {
        if task.managed {
            return self.check_worktree(task);
        }
        let root = self.repo(&task.repo)?.root;
        ensure!(
            task.path == root
                && task
                    .path
                    .symlink_metadata()
                    .is_ok_and(|meta| { meta.is_dir() && !workspace::linked(&meta) })
                && Path::new(&git(&task.path, &["rev-parse", "--show-toplevel"])?) == root,
            "无法确认本地工作区归属"
        );
        ensure!(
            !task.branch.is_empty()
                && git(&task.path, &["branch", "--show-current"])? == task.branch,
            "本地工作区分支已变更或处于游离状态"
        );
        Ok(())
    }

    pub fn checkpoint(&self, key: &str, restore: bool) -> Result<String> {
        let _guard = self.workspace_lock()?;
        let task = self.task(key)?;
        ensure!(!self.active()?.contains_key(key), "运行中的工作区不可变更");
        // 与 sleep/archive 一致拒绝终端打开时操作（issue #137）：
        // terminal_write 不持 workspace_lock，终端可在快照 add/write-tree
        // 与回滚 read-tree -m -u 期间并发写，造成快照撕裂或覆盖未入
        // 快照的改动。终端注册同样需要 workspace_lock，持锁期间不会有
        // 新终端插入。
        ensure!(
            !self
                .terminals
                .lock()
                .map_err(|_| anyhow::anyhow!("终端锁异常"))?
                .contains_key(key),
            "请先关闭终端"
        );
        ensure!(task.slot.is_some(), "请先唤醒任务");
        self.check_checkpoint_worktree(&task)?;
        self.trusted(&task.repo)?;
        let last: Option<String> = self
            .db()?
            .query_row(
                "SELECT git_ref FROM checkpoints WHERE task_id=? ORDER BY turn_index DESC LIMIT 1",
                [key],
                |row| row.get(0),
            )
            .optional()?;
        let restore_from = if restore {
            let last = last.context("没有检查点")?;
            workspace::check_checkpoint_restore(&task.path, &last)?;
            Some(last)
        } else {
            None
        };
        let turn: i64 = self.db()?.query_row(
            "SELECT COUNT(*)+1 FROM checkpoints WHERE task_id=?",
            [key],
            |row| row.get(0),
        )?;
        // 引用带唯一 id（issue #137）：只用 turn 时，DB 登记失败后重试
        // 会复用同一 turn/ref，静默覆盖未登记的安全快照。唯一引用让
        // 孤儿快照原样保留，重试另建新引用；workspace::checkpoint 的
        // update-ref 旧值守卫再兜底拒绝覆盖任何已有引用。
        let checkpoint = id();
        let reference = format!("refs/vela/checkpoints/{key}/{turn}-{checkpoint}");
        workspace::checkpoint(&task.path, &reference, false)?;
        let registered = (|| -> Result<()> {
            let mut db = self.db()?;
            let tx = db.transaction()?;
            append(
                &tx,
                key,
                "checkpoint.created",
                json!({"checkpointId":checkpoint,"gitRef":reference,"turnIndex":turn}),
            )?;
            tx.execute("INSERT INTO checkpoints(id,task_id,turn_index,git_ref,event_seq,created_at) VALUES(?,?,?,?,?,?)",params![checkpoint,key,turn,reference,tx.last_insert_rowid(),now()])?;
            tx.commit()?;
            Ok(())
        })();
        registered.with_context(|| {
            format!("检查点快照已保留在 {reference}，但登记失败；重试会创建新快照，不会覆盖它")
        })?;
        self.changed();
        if let Some(last) = restore_from {
            self.check_checkpoint_worktree(&task)?;
            workspace::checkpoint(&task.path, &last, true)?;
        }
        Ok(reference)
    }

    #[cfg(windows)]
    pub fn terminal_open(self: &Arc<Self>, key: &str, rows: u16, cols: u16) -> Result<u32> {
        // 先在锁内校验，再在锁外打开终端：helper 启动可能挂起，持
        // workspace_lock 与 terminals 锁等待会楔死 stop/archive 等操作。
        let task = {
            let _guard = self.workspace_lock()?;
            let task = self.task(key)?;
            ensure!(task.slot.is_some(), "请先唤醒任务");
            ensure!(
                !task.path.as_os_str().is_empty() && task.path.is_dir(),
                "任务目录不可用"
            );
            if task.managed {
                self.check_worktree(&task)?;
            }
            let terminals = self
                .terminals
                .lock()
                .map_err(|_| anyhow::anyhow!("终端锁异常"))?;
            ensure!(!terminals.contains_key(key), "终端已打开");
            task
        };
        let terminal = terminal::Terminal::open(self, &task, rows, cols)?;
        let pid = terminal.pid();
        // 打开期间任务可能被归档/休眠，或并发打开已先插入；复查不通过
        // 时直接返回，terminal 由 Drop 回收，不留孤儿进程。
        let _guard = self.workspace_lock()?;
        let current = self.task(key)?;
        ensure!(current.slot.is_some(), "请先唤醒任务");
        let mut terminals = self
            .terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?;
        ensure!(!terminals.contains_key(key), "终端已打开");
        self.event(
            key,
            "terminal.opened",
            json!({"pid":pid,"rows":rows,"cols":cols}),
        )?;
        terminals.insert(key.to_owned(), terminal);
        drop(terminals);
        self.changed();
        Ok(pid)
    }

    #[cfg(windows)]
    pub fn terminal_write(&self, key: &str, bytes: &[u8]) -> Result<()> {
        self.terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .get(key)
            .context("终端未打开")?
            .write(bytes)
    }

    #[cfg(windows)]
    pub fn terminal_resize(&self, key: &str, rows: u16, cols: u16) -> Result<()> {
        self.terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .get(key)
            .context("终端未打开")?
            .resize(rows, cols)
    }

    #[cfg(windows)]
    pub fn terminal_snapshot(&self, key: &str) -> Result<String> {
        self.terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .get(key)
            .context("终端未打开")?
            .snapshot()
    }

    #[cfg(windows)]
    pub fn terminal_frame(&self, key: &str) -> Result<Option<TerminalFrame>> {
        self.terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .get(key)
            .context("终端未打开")?
            .frame()
    }

    #[cfg(windows)]
    pub fn terminal_size(&self, key: &str) -> Result<(u16, u16)> {
        self.terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .get(key)
            .context("终端未打开")?
            .size()
    }

    #[cfg(target_os = "linux")]
    pub fn terminal_close(&self, _key: &str, _reason: &str) -> Result<bool> {
        Ok(false)
    }

    #[cfg(windows)]
    pub fn terminal_close(&self, key: &str, reason: &str) -> Result<bool> {
        let terminal = self
            .terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .remove(key);
        let Some(terminal) = terminal else {
            return Ok(false);
        };
        let pid = terminal.pid();
        terminal.close();
        self.event(key, "terminal.closed", json!({"pid":pid,"reason":reason}))?;
        self.changed();
        Ok(true)
    }
}

fn port_open(port: &u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", *port)).is_err()
}

fn session_granted(db: &Connection, task: &str, target: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_grants WHERE session_id='session-'||?1 AND action_pattern=?2)",
        params![task, target], |row| row.get(0),
    )?)
}

/// 策略 pattern 语法（pattern_syntax=1）：`*` 匹配任意长度字符，`?` 匹配单个字符，
/// `\` 转义下一个字符为字面量；其余字符（含 `%`、`_`）都是字面量，匹配大小写敏感。
/// 不再用 SQL LIKE：LIKE 的 `%`/`_` 通配与 ASCII 大小写不敏感会让 Allow 被意外放大，
/// 而界面提示的 `*` 在 LIKE 里只是字面量、Deny 会静默失效（issue #96）。
/// pattern_syntax=2 是从旧版 LIKE 迁移来的规则：语法同上，但字面量保留旧 LIKE 的
/// ASCII 大小写不敏感（`ascii_case_insensitive`），否则含大写字母的旧 Deny/Ask
/// 迁移后不再命中小写 target、静默失效（issue #226）。新建规则一律为 1、大小写敏感。
fn policy_pattern_matches(pattern: &str, target: &str, ascii_case_insensitive: bool) -> bool {
    #[derive(Clone, Copy, PartialEq)]
    enum Token {
        Literal(char),
        AnySequence,
        AnyOne,
    }
    let mut tokens = Vec::new();
    let mut chars = pattern.chars();
    while let Some(ch) = chars.next() {
        tokens.push(match ch {
            '*' => Token::AnySequence,
            '?' => Token::AnyOne,
            '\\' => Token::Literal(chars.next().unwrap_or('\\')),
            other => Token::Literal(other),
        });
    }
    let target: Vec<char> = target.chars().collect();
    // 经典通配匹配：记录最近一个 `*` 的位置，失配时回退让它多吞一个字符。
    let (mut t, mut p) = (0usize, 0usize);
    let (mut star, mut star_target) = (None::<usize>, 0usize);
    while t < target.len() {
        match tokens.get(p) {
            Some(Token::AnyOne) => {
                t += 1;
                p += 1;
            }
            Some(Token::Literal(ch))
                if *ch == target[t]
                    || (ascii_case_insensitive && ch.eq_ignore_ascii_case(&target[t])) =>
            {
                t += 1;
                p += 1;
            }
            Some(Token::AnySequence) => {
                star = Some(p);
                star_target = t;
                p += 1;
            }
            _ => match star {
                Some(star_p) => {
                    p = star_p + 1;
                    star_target += 1;
                    t = star_target;
                }
                None => return false,
            },
        }
    }
    while matches!(tokens.get(p), Some(Token::AnySequence)) {
        p += 1;
    }
    p == tokens.len()
}

/// 旧版 pattern（pattern_syntax=0）按 SQL LIKE 语义落库：`%` 任意长度、`_` 单字符、
/// `*`/`?`/`\` 都是字面量，且 ASCII 大小写不敏感。迁移到新语法时保留原命中范围，
/// 避免已有 Deny 静默失效：迁移结果标 pattern_syntax=2，匹配时字面量仍按 ASCII
/// 大小写不敏感（issue #226；旧 Allow 的不敏感本就实际生效，保留不算放大）；
/// `%`→`*`、`_`→`?`，字面 `?`/`\` 转义。字面 `*` 按 decision 区分：Deny/Ask
/// 按界面提示的直觉视为通配（旧版写 `mcp:prompt_send:*` 的 Deny 本就从未命中，
/// 迁移后才真正生效）；Allow 转义为字面 `\*`，否则一条从未生效过的旧 Allow
/// 会被放大成免审通道，绕过敏感路径逐次确认（issue #224）。
fn legacy_policy_pattern(pattern: &str, decision: &str) -> String {
    let mut migrated = String::with_capacity(pattern.len());
    for ch in pattern.chars() {
        match ch {
            '%' => migrated.push('*'),
            '*' if matches!(decision, "Deny" | "Ask") => migrated.push('*'),
            '_' => migrated.push('?'),
            '?' | '\\' | '*' => {
                migrated.push('\\');
                migrated.push(ch);
            }
            other => migrated.push(other),
        }
    }
    migrated
}

fn migrate_legacy_policy_patterns(db: &Connection) -> Result<()> {
    let legacy = {
        let mut stmt = db.prepare(
            "SELECT id,action_pattern,decision FROM operator_policies WHERE pattern_syntax=0",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, pattern, decision) in legacy {
        db.execute(
            "UPDATE operator_policies SET action_pattern=?1,pattern_syntax=2 WHERE id=?2 AND pattern_syntax=0",
            params![legacy_policy_pattern(&pattern, &decision), id],
        )?;
    }
    Ok(())
}

fn matching_policy(db: &Connection, target: &str) -> Result<Option<(String, String, String)>> {
    let mut stmt = db.prepare(
        "SELECT id,action_pattern,decision,reason,pattern_syntax FROM operator_policies WHERE scope='global'
         ORDER BY CASE decision WHEN 'Deny' THEN 0 WHEN 'Ask' THEN 1 ELSE 2 END, created_at DESC, rowid DESC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, i64>(4)?,
        ))
    })?;
    for row in rows {
        let (id, pattern, decision, reason, pattern_syntax) = row?;
        // 只有从旧版 LIKE 迁移来的规则（pattern_syntax=2）保留 ASCII 大小写不敏感。
        if policy_pattern_matches(&pattern, target, pattern_syntax == 2) {
            return Ok(Some((id, decision, reason)));
        }
    }
    Ok(None)
}

fn policy_decision(
    db: &Connection,
    task: &str,
    request: &str,
    choice: &str,
    rule: &str,
    reason: &str,
) -> Result<()> {
    append(
        db,
        task,
        "permission.decision",
        json!({"reqId":request,"decision":choice,"decidedBy":"operator_policy","rule":rule,"reason":reason}),
    )?;
    if choice == "deny" {
        append(
            db,
            task,
            "message.delta",
            json!({"role":"system","chunk":format!("L3 硬拦截：{reason}"),"ruleName":rule,"turnId":id()}),
        )?;
    }
    Ok(())
}

fn find_executable(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|path| path.join(name))
            .find(|path| path.is_file())
    })
}

fn find_any(names: &[&str]) -> Option<PathBuf> {
    names.iter().find_map(|name| find_executable(name))
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    // issue #105：重启恢复不得把已结算的 NEEDS_YOU（验收失败等
    // 等用户处理的停点）翻为 READY_FOR_REVIEW，否则 evidence
    // repair 入口失效；等待批准的 NEEDS_YOU 与 WORKING 仍按中断恢复。
    #[test]
    fn reopen_keeps_settled_needs_you_but_recovers_pending_approval() {
        let home = tempfile::tempdir().unwrap();
        let core = Core::open(home.path().to_path_buf()).unwrap();
        {
            let db = core.db().unwrap();
            db.execute(
                "INSERT INTO repositories(id,name,root_path,env_kind,created_at) VALUES('r1','repo','C:/repo','windows',0)",
                [],
            )
            .unwrap();
            for (task, state) in [
                ("verify-failed", "NEEDS_YOU"),
                ("awaiting-approval", "NEEDS_YOU"),
                ("working", "WORKING"),
            ] {
                db.execute(
                    "INSERT INTO tasks(id,repo_id,mode,exec_mode,sandbox_tier,engine_id,title,branch_name,base_ref,worktree_path,state,unread_attention,created_at,updated_at) VALUES(?1,'r1','vela','worktree','workspaceWrite','mock',?1,'vela/task','origin/main','wt',?2,1,0,0)",
                    params![task, state],
                )
                .unwrap();
                db.execute(
                    "INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES('session-'||?1,?1,'mock',0)",
                    [task],
                )
                .unwrap();
            }
        }
        // 验收失败停点：有失败结果与一条未派出排队追问，无待审审批。
        core.event(
            "verify-failed",
            "verify.result",
            json!({"runId":"run-1","status":"failed"}),
        )
        .unwrap();
        core.event(
            "verify-failed",
            "prompt.queued",
            json!({"queueId":"q1","text":"稍后处理"}),
        )
        .unwrap();
        // 等待批准停点：有未裁决的审批请求。
        core.event(
            "awaiting-approval",
            "permission.request",
            json!({"reqId":"req-1","target":"demo.txt"}),
        )
        .unwrap();
        drop(core);

        let reopened = Core::open(home.path().to_path_buf()).unwrap();
        let failed = reopened.task("verify-failed").unwrap();
        assert_eq!(failed.state, "NEEDS_YOU", "验收失败停点重启后必须保留");
        let events = reopened.events("verify-failed", 0).unwrap();
        assert!(
            !events.iter().any(|event| event.kind == "message.delta"
                || event.data["nextState"] == "READY_FOR_REVIEW"),
            "已结算 NEEDS_YOU 不得发中断消息或翻状态：{events:?}"
        );
        assert!(
            events
                .iter()
                .any(|event| event.kind == "prompt.cancelled" && event.data["queueId"] == "q1"),
            "未派出排队追问仍须结算：{events:?}"
        );

        assert_eq!(
            reopened.task("awaiting-approval").unwrap().state,
            "READY_FOR_REVIEW",
            "等待批准的 NEEDS_YOU 等待方已退出，仍按中断恢复"
        );
        let events = reopened.events("awaiting-approval", 0).unwrap();
        assert!(events.iter().any(|event| {
            event.kind == "permission.decision"
                && event.data["reqId"] == "req-1"
                && event.data["decision"] == "deny"
        }));
        assert_eq!(reopened.task("working").unwrap().state, "READY_FOR_REVIEW");
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{
        process::Command,
        time::{Duration, Instant},
    };

    pub(super) fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            // Child stdout would split libtest's per-test status lines in CI.
            let output = Command::new("git")
                .current_dir(dir.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?} failed: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.name", "Vela"]);
        git(&["config", "user.email", "vela@localhost"]);
        fs::write(dir.path().join("README.md"), "base\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "base"]);
        dir
    }

    fn wait(core: &Core, task: &str) -> Task {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let current = core.task(task).unwrap();
            if current.state == "READY_FOR_REVIEW" {
                return current;
            }
            assert!(Instant::now() < deadline, "任务未完成：{}", current.state);
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn wait_event(core: &Core, task: &str, kind: &str) -> Event {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut cursor = 0;
        loop {
            for event in core.events(task, cursor).unwrap() {
                cursor = event.seq;
                if event.kind == kind && (kind != "message.delta" || event.data["role"] == "agent")
                {
                    return event;
                }
            }
            assert!(Instant::now() < deadline, "{task} 未出现 {kind}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wait_event_after(core: &Core, task: &str, cursor: i64, kind: &str) -> Event {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(event) = core
                .events(task, cursor)
                .unwrap()
                .into_iter()
                .find(|event| event.kind == kind)
            {
                return event;
            }
            assert!(Instant::now() < deadline, "{task} 未出现 {kind}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn mcp_request(core: &Arc<Core>, task: &str, text: &str) -> Result<String> {
        let started = Instant::now();
        let PromptDispatchResult::PendingApproval {
            req_id,
            rule,
            reason,
        } = core.prompt_from_mcp(task, text)?
        else {
            bail!("应返回待审")
        };
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(rule, "MCP_PROMPT_APPROVAL");
        assert!(!reason.is_empty());
        assert_eq!(core.task(task)?.state, "NEEDS_YOU");
        let event = core
            .events(task, 0)?
            .into_iter()
            .rev()
            .find(|event| event.kind == "permission.request")
            .context("缺少审批事件")?;
        assert_eq!(event.data["target"], format!("mcp:prompt_send:{task}"));
        assert!(event.data.get("text").is_none());
        // 指令文本只驻内存供审批卡展示，事件只带哈希/大小（issue #95）。
        assert_eq!(event.data["allowSessionOption"], false);
        assert_eq!(event.data["detail"]["kind"], "prompt");
        assert_eq!(event.data["detail"]["bytes"], text.len());
        assert!(event.data["detail"].get("preview").is_none());
        assert!(!event.data.to_string().contains(text));
        let pending = core.pending_approval(task)?.context("缺少待审项")?;
        assert_eq!(pending.request, req_id);
        assert!(!pending.session);
        assert_eq!(
            pending.detail.as_ref().unwrap()["preview"].as_str(),
            Some(text)
        );
        Ok(req_id)
    }

    #[test]
    fn mcp_prompt_always_asks_and_respects_global_policies() -> Result<()> {
        let home = tempfile::tempdir()?;
        let repo = repo();
        let core = Core::open(home.path().into())?;
        let task = core.create(&core.register(repo.path())?, "首轮", false)?;
        assert_eq!(core.task(&task)?.state, "WORKING");
        assert!(!core.active()?.contains_key(&task));
        let policies = core.policies()?;
        // 旧版裸 target 会话授权不能让外部指令免审（issue #95）。
        let target = format!("mcp:prompt_send:{task}");
        core.db()?.execute(
            "INSERT INTO session_grants(id,session_id,action_pattern,granted_at) VALUES(?1,'session-'||?2,?3,?4)",
            params![id(), task, target, now()],
        )?;
        for text in ["第一条外部指令", "第二条外部指令"] {
            let request = mcp_request(&core, &task, text)?;
            let cursor = core.events(&task, 0)?.last().unwrap().seq;
            assert!(core.prompt_from_mcp(&task, "不可重复").is_err());
            assert!(core.events(&task, cursor)?.is_empty());
            {
                let _guard = core.workspace_lock()?;
                // 不提供会话授权，尝试会话允许被拒且待审项保留。
                assert!(core.decide(&request, "allow_session").is_err());
                core.decide(&request, "allow_once")?;
                assert!(core.active()?[&task].work.is_none());
                assert!(core.active_turn(&task).is_none());
                assert!(core.request_approval(&task, None, "other", "test").is_err());
            }
            let event = wait_event_after(&core, &task, cursor, "message.delta");
            assert_eq!(event.data["chunk"], text);
            wait(&core, &task);
            assert_eq!(core.policies()?, policies);
        }
        core.set_policy(&target, "Allow", "允许")?;
        let deny = core.set_policy("mcp:*", "Deny", "禁止派发")?;
        let cursor = core.events(&task, 0)?.last().unwrap().seq;
        assert!(matches!(core.prompt_from_mcp(&task, "禁用")?,
            PromptDispatchResult::Denied {rule,reason} if rule == deny && reason == "禁止派发"));
        assert!(core.events(&task, cursor)?.is_empty());
        assert_eq!(core.task(&task)?.state, "READY_FOR_REVIEW");
        core.remove_policy(&deny)?;
        assert!(matches!(
            core.prompt_from_mcp(&task, "显式允许")?,
            PromptDispatchResult::Dispatched { .. }
        ));
        wait(&core, &task);
        Ok(())
    }

    #[test]
    fn events_page_is_bounded_and_pages_by_cursor() -> Result<()> {
        // Issue #143: the desktop events operation must never return a
        // task's whole history in one reply, whatever limit is asked for.
        let home = tempfile::tempdir()?;
        let repo = repo();
        let core = Core::open(home.path().into())?;
        let repo_id = core.register(repo.path())?;
        let task = core.create(&repo_id, "分页", false)?;
        for index in 0..3 {
            append(
                &*core.db()?,
                &task,
                "message.delta",
                json!({"role": "agent", "chunk": index}),
            )?;
        }
        let first = core.events_page(&task, 0, 2)?;
        assert_eq!(first.len(), 2);
        let rest = core.events_page(&task, first[1].seq, 2)?;
        assert_eq!(rest.len(), 1);
        assert!(rest[0].seq > first[1].seq);
        // Non-positive and oversized limits clamp instead of unbounding.
        assert_eq!(core.events_page(&task, 0, 0)?.len(), 1);
        assert_eq!(core.events_page(&task, 0, i64::MAX)?.len(), 3);
        Ok(())
    }

    #[test]
    fn mcp_idle_state_after_denial_timeout_stop_and_restart() -> Result<()> {
        let home = tempfile::tempdir()?;
        let repo = repo();
        let core = Core::open(home.path().into())?;
        let repo_id = core.register(repo.path())?;
        let task = core.create(&repo_id, "回退", false)?;
        let deny = core.set_policy("mcp:*", "Deny", "禁止")?;
        assert!(matches!(
            core.prompt_from_mcp(&task, "禁止")?,
            PromptDispatchResult::Denied { .. }
        ));
        assert_eq!(core.task(&task)?.state, "WORKING");
        assert!(core.events(&task, 0)?.is_empty());
        core.remove_policy(&deny)?;
        for initial in ["WORKING", "READY_FOR_REVIEW"] {
            for action in ["deny", "recheck", "timeout", "stop"] {
                core.state(&task, initial, "测试初始态")?;
                let cursor = core.events(&task, 0)?.last().unwrap().seq;
                if action == "timeout" {
                    core.prompt_with_deadline(&task, "保密", Duration::from_millis(20))?;
                    let _guard = core.workspace_lock()?;
                    wait(&core, &task);
                } else {
                    let request = mcp_request(&core, &task, "保密")?;
                    match action {
                        "deny" => core.decide(&request, "deny")?,
                        "stop" => core.stop(&task)?,
                        _ => {
                            let policy = core.set_policy("mcp:*", "Deny", "重查")?;
                            core.decide(&request, "allow_once")?;
                            core.remove_policy(&policy)?;
                        }
                    }
                    assert!(core.decide(&request, "allow_once").is_err());
                }
                assert_eq!(core.task(&task)?.state, "READY_FOR_REVIEW");
                assert!(!core.active()?.contains_key(&task));
                let events = core.events(&task, cursor)?;
                assert!(!events
                    .iter()
                    .any(|event| event.data["nextState"] == "WORKING"
                        || event.data.to_string().contains("保密")));
                let decisions = events
                    .iter()
                    .filter(|event| event.kind == "permission.decision")
                    .collect::<Vec<_>>();
                assert_eq!(decisions.len(), 1);
                assert_eq!(decisions[0].data["decision"], "deny");
                if action == "timeout" {
                    assert_eq!(decisions[0].data["decidedBy"], "timeout");
                }
            }
        }
        let request = mcp_request(&core, &task, "禁止重放")?;
        drop(core);
        let reopened = Core::open(home.path().into())?;
        assert_eq!(reopened.task(&task)?.state, "READY_FOR_REVIEW");
        let events = reopened.events(&task, 0)?;
        assert!(events
            .iter()
            .any(|event| { event.data["reqId"] == request && event.data["decision"] == "deny" }));
        assert!(!events.iter().any(|event| event.data["role"] == "user"));
        Ok(())
    }

    #[test]
    fn mcp_checks_slot_active_and_revalidates_after_approval() -> Result<()> {
        let home = tempfile::tempdir()?;
        let repo = repo();
        let core = Core::open(home.path().into())?;
        let repo_id = core.register(repo.path())?;
        core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
        let task = core.create(&repo_id, "校验", true)?;
        assert!(core.prompt_from_mcp(&task, "   ").is_err());
        assert!(core.prompt_from_mcp("missing", "无任务").is_err());
        core.sleep(&task)?;
        let cursor = core.events(&task, 0)?.last().unwrap().seq;
        assert!(core.prompt_from_mcp(&task, "休眠").is_err());
        assert!(core.events(&task, cursor)?.is_empty());
        core.wake(&task)?;
        core.prompt(&task, &"持续输出".repeat(180))?;
        assert!(core.prompt_from_mcp(&task, "运行中").is_err());
        core.stop(&task)?;
        let request = mcp_request(&core, &task, "不应派发")?;
        core.db()?
            .execute("UPDATE tasks SET slot=NULL WHERE id=?", [&task])?;
        core.decide(&request, "allow_once")?;
        wait(&core, &task);
        let events = core.events(&task, 0)?;
        assert!(events.iter().any(|event| event.data["role"] == "system"
            && event.data["chunk"].to_string().contains("派发失败")));
        assert!(!events.iter().any(|event| event.data["chunk"] == "不应派发"));
        assert!(!core.active()?.contains_key(&task));
        Ok(())
    }

    #[test]
    fn streaming_steer_stays_in_the_current_turn_and_waits_for_agent_ack() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let task = core.create(&repo_id, "插话", false).unwrap();
        core.prompt(&task, &"持续输出".repeat(180)).unwrap();
        let first = wait_event(&core, &task, "message.delta");
        core.queue(&task, "下一轮").unwrap();
        core.steer(&task, "只限本轮").unwrap();
        wait(&core, &task);
        let events = core.events(&task, first.seq).unwrap();
        let next = events
            .iter()
            .position(|event| event.data["queued"] == true)
            .unwrap();
        let reply = |events: &[Event]| {
            events
                .iter()
                .filter(|event| event.data["role"] == "agent")
                .filter_map(|event| event.data["chunk"].as_str())
                .collect::<String>()
        };
        assert!(reply(&events[..next]).contains("收到插话：只限本轮"));
        assert!(!reply(&events[next..]).contains("只限本轮"));
        let request = events
            .iter()
            .find(|event| event.kind == "prompt.steer_requested")
            .unwrap();
        let ack = events
            .iter()
            .find(|event| event.kind == "prompt.steered")
            .unwrap();
        assert!(request.seq < ack.seq && ack.seq < events[next].seq);
        assert!(request.data["steerId"].is_string());
        assert_eq!(ack.data["steerId"], request.data["steerId"]);
        assert_eq!(ack.data["turnId"], first.data["turnId"]);
    }

    #[test]
    fn local_prompt_uses_normalized_events_and_managed_tasks_require_trust_and_a_clean_tree() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let local = core.create(&repo_id, "local", false).unwrap();
        core.prompt(&local, "你好，Vela").unwrap();
        wait(&core, &local);
        let events = core.events(&local, 0).unwrap();
        assert!(events
            .iter()
            .any(|event| event.kind == "message.delta" && event.data["role"] == "user"));
        assert!(events
            .iter()
            .any(|event| event.kind == "message.delta" && event.data["role"] == "agent"));
        core.prompt(&local, "写文件").unwrap();
        let request = wait_event(&core, &local, "permission.request");
        core.queue(&local, "第一条").unwrap();
        core.queue(&local, "第二条").unwrap();
        core.steer(&local, "保留原文").unwrap();
        core.decide(request.data["reqId"].as_str().unwrap(), "deny")
            .unwrap();
        wait(&core, &local);
        let events = core.events(&local, request.seq).unwrap();
        let sent = events
            .iter()
            .filter(|event| event.data["queued"] == true)
            .map(|event| event.data["chunk"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(sent, ["第一条", "第二条"]);
        let reply: String = events
            .iter()
            .filter(|event| event.data["role"] == "agent")
            .filter_map(|event| event.data["chunk"].as_str())
            .collect();
        assert!(reply.contains("收到插话：保留原文"));
        assert!(
            core.create(&repo_id, "managed", true).is_err(),
            "未信任配置不得创建受管任务"
        );
        let (hash, _) = core.preview(&repo_id).unwrap();
        core.trust(&repo_id, &hash).unwrap();
        let managed = core.create(&repo_id, "managed", true).unwrap();
        let task = core.task(&managed).unwrap();
        assert!(task.path.starts_with(home.path().join("wt")));
        fs::write(task.path.join("dirty.txt"), "uncommitted\n").unwrap();
        assert!(core.archive(&managed).is_err(), "脏工作树必须保留");
        assert_eq!(core.task(&managed).unwrap().slot, task.slot);
        assert_eq!(core.task(&managed).unwrap().state, task.state);
        fs::remove_file(task.path.join("dirty.txt")).unwrap();
        core.archive(&managed).unwrap();
        assert!(!task.path.exists());
    }

    #[test]
    fn archive_refuses_to_delete_ignored_local_files() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        fs::write(repo.path().join(".gitignore"), "*.log\nbuild/\n").unwrap();
        for args in [&["add", ".gitignore"][..], &["commit", "-m", "ignore"][..]] {
            let output = Command::new("git")
                .current_dir(repo.path())
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?} failed");
        }
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        let managed = core.create(&repo_id, "ignored", true).unwrap();
        let task = core.task(&managed).unwrap();
        fs::write(task.path.join("output.log"), "local output\n").unwrap();
        fs::create_dir_all(task.path.join("build")).unwrap();
        fs::write(task.path.join("build/artifact.bin"), "bin").unwrap();
        let error = core.archive(&managed).unwrap_err().to_string();
        assert!(error.contains("output.log"), "{error}");
        assert!(error.contains("build/"), "{error}");
        assert!(task.path.join("output.log").exists());
        assert!(task.path.join("build/artifact.bin").exists());
        assert_eq!(core.task(&managed).unwrap().slot, task.slot);
        assert_eq!(core.task(&managed).unwrap().state, task.state);
        fs::remove_file(task.path.join("output.log")).unwrap();
        fs::remove_dir_all(task.path.join("build")).unwrap();
        core.archive(&managed).unwrap();
        assert!(!task.path.exists());
    }

    #[test]
    fn archive_refuses_to_delete_hidden_tracked_modifications() {
        // Issue #206: skip-worktree / assume-unchanged 修改不出现在
        // status 里，归档不得静默删除；标记但未改、以及 sparse 式
        // 缺失的文件不拦截。
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        for name in ["config.txt", "local.txt", "sparse.txt"] {
            fs::write(repo.path().join(name), "base\n").unwrap();
        }
        let git_in = |dir: &Path, args: &[&str]| {
            let output = Command::new("git")
                .current_dir(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git_in(repo.path(), &["add", "."]);
        git_in(repo.path(), &["commit", "-m", "tracked"]);
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        let managed = core.create(&repo_id, "hidden", true).unwrap();
        let task = core.task(&managed).unwrap();
        git_in(
            &task.path,
            &["update-index", "--skip-worktree", "config.txt"],
        );
        git_in(
            &task.path,
            &["update-index", "--assume-unchanged", "local.txt"],
        );
        git_in(
            &task.path,
            &["update-index", "--skip-worktree", "sparse.txt"],
        );
        fs::write(task.path.join("config.txt"), "local config\n").unwrap();
        fs::write(task.path.join("local.txt"), "local edit\n").unwrap();
        fs::remove_file(task.path.join("sparse.txt")).unwrap();
        let error = core.archive(&managed).unwrap_err().to_string();
        assert!(error.contains("config.txt"), "{error}");
        assert!(error.contains("local.txt"), "{error}");
        assert!(!error.contains("sparse.txt"), "{error}");
        assert_eq!(
            fs::read_to_string(task.path.join("config.txt")).unwrap(),
            "local config\n"
        );
        assert_eq!(
            fs::read_to_string(task.path.join("local.txt")).unwrap(),
            "local edit\n"
        );
        assert_eq!(core.task(&managed).unwrap().slot, task.slot);
        assert_eq!(core.task(&managed).unwrap().state, task.state);
        // 标记仍在但内容恢复与 index 一致后，归档不再拦截。
        fs::write(task.path.join("config.txt"), "base\n").unwrap();
        fs::write(task.path.join("local.txt"), "base\n").unwrap();
        core.archive(&managed).unwrap();
        assert!(!task.path.exists());
    }

    #[test]
    fn failed_create_cleans_worktree_and_branch_after_prepare_copies_files() {
        // Issue #169: prepare 先复制未跟踪的 .env.local 再因源是
        // 目录失败，旧代码普通 `worktree remove` 必被拒绝、掩盖
        // 原始错误且分支从不删除。失败后不得留工作树与孤儿分支。
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        fs::write(
            repo.path().join(".vela.yaml"),
            "worktree:\n  copyFiles: [.env.local, adir]\n",
        )
        .unwrap();
        fs::write(repo.path().join(".env.local"), "secret\n").unwrap();
        fs::create_dir(repo.path().join("adir")).unwrap();
        fs::write(repo.path().join("adir/inner.txt"), "inner\n").unwrap();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        let error = core.create(&repo_id, "创建失败", true).unwrap_err();
        assert!(
            format!("{error:#}").contains("仅支持复制普通文件"),
            "{error:#}"
        );
        assert!(core.tasks().unwrap().is_empty());
        let leftovers = fs::read_dir(home.path().join("wt"))
            .map(|entries| entries.count())
            .unwrap_or(0);
        assert_eq!(leftovers, 0, "失败创建不得残留工作树目录");
        let branches = Command::new("git")
            .current_dir(repo.path())
            .args(["branch", "--list", "vela/task-*"])
            .output()
            .unwrap();
        assert!(branches.status.success());
        assert!(
            String::from_utf8_lossy(&branches.stdout).trim().is_empty(),
            "失败创建不得残留孤儿分支：{}",
            String::from_utf8_lossy(&branches.stdout)
        );
    }

    #[test]
    fn failed_create_cleans_worktree_and_branch_after_database_failure() {
        // Issue #169: prepare 已复制 .env.local 后 DB 写入失败，
        // 同样强制清理工作树并删除新建分支，原始错误保留。
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        fs::write(
            repo.path().join(".vela.yaml"),
            "worktree:\n  copyFiles: [.env.local]\n",
        )
        .unwrap();
        fs::write(repo.path().join(".env.local"), "secret\n").unwrap();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        core.db()
            .unwrap()
            .execute_batch(
                "CREATE TEMP TRIGGER fail_create BEFORE INSERT ON tasks
             BEGIN SELECT RAISE(ABORT, 'create interrupted'); END;",
            )
            .unwrap();
        let error = core.create(&repo_id, "创建失败", true).unwrap_err();
        assert!(
            format!("{error:#}").contains("create interrupted"),
            "{error:#}"
        );
        assert!(core.tasks().unwrap().is_empty());
        let leftovers = fs::read_dir(home.path().join("wt"))
            .map(|entries| entries.count())
            .unwrap_or(0);
        assert_eq!(leftovers, 0, "失败创建不得残留工作树目录");
        let branches = Command::new("git")
            .current_dir(repo.path())
            .args(["branch", "--list", "vela/task-*"])
            .output()
            .unwrap();
        assert!(branches.status.success());
        assert!(
            String::from_utf8_lossy(&branches.stdout).trim().is_empty(),
            "失败创建不得残留孤儿分支：{}",
            String::from_utf8_lossy(&branches.stdout)
        );
    }

    #[test]
    fn archive_recovers_after_git_removal_and_sqlite_failure() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        let first = core.create(&repo_id, "归档", true).unwrap();
        let second = core.create(&repo_id, "相邻", true).unwrap();
        let retry = core.create(&repo_id, "直接重试", true).unwrap();
        let replaced = core.create(&repo_id, "路径被复用", true).unwrap();
        let reused = core.task(&replaced).unwrap();
        let original = core.task(&first).unwrap();
        let neighbor = core.task(&second).unwrap();
        core.db()
            .unwrap()
            .execute_batch(
                "CREATE TEMP TRIGGER fail_archive BEFORE UPDATE OF worktree_path ON tasks
             WHEN NEW.worktree_path IS NULL BEGIN SELECT RAISE(ABORT, 'archive interrupted'); END;",
            )
            .unwrap();
        let error = core.archive(&first).unwrap_err();
        assert!(error.to_string().contains("archive interrupted"));
        assert!(!original.path.exists());
        assert_eq!(core.task(&first).unwrap().slot, original.slot);
        assert!(core.archive(&retry).is_err());
        assert!(core.archive(&replaced).is_err());
        fs::create_dir(&reused.path).unwrap();
        fs::write(reused.path.join("keep.txt"), "other").unwrap();
        core.db()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_archive")
            .unwrap();
        core.archive(&retry).unwrap();
        drop(core);
        let core = Core::open(home.path().to_owned()).unwrap();
        assert_eq!(core.task(&replaced).unwrap().slot, reused.slot);
        assert_eq!(
            fs::read_to_string(reused.path.join("keep.txt")).unwrap(),
            "other"
        );
        assert!(core
            .events(&replaced, 0)
            .unwrap()
            .iter()
            .any(|event| event.kind == "worktree.archive_aborted"));
        assert!(!core.tasks().unwrap().iter().any(|task| task.id == first));
        assert!(neighbor.path.join("README.md").is_file());
        assert_eq!(core.task(&second).unwrap().slot, neighbor.slot);
        let replacement = core.create(&repo_id, "复用", true).unwrap();
        assert_eq!(core.task(&replacement).unwrap().slot, original.slot);
        drop(core);
        let core = Core::open(home.path().to_owned()).unwrap();
        let events = core.events(&first, 0).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.data["reason"] == "已归档")
                .count(),
            1
        );
        core.archive(&second).unwrap();
        core.archive(&replacement).unwrap();
    }

    #[test]
    fn missing_worktree_without_archive_evidence_keeps_its_slot() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        let key = core.create(&repo_id, "外部移除", true).unwrap();
        let task = core.task(&key).unwrap();
        git(
            repo.path(),
            &["worktree", "remove", &task.path.to_string_lossy()],
        )
        .unwrap();
        drop(core);
        let core = Core::open(home.path().to_owned()).unwrap();
        assert!(core.archive(&key).is_err());
        assert_eq!(core.task(&key).unwrap().slot, task.slot);
    }

    /// 模拟归档在 Git 已移除目录后、数据库收尾前中断：
    /// archive_started 已落、目录已消失、资源记录仍在。
    fn interrupted_archive() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        Arc<Core>,
        String,
        Task,
    ) {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        let key = core.create(&repo_id, "归档中断", true).unwrap();
        let task = core.task(&key).unwrap();
        core.db()
            .unwrap()
            .execute_batch(
                "CREATE TEMP TRIGGER fail_archive BEFORE UPDATE OF worktree_path ON tasks
             WHEN NEW.worktree_path IS NULL BEGIN SELECT RAISE(ABORT, 'archive interrupted'); END;",
            )
            .unwrap();
        assert!(core.archive(&key).is_err());
        assert!(!task.path.exists());
        core.db()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_archive")
            .unwrap();
        (home, repo, core, key, task)
    }

    fn move_task_branch(repo: &Path, task: &Task) -> String {
        fs::write(repo.join("moved.txt"), "moved\n").unwrap();
        git(repo, &["add", "."]).unwrap();
        git(repo, &["commit", "-m", "moved"]).unwrap();
        git(repo, &["branch", "-f", &task.branch, "HEAD"]).unwrap();
        git(repo, &["rev-parse", &task.branch]).unwrap()
    }

    #[test]
    fn archive_recovery_mismatch_stops_retrying_and_manual_archive_forces_finish() {
        let (home, repo, core, key, task) = interrupted_archive();
        let moved = move_task_branch(repo.path(), &task);
        drop(core);
        // 目录已消失但分支已移动：恢复对账失败须落 aborted 停止自动
        // 重试，保留资源记录，不能每次启动重复同一失败。
        let core = Core::open(home.path().to_owned()).unwrap();
        assert_eq!(core.task(&key).unwrap().slot, task.slot);
        let failures = |core: &Core| {
            core.events(&key, 0)
                .unwrap()
                .iter()
                .filter(|event| {
                    event.kind == "message.delta"
                        && event.data["chunk"]
                            .as_str()
                            .is_some_and(|chunk| chunk.contains("归档恢复失败"))
                })
                .count()
        };
        assert_eq!(failures(&core), 1);
        assert!(core
            .events(&key, 0)
            .unwrap()
            .iter()
            .any(|event| event.kind == "worktree.archive_aborted"));
        drop(core);
        let core = Core::open(home.path().to_owned()).unwrap();
        assert_eq!(failures(&core), 1, "落了 aborted 后不得再次自动重试");
        assert_eq!(core.task(&key).unwrap().slot, task.slot);
        // 已被警告过，手动归档即确认强制收尾：只清资源记录，分支保留。
        core.archive(&key).unwrap();
        assert!(!core.tasks().unwrap().iter().any(|item| item.id == key));
        assert_eq!(
            git(repo.path(), &["rev-parse", &task.branch]).unwrap(),
            moved
        );
        assert!(!task.path.exists());
    }

    #[test]
    fn manual_archive_warns_once_before_forcing_a_missing_worktree() {
        let (_home, repo, core, key, task) = interrupted_archive();
        let moved = move_task_branch(repo.path(), &task);
        // 第一次手动归档只警告并保留记录，第二次才强制收尾。
        let error = core.archive(&key).unwrap_err();
        assert!(
            format!("{error:#}").contains("再次归档将强制收尾"),
            "{error:#}"
        );
        assert_eq!(core.task(&key).unwrap().slot, task.slot);
        core.archive(&key).unwrap();
        assert!(!core.tasks().unwrap().iter().any(|item| item.id == key));
        assert_eq!(
            git(repo.path(), &["rev-parse", &task.branch]).unwrap(),
            moved
        );
    }

    #[test]
    fn archive_never_force_clears_a_recreated_worktree_directory() {
        let (home, _repo, core, key, task) = interrupted_archive();
        fs::create_dir(&task.path).unwrap();
        fs::write(task.path.join("keep.txt"), "other").unwrap();
        drop(core);
        let core = Core::open(home.path().to_owned()).unwrap();
        assert_eq!(core.task(&key).unwrap().slot, task.slot);
        assert!(core.archive(&key).is_err());
        assert_eq!(core.task(&key).unwrap().slot, task.slot);
        assert_eq!(
            fs::read_to_string(task.path.join("keep.txt")).unwrap(),
            "other"
        );
    }

    #[test]
    fn sleep_releases_the_slot_but_wake_rechecks_the_worktree_and_trust() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        fs::write(
            repo.path().join(".vela.yaml"),
            "version: 1\nisolation:\n  ports:\n    WEB_PORT: { base: 18512 }\n",
        )
        .unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let (hash, _) = core.preview(&repo_id).unwrap();
        core.trust(&repo_id, &hash).unwrap();
        let first = core.create(&repo_id, "first", true).unwrap();
        let second = core.create(&repo_id, "second", true).unwrap();
        let original = core.task(&first).unwrap();
        core.sleep(&first).unwrap();
        let sleeping = core.task(&first).unwrap();
        assert_eq!(sleeping.state, "SLEEPING_DONE");
        assert!(sleeping.path.exists());
        assert!(sleeping.ports.is_empty());
        assert!(sleeping.slot.is_none());
        assert!(core.prompt(&first, "休眠中").is_err());
        let third = core.create(&repo_id, "third", true).unwrap();
        assert_eq!(core.task(&third).unwrap().slot, original.slot);
        assert_eq!(core.task(&third).unwrap().ports, original.ports);
        assert!(core.sleep(&first).is_err());
        fs::write(sleeping.path.join("kept.txt"), "work\n").unwrap();
        core.wake(&first).unwrap();
        let woken = core.task(&first).unwrap();
        assert_eq!(woken.state, "READY_FOR_REVIEW");
        assert!(woken.path.join("kept.txt").exists());
        assert!(woken.slot.is_some());
        let slots = core.tasks().unwrap();
        assert_eq!(
            slots.iter().filter(|task| task.slot == woken.slot).count(),
            1
        );
        core.sleep(&first).unwrap();
        git(&sleeping.path, &["checkout", "--detach"]).unwrap();
        assert!(core.wake(&first).is_err(), "分支变化后不得唤醒");
        assert!(core.task(&first).unwrap().slot.is_none());
        git(&sleeping.path, &["checkout", &sleeping.branch]).unwrap();
        fs::write(repo.path().join(".vela.yaml"), "version: 1\n").unwrap();
        assert!(core.wake(&first).is_err(), "配置变化后不得唤醒");
        assert!(core.task(&second).unwrap().slot.is_some());
    }

    #[test]
    fn stop_joins_verification_before_releasing_the_worktree() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        fs::write(repo.path().join(".vela.yaml"), "verify:\n  fast:\n    - name: wait\n      run: 'echo started>running.txt & ping -n 12 127.0.0.1 >nul'\n    - name: forbidden\n      run: 'echo not-run'\n").unwrap();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let (hash, _) = core.preview(&repo_id).unwrap();
        core.trust(&repo_id, &hash).unwrap();
        let key = core.create(&repo_id, "停止验收", true).unwrap();
        let marker = core.task(&key).unwrap().path.join("running.txt");
        let worker = core.clone();
        let job = key.clone();
        let execution = std::thread::spawn(move || verify(worker, job, "fast".into()));
        let deadline = Instant::now() + Duration::from_secs(8);
        while !marker.exists() {
            assert!(
                Instant::now() < deadline && !execution.is_finished(),
                "验收未启动"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(core.queue(&key, "禁止排队").is_err());
        core.stop(&key).unwrap();
        assert_eq!(core.task(&key).unwrap().state, "READY_FOR_REVIEW");
        let events = core.events(&key, 0).unwrap();
        assert!(events
            .iter()
            .any(|event| event.data["status"] == "cancelled"));
        assert!(!events
            .iter()
            .any(|event| event.data["stepName"] == "forbidden"));
        fs::remove_file(marker).unwrap();
        core.archive(&key).unwrap();
        execution.join().unwrap().unwrap();
    }

    #[test]
    fn verify_uses_task_environment_and_drains_large_output_from_both_pipes() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        fs::write(repo.path().join(".vela.yaml"), r#"version: 1
isolation:
  ports:
    TEST_PORT: { base: 24040 }
  env:
    TEST_LABEL: "${VELA_TASK_ID}:${VELA_SLOT}:${TEST_PORT}"
verify:
  fast:
    - name: 读取任务环境
      cwd: src
      run: 'echo %TEST_LABEL% & cd'
    - name: 大量输出
      timeoutSec: 6
      run: 'for /L %i in (1,1,4000) do @(echo output-%i-abcdefghijklmnop & echo error-%i-abcdefghijklmnop 1>&2)'
  invalid:
    - name: 越界目录
      cwd: ../outside
      run: 'echo must-not-run'
"#).unwrap();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let (hash, _) = core.preview(&repo_id).unwrap();
        core.trust(&repo_id, &hash).unwrap();
        let key = core.create(&repo_id, "验收环境", true).unwrap();
        let task = core.task(&key).unwrap();
        let cwd = task.path.join("src");
        fs::create_dir(&cwd).unwrap();
        verify(core.clone(), key.clone(), "fast".into()).unwrap();
        let results = core
            .events(&key, 0)
            .unwrap()
            .into_iter()
            .filter(|event| event.kind == "verify.result" && event.data["status"] != "running")
            .collect::<Vec<_>>();
        let log = results[0].data["logTail"].as_str().unwrap();
        let label = format!("{}:{}:{}", key, task.slot.unwrap(), task.ports["TEST_PORT"]);
        assert!(log.contains(&label), "任务变量未展开：{log}");
        assert!(log.contains(cwd.to_str().unwrap()), "验收目录错误：{log}");
        assert_eq!(results[1].data["status"], "passed");
        let tail = results[1].data["logTail"].as_str().unwrap();
        assert!(tail.contains("output-4000-") && tail.contains("error-4000-"));
        assert!(tail.chars().count() <= 12_000);
        assert!(verify(core.clone(), key.clone(), "invalid".into()).is_err());
        assert!(!core.active().unwrap().contains_key(&key));
        assert!(!core
            .events(&key, 0)
            .unwrap()
            .iter()
            .any(|event| event.data.to_string().contains("must-not-run")));
    }

    #[test]
    #[ignore = "requires isolated Windows desktop and release WebView2"]
    fn mission_control_isolates_three_worktrees() -> Result<()> {
        ensure!(std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted"));
        let home = tempfile::tempdir()?;
        let repo = repo();
        fs::write(
            repo.path().join(".vela.yaml"),
            "version: 1\nisolation:\n  ports:\n    WEB_PORT: { base: 25413 }\n",
        )?;
        let core = Core::open(home.path().into())?;
        let repo_id = core.register(repo.path())?;
        core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
        let mut tasks = Vec::new();
        for title in ["Alpha", "Beta", "Gamma"] {
            let id = core.create_with_engine(&repo_id, title, true, Some("mock-acp"))?;
            let task = core.task(&id)?;
            ensure!(task.managed && task.slot.is_some() && task.ports.contains_key("WEB_PORT"));
            ensure!(tasks.iter().all(|other: &Task| other.ports != task.ports
                && other.path != task.path
                && other.slot != task.slot));
            tasks.push(task);
        }
        drop(core);
        let manifest = home.path().join("mission.json");
        fs::write(&manifest, serde_json::to_vec(&tasks)?)?;
        let mut app = Command::new(workspace::desktop()?)
            .env("VELA_HOME", home.path())
            .env("WEBVIEW2_USER_DATA_FOLDER", home.path().join("webview"))
            .env(
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                "--force-renderer-accessibility --disable-gpu",
            )
            .spawn()?;
        let result = Command::new("pwsh")
            .args(["-NoProfile", "-File"])
            .arg(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../tools/test-webview-accessibility.ps1"),
            )
            .arg("-AppPid")
            .arg(app.id().to_string())
            .arg("-Mission")
            .arg(manifest)
            .status();
        app.kill()?;
        app.wait()?;
        ensure!(result?.success(), "Windows Mission Control failed");
        let core = Core::open(home.path().into())?;
        let mut requests = std::collections::HashSet::new();
        for (i, task) in tasks.iter().enumerate() {
            let events = core.events(&task.id, 0)?;
            let select = |kind: &str| events.iter().filter(|e| e.kind == kind).collect::<Vec<_>>();
            let request = select("permission.request");
            let decision = select("permission.decision");
            ensure!(request.len() == 1 && decision.len() == 1);
            let id = request[0].data["reqId"]
                .as_str()
                .context("missing request")?;
            ensure!(requests.insert(id.to_owned()) && decision[0].data["reqId"] == id);
            ensure!(decision[0].data["decision"] == if i == 0 { "allow_once" } else { "deny" });
            ensure!((decision[0].data["note"] == "已停止") == (i == 2));
            let released = core.task(&task.id)?;
            ensure!(
                released.state == "SLEEPING_DONE"
                    && released.slot.is_none()
                    && released.ports.is_empty()
            );
            core.archive(&task.id)?;
            ensure!(!task.path.exists());
        }
        ensure!(core.tasks()?.is_empty());
        println!(
            "PASS: Mission Control verified three worktrees, approvals, cancellation and cleanup"
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires isolated Windows desktop and release WebView2"]
    fn approval_controls_gate_builtin_tools_in_windows_desktop() -> Result<()> {
        ensure!(std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted"));
        let home = tempfile::tempdir()?;
        let repo = repo();
        let core = Core::open(home.path().into())?;
        let repo_id = core.register(repo.path())?;
        let (hash, _) = core.preview(&repo_id)?;
        core.trust(&repo_id, &hash)?;
        let deny = core.set_policy("kernel:vela_create:*禁止创建*", "Deny", "禁止建任务")?;
        let policies_before = core.policies()?;
        let actor = core.create_with_engine(&repo_id, "审批验收", true, Some(kernel::ENGINE_ID))?;
        let other =
            core.create_with_engine(&repo_id, "跨任务目标", true, Some(kernel::ENGINE_ID))?;
        core.state(&actor, "READY_FOR_REVIEW", "准备审批验收")?;
        core.state(&other, "READY_FOR_REVIEW", "准备跨任务读取")?;
        let actor_path = core.task(&actor)?.path;
        drop(core);
        let evidence = std::env::var_os("VELA_APPROVAL_EVIDENCE")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.path().join("evidence"));
        fs::create_dir_all(&evidence)?;
        let desktop = workspace::desktop()?;
        let mut app = Command::new(&desktop)
            .env("VELA_HOME", home.path())
            .env("WEBVIEW2_USER_DATA_FOLDER", home.path().join("webview"))
            .env(
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
                "--force-renderer-accessibility --disable-gpu",
            )
            .env(kernel::MODEL_COMMAND_ENV, &desktop)
            .env(kernel::MODEL_ARGS_ENV, r#"["--model-fixture","中文 参数"]"#)
            .spawn()?;
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/test-webview-accessibility.ps1");
        let pwsh_available = Command::new("pwsh")
            .args(["-NoProfile", "-Command", "exit 0"])
            .status()
            .is_ok();
        let script_dir = if pwsh_available {
            None
        } else {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("uia.ps1");
            fs::write(&path, format!("\u{feff}{}", fs::read_to_string(&script)?))?;
            Some((dir, path))
        };
        let mut command = if let Some((_, path)) = &script_dir {
            let mut command = Command::new("powershell.exe");
            command
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
                .arg(path);
            command
        } else {
            let mut command = Command::new("pwsh");
            command.args(["-NoProfile", "-File"]).arg(&script);
            command
        };
        let result = command
            .arg("-AppPid")
            .arg(app.id().to_string())
            .arg("-ApprovalTask")
            .arg("审批验收")
            .arg("-OtherTask")
            .arg(&other)
            .arg("-EvidenceDir")
            .arg(&evidence)
            .status();
        app.kill()?;
        app.wait()?;
        ensure!(
            result?.success(),
            "Windows desktop approval acceptance failed"
        );
        let core = Core::open(home.path().into())?;
        let events = core.events(&actor, 0)?;
        let calls: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "tool.call")
            .collect();
        let results: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "tool.result")
            .collect();
        let requests: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "permission.request")
            .collect();
        let decisions: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "permission.decision")
            .collect();
        ensure!(
            calls.len() == 5 && results.len() == 5,
            "工具调用与结果未成对"
        );
        ensure!(
            requests.len() == 4 && decisions.len() == 5,
            "审批请求或裁决数量不符"
        );
        for call in &calls {
            let call_id = call.data["callId"].as_str().context("缺少调用编号")?;
            ensure!(call.data["turnId"].is_string());
            ensure!(results
                .iter()
                .any(|result| result.data["callId"] == call_id));
        }
        for request in &requests {
            let req_id = request.data["reqId"].as_str().context("缺少审批编号")?;
            let call_id = request.data["callId"]
                .as_str()
                .context("审批缺少调用编号")?;
            ensure!(req_id == format!("kernel-{call_id}"));
            ensure!(request.data["turnId"].is_string());
            ensure!(decisions
                .iter()
                .any(|decision| decision.data["reqId"] == req_id));
        }
        let targets: Vec<&str> = requests
            .iter()
            .filter_map(|request| request.data["target"].as_str())
            .collect();
        ensure!(targets.contains(&"kernel:write_file:approval.txt"));
        ensure!(targets.contains(&"kernel:write_file:approval-denied.txt"));
        ensure!(targets.iter().any(|target| {
            target.starts_with("kernel:vela_create:") && target.contains("审批创建任务")
        }));
        let cross_target = format!("kernel:vela_task:task:{other}");
        ensure!(targets.contains(&cross_target.as_str()));
        ensure!(
            decisions
                .iter()
                .filter(
                    |decision| decision.data["decidedBy"] == "builtin_harness_user"
                        && decision.data["decision"] == "allow_once"
                )
                .count()
                == 3
        );
        let user_deny = decisions
            .iter()
            .find(|decision| decision.data["decidedBy"] == "user")
            .context("缺少按钮拒绝裁决")?;
        ensure!(user_deny.data["decision"] == "deny");
        ensure!(user_deny.data["rule"] == "NATIVE_APPROVAL");
        ensure!(user_deny.data["reason"] == "用户拒绝");
        let policy_deny = decisions
            .iter()
            .find(|decision| decision.data["decidedBy"] == "operator_policy")
            .context("缺少规则拒绝裁决")?;
        ensure!(policy_deny.data["decision"] == "deny");
        ensure!(policy_deny.data["rule"] == deny);
        ensure!(policy_deny.data["reason"] == "禁止建任务");
        let denied_results: Vec<_> = results
            .iter()
            .filter(|result| result.data["status"] == "failed")
            .collect();
        ensure!(denied_results.len() == 2);
        let rule_message = format!("审批拒绝：{deny} · 禁止建任务");
        ensure!(denied_results
            .iter()
            .any(|result| result.data["outputPreview"] == rule_message));
        ensure!(denied_results
            .iter()
            .any(|result| result.data["outputPreview"] == "审批拒绝：NATIVE_APPROVAL · 用户拒绝"));
        ensure!(events.iter().any(|event| {
            event.kind == "kernel.interrupt"
                && event.data["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("禁止建任务"))
        }));
        let tasks = core.tasks()?;
        ensure!(tasks.len() == 3, "应只新增一个获准任务");
        ensure!(tasks
            .iter()
            .any(|task| task.title == "审批创建任务" && task.managed));
        ensure!(!tasks.iter().any(|task| task.title == "禁止创建任务"));
        ensure!(fs::read_to_string(actor_path.join("approval.txt"))? == "已批准");
        ensure!(!actor_path.join("approval-denied.txt").exists());
        ensure!(core.task(&actor)?.state == "READY_FOR_REVIEW");
        ensure!(core.task(&other)?.state == "READY_FOR_REVIEW");
        ensure!(core.active()?.is_empty());
        ensure!(core.policies()? == policies_before);
        let grants: i64 =
            core.db()?
                .query_row("SELECT COUNT(*) FROM session_grants", [], |row| row.get(0))?;
        ensure!(grants == 0);
        for name in [
            "approval-write-card",
            "approval-write-allowed",
            "approval-write-deny-card",
            "approval-write-denied",
            "approval-create-card",
            "approval-create-allowed",
            "approval-cross-task-card",
            "approval-cross-task-allowed",
            "approval-rule-denied",
        ] {
            ensure!(
                evidence.join(format!("{name}.png")).is_file(),
                "缺少截图 {name}"
            );
        }
        fs::write(
            evidence.join("approval-events.json"),
            serde_json::to_vec_pretty(&json!({
                "task": actor,
                "other": other,
                "events": events,
                "policies": policies_before,
            }))?,
        )?;
        println!(
            "PASS: Windows desktop approval gates verified creation, cross-task read, write, text approval, button denial and rule denial"
        );
        Ok(())
    }

    #[test]
    fn five_managed_tasks_isolate_approvals_ports_checkpoints_and_stop_audits() {
        use std::{collections::HashSet, net::TcpListener};

        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        fs::write(repo.path().join(".vela.yaml"), "version: 1\nisolation:\n  ports:\n    WEB_PORT: { base: 25020 }\n    API_PORT: { base: 25020 }\n").unwrap();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let (hash, _) = core.preview(&repo_id).unwrap();
        core.trust(&repo_id, &hash).unwrap();
        let mut slots = HashSet::new();
        let mut ports = HashSet::new();
        let mut pending = Vec::new();
        for number in 0..5 {
            let key = core
                .create(&repo_id, &format!("并发 {number}"), true)
                .unwrap();
            let task = core.task(&key).unwrap();
            assert!(slots.insert(task.slot.unwrap()));
            assert_eq!(task.ports.len(), 2);
            assert!(task.ports.values().all(|port| ports.insert(*port)));
            let reference = core.checkpoint(&key, false).unwrap();
            assert!(
                reference.starts_with(&format!("refs/vela/checkpoints/{key}/1-")),
                "{reference}"
            );
            core.prompt(&key, &format!("写文件 {key}")).unwrap();
            let request = wait_event(&core, &key, "permission.request");
            core.queue(&key, &format!("追问 {key}")).unwrap();
            pending.push((task, request));
        }
        assert_eq!(
            core.tasks()
                .unwrap()
                .iter()
                .filter(|task| task.state == "NEEDS_YOU")
                .count(),
            5
        );
        for (task, request) in pending.iter().rev() {
            let key = &task.id;
            assert!(core.sleep(key).is_err());
            assert!(core.archive(key).is_err());
            assert!(core.checkpoint(key, false).is_err());
            core.stop(key).unwrap();
            assert!(core
                .decide(request.data["reqId"].as_str().unwrap(), "allow_once")
                .is_err());
            let events = core.events(key, request.seq).unwrap();
            assert!(events
                .iter()
                .all(|event| event.task == *key && event.seq > request.seq));
            assert!(events.windows(2).all(|pair| pair[0].seq < pair[1].seq));
            let queued = events
                .iter()
                .find(|event| event.kind == "prompt.queued")
                .unwrap();
            assert_eq!(queued.data["text"], format!("追问 {key}"));
            assert_eq!(
                events
                    .iter()
                    .filter(|event| event.kind == "prompt.cancelled"
                        && event.data["queueId"] == queued.data["queueId"])
                    .count(),
                1
            );
            assert_eq!(
                events
                    .iter()
                    .filter(|event| event.kind == "permission.decision"
                        && event.data["decision"] == "deny"
                        && event.data["reqId"] == request.data["reqId"])
                    .count(),
                1
            );
            assert!(!events.iter().any(|event| event.data["queued"] == true));
            let occupied = TcpListener::bind(("127.0.0.1", task.ports["WEB_PORT"])).unwrap();
            assert!(core.sleep(key).is_err());
            assert_eq!(core.task(key).unwrap().slot, task.slot);
            drop(occupied);
            core.sleep(key).unwrap();
            assert!(core.task(key).unwrap().slot.is_none());
            core.wake(key).unwrap();
            assert_eq!(core.task(key).unwrap().branch, task.branch);
            core.archive(key).unwrap();
            assert!(!task.path.exists());
            assert!(core.wake(key).is_err());
        }
        assert!(core.tasks().unwrap().is_empty());
        assert!(ports.iter().all(|port| !port_open(port)));
    }

    #[test]
    fn terminals_are_interactive_isolated_and_reaped_with_their_task() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let first = core.create(&repo_id, "终端一", false).unwrap();
        let second = core.create(&repo_id, "终端二", false).unwrap();
        let first_pid = core.terminal_open(&first, 20, 80).unwrap();
        let second_pid = core.terminal_open(&second, 20, 80).unwrap();
        assert!(process_alive(first_pid) && process_alive(second_pid));
        core.terminal_write(&first, b"echo first-\xe4\xb8\xad\xe6\x96\x87\r\n")
            .unwrap();
        core.terminal_write(&second, b"echo second-only\r\n")
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let one = core.terminal_snapshot(&first).unwrap();
            let two = core.terminal_snapshot(&second).unwrap();
            if one.contains("first-中文") && two.contains("second-only") {
                assert!(!one.contains("second-only") && !two.contains("first-中文"));
                break;
            }
            assert!(Instant::now() < deadline, "终端未输出：{one}\n---\n{two}");
            std::thread::sleep(Duration::from_millis(50));
        }
        core.terminal_resize(&first, 30, 100).unwrap();
        assert_eq!(core.terminal_size(&first).unwrap(), (30, 100));
        core.terminal_write(&first, b"mode con\r\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let snapshot = core.terminal_snapshot(&first).unwrap();
            if snapshot.contains("100") && snapshot.contains("30") {
                break;
            }
            assert!(Instant::now() < deadline, "终端未应用尺寸：{snapshot}");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(core.sleep(&first).is_err(), "终端打开时不得休眠");
        assert!(core.archive(&first).is_err(), "终端打开时不得归档");
        // issue #137：终端可并发写工作区，创建与回滚检查点都必须拒绝。
        for restore in [false, true] {
            let error = core.checkpoint(&first, restore).unwrap_err().to_string();
            assert!(error.contains("关闭终端"), "{error}");
        }
        assert!(core.terminal_close(&first, "测试关闭").unwrap());
        assert!(!core.terminal_close(&first, "重复关闭").unwrap());
        assert!(!process_alive(first_pid));
        assert!(process_alive(second_pid));
        core.terminal_write(
            &second,
            b"powershell -NoProfile -Command \"$p=Start-Process powershell -ArgumentList '-NoProfile','-Command','Start-Sleep 30' -PassThru; Write-Output ('child='+$p.Id); Start-Sleep 30\"\r\n",
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let child_pid = loop {
            let snapshot = core.terminal_snapshot(&second).unwrap();
            if let Some(pid) = snapshot
                .split("child=")
                .filter_map(|tail| tail.split_whitespace().next())
                .filter(|pid| !pid.is_empty() && pid.chars().all(|c| c.is_ascii_digit()))
                .filter_map(|pid| pid.parse::<u32>().ok())
                .last()
            {
                break pid;
            }
            assert!(Instant::now() < deadline, "未取得终端子进程：{snapshot}");
            std::thread::sleep(Duration::from_millis(50));
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        while !process_alive(child_pid) {
            assert!(Instant::now() < deadline, "终端子进程未存活：{child_pid}");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(core.terminal_write(&first, b"echo closed\r\n").is_err());
        let events = core.events(&first, 0).unwrap();
        assert!(events
            .iter()
            .any(|event| event.kind == "terminal.opened" && event.data["pid"] == first_pid));
        assert!(events
            .iter()
            .any(|event| event.kind == "terminal.closed" && event.data["pid"] == first_pid));
        core.terminal_close(&second, "测试结束").unwrap();
        assert!(!process_alive(second_pid));
        assert!(!process_alive(child_pid), "Job Object 未回收终端子进程");
        assert!(!core.task(&first).unwrap().terminal_open);
    }

    #[test]
    fn adapter_version_drift_is_rejected_and_diagnosed() {
        let home = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let module = root
            .path()
            .join("node_modules")
            .join("@agentclientprotocol")
            .join("codex-acp");
        fs::create_dir_all(module.join("dist")).unwrap();
        let adapter = module.join("dist").join("index.js");
        fs::write(&adapter, "").unwrap();
        fs::write(
            module.join("package.json"),
            r#"{"name":"@agentclientprotocol/codex-acp","version":"2.14.1"}"#,
        )
        .unwrap();
        assert_eq!(
            acp::installed_version("codex-acp", &[adapter.to_string_lossy().into_owned()])
                .unwrap()
                .as_deref(),
            Some("2.14.1")
        );
        fs::write(
            module.join("package.json"),
            r#"{"name":"other","version":"2.14.1"}"#,
        )
        .unwrap();
        assert!(
            acp::installed_version("codex-acp", &[adapter.to_string_lossy().into_owned()]).is_err()
        );
        fs::write(
            module.join("package.json"),
            r#"{"name":"@agentclientprotocol/codex-acp","version":"2.14.2"}"#,
        )
        .unwrap();
        assert_eq!(
            acp::installed_version("codex-acp", &[adapter.to_string_lossy().into_owned()])
                .unwrap()
                .as_deref(),
            Some("2.14.2")
        );
        let path = home.path().to_owned();
        let core = Core::open(path.clone()).unwrap();
        let adapter = adapter.to_string_lossy().to_string();
        core.db().unwrap().execute("INSERT INTO engine_profiles(id,name,command,args_json,env_json,status,protocol_version,adapter_version,digest,reason,updated_at) VALUES('codex-acp','Codex','x',?1,'{}','verified',1,'2.14.1','x','',0) ON CONFLICT(id) DO UPDATE SET args_json=excluded.args_json,status='verified',protocol_version=1,adapter_version='2.14.1',digest='x',reason=''",[serde_json::to_string(&vec![adapter]).unwrap()]).unwrap();
        let report = Core::doctor_report(path).unwrap();
        let profile = report["acp"]["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|profile| profile["id"] == "codex-acp")
            .unwrap();
        assert_eq!(profile["status"], "failed");
        assert_eq!(profile["installedVersion"], "2.14.2");
        assert_eq!(profile["probedVersion"], "2.14.1");
    }

    #[test]
    #[ignore = "requires uvx, Python and the Serena 2.1.0 distribution"]
    fn live_serena_kernel_search_requires_approval_and_leaves_the_tree_clean() {
        verify_live_mcp(
            "serena",
            "search_for_pattern",
            json!({"relative_path":"README.md","substring_pattern":"base"}),
            &["README.md", "base"],
        );
    }

    #[test]
    #[ignore = "requires a local Playwright MCP distribution and matching browser"]
    fn live_playwright_mcp_reject_then_allow_isolated_tabs() {
        verify_live_mcp(
            "playwright",
            "browser_tabs",
            json!({"action":"list"}),
            &["about:blank"],
        );
    }

    fn verify_live_mcp(preset: &str, tool: &str, arguments: Value, expected: &[&str]) {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let server = core.add_mcp_template(preset).unwrap();
        let profile = core.probe_mcp(&server).unwrap();
        assert_eq!(profile.status, "verified", "{}", profile.reason);
        println!(
            "{preset} protocol={:?} {}",
            profile.protocol, profile.reason
        );
        fs::write(
            repo.path().join(".vela.local.yaml"),
            format!("mcpServers: [{server}]\n"),
        )
        .unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        let key = core
            .create_with_engine(&repo_id, preset, true, Some(kernel::ENGINE_ID))
            .unwrap();
        let task = core.task(&key).unwrap();
        if preset == "serena" {
            assert!(mcp::validate(&profile, &task.path, "rename_symbol", &json!({})).is_err());
            assert!(mcp::validate(
                &profile,
                &task.path,
                "search_for_pattern",
                &json!({"relative_path":"../outside"})
            )
            .is_err());
        }
        for allow in [false, true] {
            let cursor = core
                .events(&key, 0)
                .unwrap()
                .last()
                .map_or(0, |event| event.seq);
            core.prompt(&key, &format!("/mcp {server} {tool} {arguments}"))
                .unwrap();
            let request = wait_event_after(&core, &key, cursor, "permission.request");
            assert!(request.data["target"].as_str().unwrap().contains(tool));
            core.decide(
                request.data["reqId"].as_str().unwrap(),
                if allow { "allow_once" } else { "deny" },
            )
            .unwrap();
            let deadline = Instant::now() + Duration::from_secs(45);
            while core.active_turn(&key).is_some() {
                assert!(Instant::now() < deadline, "MCP 调用未结束");
                std::thread::sleep(Duration::from_millis(50));
            }
            let events = core.events(&key, cursor).unwrap();
            let reply = events
                .iter()
                .filter(|event| event.kind == "message.delta" && event.data["role"] != "user")
                .filter_map(|event| event.data["chunk"].as_str())
                .collect::<String>();
            if allow {
                assert!(expected.iter().all(|text| reply.contains(text)), "{reply}");
            } else {
                assert!(reply.contains("被拒绝"), "{reply}");
            }
            assert_eq!(
                events
                    .iter()
                    .filter(|event| event.kind == "mcp.tool_result")
                    .count(),
                usize::from(allow)
            );
            assert_eq!(
                git(
                    &task.path,
                    &["status", "--porcelain", "--untracked-files=all"]
                )
                .unwrap(),
                ""
            );
            assert!(!task.path.join(".serena").exists());
            assert!(core.policies().unwrap().is_empty());
        }
        core.archive(&key).unwrap();
    }

    #[test]
    fn acp_fixture_smoke_deny_allow_diff_and_commit() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let fixture = workspace::desktop().unwrap();
        let engine = core
            .add_engine("fixture", &fixture, &["--acp-fixture".into()])
            .unwrap();
        let profile = core.probe_engine(&engine).unwrap();
        assert_eq!(profile.status, "verified", "{}", profile.reason);
        let repo_id = core.register(repo.path()).unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        let key = core
            .create_with_engine(&repo_id, "ACP smoke", true, Some(&engine))
            .unwrap();
        let task = core.task(&key).unwrap();
        let file = task.path.join("vela-acp-probe.txt");
        for allow in [false, true] {
            let cursor = core
                .events(&key, 0)
                .unwrap()
                .last()
                .map_or(0, |event| event.seq);
            core.prompt(&key, "Write vela-acp-probe.txt").unwrap();
            let request = wait_event_after(&core, &key, cursor, "permission.request");
            assert_eq!(request.data["target"], "acp:edit:vela-acp-probe.txt");
            assert!(!file.exists());
            core.decide(
                request.data["reqId"].as_str().unwrap(),
                if allow { "allow_once" } else { "deny" },
            )
            .unwrap();
            wait(&core, &key);
            assert_eq!(file.exists(), allow);
        }
        assert_eq!(fs::read_to_string(&file).unwrap().trim(), "probe");
        let preview = core.preview_commit(&key).unwrap();
        assert!(preview.diff.contains("+probe"));
        assert_eq!(
            git(&task.path, &["status", "--porcelain"]).unwrap(),
            "?? vela-acp-probe.txt"
        );
        let oid = core.commit(&preview, "ACP fixture smoke").unwrap();
        assert_eq!(git(&task.path, &["rev-parse", "HEAD"]).unwrap(), oid);
        assert_ne!(git(repo.path(), &["rev-parse", "HEAD"]).unwrap(), oid);
        core.archive(&key).unwrap();
    }

    #[test]
    fn acp_unsupported_execute_permission_is_rejected_and_turn_continues() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let fixture = workspace::desktop().unwrap();
        let engine = core
            .add_engine(
                "fixture-execute",
                &fixture,
                &["--acp-fixture".into(), "--execute-permission-first".into()],
            )
            .unwrap();
        // The probe also meets the execute request first: it must be
        // rejected without failing the write-approval self-check.
        let profile = core.probe_engine(&engine).unwrap();
        assert_eq!(profile.status, "verified", "{}", profile.reason);
        let repo_id = core.register(repo.path()).unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        let key = core
            .create_with_engine(&repo_id, "ACP execute", true, Some(&engine))
            .unwrap();
        let task = core.task(&key).unwrap();
        core.prompt(&key, "Write vela-acp-probe.txt").unwrap();
        // Only the edit request reaches the user; the execute request
        // was auto-rejected and the turn carried on to ask about it.
        let request = wait_event(&core, &key, "permission.request");
        assert_eq!(request.data["target"], "acp:edit:vela-acp-probe.txt");
        let events = core.events(&key, 0).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "permission.request")
                .count(),
            1
        );
        assert!(
            events.iter().any(|event| event.kind == "message.delta"
                && event.data["role"] == "system"
                && event.data["chunk"]
                    .as_str()
                    .is_some_and(|chunk| chunk.contains("execute"))),
            "auto-rejection should be visible"
        );
        assert!(!task.path.join("vela-acp-execute-allowed.txt").exists());
        core.decide(request.data["reqId"].as_str().unwrap(), "deny")
            .unwrap();
        wait(&core, &key);
        assert!(!task.path.join("vela-acp-probe.txt").exists());
        assert!(!task.path.join("vela-acp-execute-allowed.txt").exists());
        core.archive(&key).unwrap();
    }

    #[test]
    fn managed_commit_confirms_exact_tree_and_leaves_main_unchanged() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let main = git(repo.path(), &["rev-parse", "HEAD"]).unwrap();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        let key = core.create(&repo_id, "本地提交", true).unwrap();
        let task = core.task(&key).unwrap();
        assert!(core.preview_commit(&key).is_err());
        fs::write(task.path.join("中文.txt"), "一\n").unwrap();
        let preview = core.preview_commit(&key).unwrap();
        assert!(preview.diff.contains("+一"));
        fs::write(task.path.join("中文.txt"), "二\n").unwrap();
        assert!(core.commit(&preview, "拒绝陈旧快照").is_err());
        assert_eq!(git(&task.path, &["rev-parse", "HEAD"]).unwrap(), main);
        let preview = core.preview_commit(&key).unwrap();
        let oid = core.commit(&preview, "中文提交").unwrap();
        assert_eq!(git(&task.path, &["rev-parse", "HEAD"]).unwrap(), oid);
        assert_eq!(git(&task.path, &["status", "--porcelain"]).unwrap(), "");
        assert_eq!(git(repo.path(), &["rev-parse", "HEAD"]).unwrap(), main);
        assert_eq!(wait_event(&core, &key, "git.committed").data["commit"], oid);
        core.archive(&key).unwrap();
    }

    #[test]
    fn doctor_reads_live_profiles_without_recovery_or_disclosing_environment() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().to_owned();
        assert_eq!(
            Core::doctor_report(path.clone()).unwrap()["acp"]["status"],
            "unconfigured"
        );
        assert!(!path.join("native.db").exists());
        let core = Core::open(path.clone()).unwrap();
        let repo = repo();
        let repo_id = core.register(repo.path()).unwrap();
        let task = core.create(&repo_id, "诊断", false).unwrap();
        let binary = workspace::desktop().unwrap();
        let id = core
            .add_engine_with_env(
                "检查",
                &binary,
                &["--acp-fixture".into()],
                &BTreeMap::from([("TEST_VAR".into(), "test-private-value".into())]),
            )
            .unwrap();
        core.db()
            .unwrap()
            .execute(
                "UPDATE engine_profiles SET args_json='[]' WHERE id=?",
                [&id],
            )
            .unwrap();
        let report = Core::doctor_report(path.clone()).unwrap();
        assert_eq!(
            report["home"].as_str(),
            Some(path.to_string_lossy().as_ref())
        );
        assert_eq!(core.doctor().unwrap()["home"], report["home"]);
        assert!(!report.to_string().contains("test-private-value"));
        assert!(report["acp"]["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|profile| profile["id"] == id
                && profile["digest"] == "changed"
                && profile["status"] == "failed"));
        assert_eq!(core.task(&task).unwrap().state, "WORKING");
        assert!(core
            .create_with_engine(&repo_id, "未准入", false, Some(&id))
            .is_err());
    }

    #[test]
    fn model_roundtrip_streams_tools_queues_and_counts_cached_input() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let task = core
            .create_with_engine(&repo_id, "模型", false, Some(kernel::ENGINE_ID))
            .unwrap();
        core.state(&task, "WORKING", "测试模型").unwrap();
        core.event(
            &task,
            "message.delta",
            json!({"turnId":"first","role":"user","chunk":"写入"}),
        )
        .unwrap();
        // Production builds kernel work from task.path; the approved-write
        // check compares against it, and repo.path() may differ in form on
        // Windows (git toplevel vs tempdir), so mirror production here.
        let cwd = core.task(&task).unwrap().path;
        core.start_locked(
            &task,
            Box::new(kernel::KernelWork::fixture("写入", &cwd).unwrap()),
            "first".into(),
        )
        .unwrap();
        let request = wait_event(&core, &task, "permission.request");
        assert!(!repo.path().join("fixture.txt").exists());
        core.queue(&task, "追问").unwrap();
        core.queue(&task, "/status").unwrap();
        core.decide(request.data["reqId"].as_str().unwrap(), "allow_once")
            .unwrap();
        wait(&core, &task);
        assert_eq!(
            fs::read_to_string(repo.path().join("fixture.txt")).unwrap(),
            "已批准"
        );
        let events = core.events(&task, 0).unwrap();
        let chunks: Vec<_> = events
            .iter()
            .filter(|event| event.data["role"] == "agent")
            .map(|event| event.data["chunk"].as_str().unwrap())
            .collect();
        assert!(chunks.len() <= 4, "{chunks:?}");
        assert!(chunks.last().unwrap().starts_with("status "));
        assert_eq!(chunks[..chunks.len() - 1].concat(), "中文回复中文回复");
        let counts: (i64,i64,i64) = core.db().unwrap().query_row("SELECT SUM(fresh_input_tokens),SUM(cached_input_tokens),SUM(output_tokens) FROM usage_ledger WHERE task_id=? AND model_id='model-jsonl'", [&task], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap();
        assert_eq!(counts, (9, 27, 6));
        core.prompt(&task, "/compact").unwrap();
        wait(&core, &task);
        let compact = wait_event(&core, &task, "kernel.compacted");
        assert_eq!(compact.data["removed"], 4);
        core.prompt(&task, "/status").unwrap();
        wait(&core, &task);
        assert_eq!(
            wait_event_after(&core, &task, compact.seq, "kernel.context").data["history"],
            0
        );
    }

    #[test]
    fn prompt_and_commit_are_rejected_while_a_kernel_turn_is_running() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        let task = core
            .create_with_engine(&repo_id, "并发", true, Some(kernel::ENGINE_ID))
            .unwrap();
        let cwd = core.task(&task).unwrap().path;
        fs::write(cwd.join("README.md"), "pending\n").unwrap();
        let preview = core.preview_commit(&task).unwrap();
        core.start(
            &task,
            Box::new(kernel::KernelWork::fixture("等待", &cwd).unwrap()),
        )
        .unwrap();
        let chunk = wait_event(&core, &task, "message.delta");
        assert!(core.active().unwrap().contains_key(&task));

        let prompt = core.prompt(&task, "在内核 turn 内再发一条").unwrap_err();
        assert!(
            prompt.to_string().contains("任务正在运行"),
            "prompt 应因 active 检查失败，实际：{prompt}"
        );
        let commit = core.commit(&preview, "不应提交").unwrap_err();
        assert!(
            commit
                .to_string()
                .contains("请先唤醒任务、停止执行并关闭终端"),
            "commit 应因 active 检查失败，实际：{commit}"
        );

        core.stop(&task).unwrap();
        assert!(!core
            .events(&task, chunk.seq)
            .unwrap()
            .iter()
            .any(|event| { event.kind == "prompt.dispatching" || event.kind == "git.committed" }));
    }

    #[test]
    fn model_invalid_json_and_stop_release_job_without_late_writes() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let task = core
            .create_with_engine(&repo_id, "中断", false, Some(kernel::ENGINE_ID))
            .unwrap();
        core.state(&task, "WORKING", "异常").unwrap();
        core.start(
            &task,
            Box::new(kernel::KernelWork::fixture("异常", repo.path()).unwrap()),
        )
        .unwrap();
        wait(&core, &task);
        let events = core.events(&task, 0).unwrap();
        assert!(events.iter().any(|event| event.data["chunk"]
            .as_str()
            .is_some_and(|text| text.contains("JSONL 格式无效"))));
        assert!(events.iter().any(|event| {
            event.kind == "kernel.interrupt"
                && event.data["kind"] == "model_error"
                && event.data["turnId"].is_string()
                && event.data["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("JSONL 格式无效"))
        }));
        core.start(
            &task,
            Box::new(kernel::KernelWork::fixture("等待", repo.path()).unwrap()),
        )
        .unwrap();
        let chunk = wait_event_after(&core, &task, events.last().unwrap().seq, "message.delta");
        let pid = chunk.data["chunk"].as_str().unwrap().parse().unwrap();
        assert!(process_alive(pid));
        core.stop(&task).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while process_alive(pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!process_alive(pid));
        let stopped = core.events(&task, chunk.seq).unwrap();
        assert!(!stopped.iter().any(|event| event.kind == "kernel.usage"));
        assert!(stopped.iter().any(|event| {
            event.kind == "kernel.interrupt"
                && event.data["kind"] == "user_stop"
                && event.data["reason"] == "已停止"
        }));
        assert_eq!(core.task(&task).unwrap().state, "READY_FOR_REVIEW");
    }

    struct IdleWork;

    impl Work for IdleWork {
        fn cancel(&mut self) {}
        fn join(self) {}
    }

    #[test]
    fn kernel_interrupt_is_isolated_to_builtin_engine() -> Result<()> {
        let home = tempfile::tempdir()?;
        let repo = repo();
        let core = Core::open(home.path().to_owned())?;
        let repo_id = core.register(repo.path())?;
        let fixture = workspace::desktop()?;
        let acp_engine = core.add_engine("fixture", &fixture, &["--acp-fixture".into()])?;
        core.probe_engine(&acp_engine)?;
        let cases = [
            ("mock-acp", None),
            ("fixture", Some(acp_engine.as_str())),
            (kernel::ENGINE_ID, Some(kernel::ENGINE_ID)),
        ];
        let mut tasks = Vec::new();
        for (label, engine) in cases {
            let task = core.create_with_engine(&repo_id, label, false, engine)?;
            tasks.push((label, task.clone()));
            for (kind, action) in [
                ("user_stop", "stop"),
                ("user_cancel", "cancel"),
                ("model_error", "error"),
            ] {
                core.start(&task, Box::new(IdleWork))?;
                let turn = core.active_turn(&task).context("缺少活动轮次")?;
                let cursor = core.events(&task, 0)?.last().map_or(0, |event| event.seq);
                match action {
                    "stop" => core.stop(&task)?,
                    "cancel" => core.cancel(&task)?,
                    _ => core.interrupt_with_kind(&task, Some(&turn), "model_error", "模型异常")?,
                }
                let events = core.events(&task, cursor)?;
                assert!(
                    events.iter().any(|event| {
                        event.kind == "message.delta" && event.data["role"] == "system"
                    }),
                    "{label} {kind} 缺少旧系统提示"
                );
                let interrupts: Vec<_> = events
                    .iter()
                    .filter(|event| event.kind == "kernel.interrupt")
                    .collect();
                if engine == Some(kernel::ENGINE_ID) {
                    assert_eq!(interrupts.len(), 1, "{label} {kind}");
                    assert_eq!(interrupts[0].data["kind"], kind);
                    assert_eq!(interrupts[0].data["turnId"], turn);
                    assert_eq!(
                        interrupts[0].data["reason"],
                        match action {
                            "stop" => "已停止",
                            "cancel" => "已取消",
                            _ => "模型异常",
                        }
                    );
                } else {
                    assert!(
                        interrupts.is_empty(),
                        "{label} {kind} 不应产生 kernel.interrupt"
                    );
                }
            }
            core.state(&task, "WORKING", "重启前")?;
        }
        let cursors: Vec<_> = tasks
            .iter()
            .map(|(_, task)| {
                core.events(task, 0)
                    .unwrap()
                    .last()
                    .map_or(0, |event| event.seq)
            })
            .collect();
        drop(core);
        let reopened = Core::open(home.path().to_owned())?;
        for ((label, task), cursor) in tasks.iter().zip(cursors) {
            let events = reopened.events(task, cursor)?;
            assert!(events
                .iter()
                .any(|event| { event.kind == "message.delta" && event.data["role"] == "system" }));
            let interrupts: Vec<_> = events
                .iter()
                .filter(|event| event.kind == "kernel.interrupt")
                .collect();
            if *label == kernel::ENGINE_ID {
                assert_eq!(interrupts.len(), 1, "{label} crash_reopen");
                assert_eq!(interrupts[0].data["kind"], "crash_reopen");
                assert!(interrupts[0].data["turnId"].is_string());
            } else {
                assert!(
                    interrupts.is_empty(),
                    "{label} crash_reopen 不应产生 kernel.interrupt"
                );
            }
            assert_eq!(reopened.task(task)?.state, "READY_FOR_REVIEW");
        }
        Ok(())
    }

    #[test]
    fn builtin_kernel_keeps_a_stable_prefix_and_runs_workspace_tools() {
        let repo = repo();
        fs::write(
            repo.path().join("AGENTS.md"),
            "# 仓库规则\n\n仅修改任务目录。\n",
        )
        .unwrap();
        fs::write(repo.path().join("notes.ts"), "const velaKernelProbe = 1;\n").unwrap();
        let tools = kernel::tools();
        let first = kernel::context_prefix(repo.path(), &tools).unwrap();
        let second = kernel::context_prefix(repo.path(), &tools).unwrap();
        assert!(first.len() >= 3);
        assert_eq!(first[0].content, second[0].content);
        assert_eq!(first[1].content, second[1].content);
        assert!(first.last().unwrap().content.contains("仅修改任务目录"));
        let dynamic = kernel::append_dynamic(first, "动态问题");
        assert_eq!(dynamic.len(), 4);
        assert!(dynamic.last().unwrap().content.ends_with("动态问题"));
        let glob = kernel::run_tool(repo.path(), "glob", &json!({"pattern":"notes.*"})).unwrap();
        assert!(glob["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| file.as_str() == Some("notes.ts")));
        let grep =
            kernel::run_tool(repo.path(), "grep", &json!({"query":"velaKernelProbe"})).unwrap();
        assert_eq!(grep["matches"][0]["path"], "notes.ts");
        assert!(kernel::run_tool(repo.path(), "read_file", &json!({"path":"../outside"})).is_err());
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("outside.ts"), "privateProbe").unwrap();
        let link = repo.path().join("linked");
        junction::create(outside.path(), &link).unwrap();
        fs::write(repo.path().join(".env.local"), "privateProbe").unwrap();
        assert!(kernel::run_tool(repo.path(), "read_file", &json!({"path":".env.local"})).is_err());
        assert!(kernel::run_tool(
            repo.path(),
            "write_file",
            &json!({"path":"notes.ts","content":"no"})
        )
        .is_err());
        assert_eq!(
            kernel::run_tool(repo.path(), "grep", &json!({"query":"privateProbe"})).unwrap()
                ["matches"],
            json!([])
        );
        assert_eq!(
            kernel::run_tool(repo.path(), "glob", &json!({"pattern":"outside.ts"})).unwrap()
                ["files"],
            json!([])
        );
        junction::delete(link).unwrap();
    }

    #[test]
    fn builtin_kernel_runs_a_task_through_normalized_events() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        fs::write(repo.path().join("notes.md"), "# note\n").unwrap();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let task = core
            .create_with_engine(&repo_id, "自研内核", false, Some(kernel::ENGINE_ID))
            .unwrap();
        assert_eq!(core.task(&task).unwrap().engine, kernel::ENGINE_ID);
        core.prompt(&task, "列出文件").unwrap();
        wait(&core, &task);
        let events = core.events(&task, 0).unwrap();
        assert!(events.iter().any(|event| event.kind == "kernel.context"));
        assert!(events
            .iter()
            .any(|event| event.kind == "tool.call" && event.data["name"] == "glob"));
        assert!(events.iter().any(|event| event.kind == "tool.result"));
        assert!(events.iter().any(|event| event.data["role"] == "agent"));
        assert!(core.remove_engine(kernel::ENGINE_ID).is_err());
    }

    #[test]
    fn builtin_kernel_status_compact_and_usage_ledger() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let task = core
            .create_with_engine(&repo_id, "内核命令", false, Some(kernel::ENGINE_ID))
            .unwrap();
        for (text, marker) in [("/status", "status "), ("/compact", "compact ")] {
            core.prompt(&task, text).unwrap();
            wait(&core, &task);
            let events = core.events(&task, 0).unwrap();
            assert!(events.iter().any(|event| {
                event.data["role"] == "agent"
                    && event.data["chunk"]
                        .as_str()
                        .is_some_and(|chunk| chunk.starts_with(marker))
            }));
        }
        let rows: i64 = core
            .db()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM usage_ledger WHERE task_id=?",
                [&task],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 2);
        assert_eq!(kernel::command("/status"), Some("status"));
        assert_eq!(kernel::command("/compact"), Some("compact"));
        assert!(kernel::command("hello").is_none());
    }

    #[test]
    fn builtin_kernel_write_file_requires_approval_and_honors_session_grant() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let task = core
            .create_with_engine(&repo_id, "内核写入", false, Some(kernel::ENGINE_ID))
            .unwrap();
        let file = core.task(&task).unwrap().path.join("kernel.txt");
        core.prompt(&task, "写文件 kernel.txt 内容: hello").unwrap();
        let request = wait_event_after(&core, &task, 0, "permission.request");
        core.decide(request.data["reqId"].as_str().unwrap(), "deny")
            .unwrap();
        wait(&core, &task);
        assert!(!file.exists());
        let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
        core.prompt(&task, "写文件 kernel.txt 内容: hello").unwrap();
        let request = wait_event_after(&core, &task, cursor, "permission.request");
        core.decide(request.data["reqId"].as_str().unwrap(), "allow_once")
            .unwrap();
        wait(&core, &task);
        assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
        let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
        core.prompt(&task, "写文件 kernel.txt 内容: hello").unwrap();
        let request = wait_event_after(&core, &task, cursor, "permission.request");
        core.decide(request.data["reqId"].as_str().unwrap(), "allow_session")
            .unwrap();
        wait(&core, &task);
        assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
        let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
        core.prompt(&task, "写文件 kernel.txt 内容: hello").unwrap();
        wait(&core, &task);
        assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
        assert!(!core
            .events(&task, cursor)
            .unwrap()
            .iter()
            .any(|event| event.kind == "permission.request"));
        // 会话授权绑定内容哈希：同路径换内容重新审批（issue #95）。
        let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
        core.prompt(&task, "写文件 kernel.txt 内容: changed")
            .unwrap();
        let request = wait_event_after(&core, &task, cursor, "permission.request");
        assert_eq!(request.data["detail"]["kind"], "write_file");
        assert!(request.data["detail"].get("preview").is_none());
        let pending = core.pending_approval(&task).unwrap().unwrap();
        assert_eq!(
            pending.detail.as_ref().unwrap()["preview"].as_str(),
            Some("changed")
        );
        core.decide(request.data["reqId"].as_str().unwrap(), "deny")
            .unwrap();
        wait(&core, &task);
        assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
        // 敏感路径不提供会话授权，每次单独确认（issue #95）。
        let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
        core.prompt(&task, "写文件 AGENTS.md 内容: injected")
            .unwrap();
        let request = wait_event_after(&core, &task, cursor, "permission.request");
        assert_eq!(request.data["allowSessionOption"], false);
        assert_eq!(request.data["detail"]["sensitive"], true);
        assert!(core
            .decide(request.data["reqId"].as_str().unwrap(), "allow_session")
            .is_err());
        core.decide(request.data["reqId"].as_str().unwrap(), "deny")
            .unwrap();
        wait(&core, &task);
        assert!(!core.task(&task).unwrap().path.join("AGENTS.md").exists());
    }

    #[test]
    fn acp_probe_verifies_permission_coverage_and_rejects_non_adapters() {
        let home = tempfile::tempdir().unwrap();
        let core = Core::open(home.path().to_owned()).unwrap();
        let fixture = workspace::desktop().unwrap();
        let fixture = core
            .add_engine("fixture", &fixture, &["--acp-fixture".into()])
            .unwrap();
        let verified = core.probe_engine(&fixture).unwrap();
        assert_eq!(verified.status, "verified");
        assert_eq!(verified.protocol, Some(1));
        assert!(verified.reason.contains("写入审批=true"));
        let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32")
            .join("cmd.exe");
        let failed = core
            .add_engine("not-acp", &shell, &["/c".into(), "exit".into()])
            .unwrap();
        let failed = core.probe_engine(&failed).unwrap();
        assert_eq!(failed.status, "failed");
        assert!(failed.reason.contains("超时") || failed.reason.contains("退出"));
        assert!(core
            .add_engine("relative", Path::new("vela.exe"), &[])
            .is_err());
        assert!(core.probe_engine("missing").is_err());
        assert!(core.remove_engine("mock-acp").is_err());
    }

    #[test]
    fn acp_failed_load_rebuilds_only_prior_turns() {
        check_failed_load(true);
    }

    #[test]
    fn acp_failed_load_stops_when_recovery_is_unavailable() {
        check_failed_load(false);
    }

    fn check_failed_load(supports_system: bool) {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let fixture = workspace::desktop().unwrap();
        let mut args = vec!["--acp-fixture".into(), "--fail-load".into()];
        if !supports_system {
            args.push("--no-system".into());
        }
        let engine = core.add_engine("fixture", &fixture, &args).unwrap();
        core.probe_engine(&engine).unwrap();
        let task = core
            .create_with_engine(&repo_id, "恢复", false, Some(&engine))
            .unwrap();
        core.prompt(&task, "上一轮").unwrap();
        wait(&core, &task);
        let original = core.external_session(&task).unwrap().unwrap();
        let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
        core.prompt(&task, "本轮唯一标记").unwrap();
        wait(&core, &task);
        let events = core.events(&task, cursor).unwrap();
        let session = events.iter().find(|event| event.kind == "acp.session");
        let recovered = events.iter().find(|event| event.kind == "acp.recovered");
        let reply = events.iter().find(|event| event.data["role"] == "agent");
        if supports_system {
            assert_eq!(session.unwrap().data["restored"], false);
            assert_eq!(recovered.unwrap().data["previousSession"], original);
            assert_ne!(core.external_session(&task).unwrap().unwrap(), original);
            let text = reply.unwrap().data["chunk"].as_str().unwrap();
            assert!(text.contains("上一轮"));
            assert_eq!(text.matches("本轮唯一标记").count(), 1);
        } else {
            assert!(session.is_none() && recovered.is_none() && reply.is_none());
            assert_eq!(core.external_session(&task).unwrap().unwrap(), original);
            assert!(events.iter().any(|event| event.data["role"] == "system"
                && event.data["chunk"].as_str().unwrap().contains("无法回退")));
        }
    }

    #[test]
    fn verified_acp_engine_runs_a_task_and_unverified_engines_cannot_be_selected() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let fixture = workspace::desktop().unwrap();
        let engine = core
            .add_engine("fixture", &fixture, &["--acp-fixture".into()])
            .unwrap();
        core.probe_engine(&engine).unwrap();
        let task = core
            .create_with_engine(&repo_id, "ACP 任务", false, Some(&engine))
            .unwrap();
        assert_eq!(core.task(&task).unwrap().engine, engine);
        core.prompt(&task, "你好").unwrap();
        wait(&core, &task);
        let events = core.events(&task, 0).unwrap();
        assert!(events.iter().any(|event| {
            event.data["role"] == "agent"
                && event.data["chunk"]
                    .as_str()
                    .is_some_and(|text| text.contains("收到：你好"))
        }));
        let cursor = events.last().unwrap().seq;
        core.prompt(&task, "第二次").unwrap();
        wait(&core, &task);
        let restored = core.events(&task, cursor).unwrap();
        assert!(restored
            .iter()
            .any(|event| event.kind == "acp.session" && event.data["restored"] == true));
        let cursor = restored.last().unwrap().seq;
        core.prompt(&task, "写文件").unwrap();
        let request = wait_event_after(&core, &task, cursor, "permission.request");
        core.queue(&task, "排队第一条").unwrap();
        core.queue(&task, "排队第二条").unwrap();
        core.decide(request.data["reqId"].as_str().unwrap(), "deny")
            .unwrap();
        wait(&core, &task);
        let replies = core.events(&task, request.seq).unwrap();
        let replies: Vec<_> = replies
            .iter()
            .filter(|event| event.data["role"] == "agent")
            .map(|event| event.data["chunk"].as_str().unwrap())
            .collect();
        assert_eq!(replies, ["收到：排队第一条", "收到：排队第二条"]);
        // Successfully transmitted queued prompts are recorded as sent
        // exactly once each.
        let sent: Vec<_> = core
            .events(&task, request.seq)
            .unwrap()
            .iter()
            .filter(|event| event.data["queued"] == true)
            .map(|event| event.data["chunk"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(sent, ["排队第一条", "排队第二条"]);
        let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32")
            .join("cmd.exe");
        let bad = core
            .add_engine("bad", &shell, &["/c".into(), "exit".into()])
            .unwrap();
        core.probe_engine(&bad).unwrap();
        assert!(core
            .create_with_engine(&repo_id, "bad", false, Some(&bad))
            .is_err());
    }

    #[test]
    fn acp_queued_follow_up_is_not_sent_when_adapter_fails_to_initialize() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let fixture = workspace::desktop().unwrap();
        // The adapter initializes for the first turn, then fails to
        // initialize for the queued turn's fresh process.
        let engine = core
            .add_engine(
                "fixture",
                &fixture,
                &[
                    "--acp-fixture".into(),
                    "--fail-initialize-after-first".into(),
                ],
            )
            .unwrap();
        core.probe_engine(&engine).unwrap();
        let task = core
            .create_with_engine(&repo_id, "ACP 排队失败", false, Some(&engine))
            .unwrap();
        core.prompt(&task, "写文件").unwrap();
        let request = wait_event(&core, &task, "permission.request");
        core.queue(&task, "排队追问").unwrap();
        core.queue(&task, "排队第二条").unwrap();
        core.decide(request.data["reqId"].as_str().unwrap(), "deny")
            .unwrap();
        // The queued turn's adapter cannot initialize: the follow-up must
        // settle as delivery-unknown, never as a sent user message, and
        // the still-queued second prompt is cancelled.
        wait_event_after(&core, &task, request.seq, "prompt.delivery_unknown");
        wait(&core, &task);
        let events = core.events(&task, request.seq).unwrap();
        assert!(
            !events.iter().any(|event| event.data["queued"] == true),
            "未送达的追问不得写入已发送对话：{events:?}"
        );
        let unknown: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "prompt.delivery_unknown")
            .map(|event| event.data["text"].as_str().unwrap())
            .collect();
        assert_eq!(unknown, ["排队追问"]);
        let cancelled: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "prompt.cancelled")
            .map(|event| event.data["text"].as_str().unwrap())
            .collect();
        assert_eq!(cancelled, ["排队第二条"]);
    }

    #[test]
    fn acp_permission_denial_prevents_writes_and_allow_once_permits_one_write() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let fixture = workspace::desktop().unwrap();
        let engine = core
            .add_engine("fixture", &fixture, &["--acp-fixture".into()])
            .unwrap();
        core.probe_engine(&engine).unwrap();
        let task = core
            .create_with_engine(&repo_id, "ACP 审批", false, Some(&engine))
            .unwrap();
        let file = repo.path().join("vela-acp-probe.txt");
        for allow in [false, true] {
            let cursor = core
                .events(&task, 0)
                .unwrap()
                .last()
                .map_or(0, |event| event.seq);
            core.prompt(&task, "写文件").unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            let request = loop {
                if let Some(event) = core
                    .events(&task, cursor)
                    .unwrap()
                    .into_iter()
                    .rev()
                    .find(|event| event.kind == "permission.request")
                {
                    break event;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(20));
            };
            core.decide(
                request.data["reqId"].as_str().unwrap(),
                if allow { "allow_once" } else { "deny" },
            )
            .unwrap();
            wait(&core, &task);
            if allow {
                assert_eq!(fs::read_to_string(&file).unwrap(), "probe");
                fs::remove_file(&file).unwrap();
            } else {
                assert!(!file.exists());
            }
        }
    }

    #[test]
    fn approvals_match_only_the_active_turn_and_exact_grant_target() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let task = core.create(&repo_id, "授权范围", false).unwrap();
        let (cancel, stopped) = std::sync::mpsc::channel();
        core.start(&task, Box::new(jobs::Cancel(cancel, stopped)))
            .unwrap();
        core.set_policy("private:*", "Deny", "保护私有目录")
            .unwrap();
        let target = "edit:notes_1%";
        let answer = core.request_approval(&task, None, "first", target).unwrap();
        let first = core
            .events(&task, 0)
            .unwrap()
            .into_iter()
            .find(|event| event.data["reqId"] == "first")
            .unwrap();
        assert_eq!(first.data["ruleName"], "NATIVE_APPROVAL");
        assert!(first.data.get("turnId").is_none() && first.data.get("callId").is_none());
        core.decide("first", "allow_session").unwrap();
        assert_eq!(answer.blocking_recv().unwrap(), "allow_session");
        assert!(core
            .request_approval(&task, Some("stale"), "old", target)
            .is_err());
        for other in ["edit:notesA1%", "edit:notes_1%.txt", "other:edit:notes_1%"] {
            let request = id();
            let answer = core.request_approval(&task, None, &request, other).unwrap();
            core.decide(&request, "deny").unwrap();
            assert_eq!(answer.blocking_recv().unwrap(), "deny");
        }
        let rule = core.set_policy("edit:*", "Ask", "逐次确认").unwrap();
        core.set_policy("*", "Allow", "普通操作").unwrap();
        let answer = core.request_approval(&task, None, "ask", target).unwrap();
        let request = core
            .events(&task, 0)
            .unwrap()
            .into_iter()
            .find(|event| event.data["reqId"] == "ask")
            .unwrap();
        assert_eq!(request.data["ruleName"], rule);
        assert_eq!(request.data["reason"], "逐次确认");
        core.set_policy("edit:*", "Deny", "禁止编辑").unwrap();
        core.decide("ask", "allow_once").unwrap();
        assert_eq!(answer.blocking_recv().unwrap(), "deny");
        assert_eq!(core.ask(&task, "again", target).unwrap(), "deny");
        core.stop(&task).unwrap();
        assert!(core.request_approval(&task, None, "late", target).is_err());
    }

    #[test]
    fn approval_timeout_settles_non_kernel_pending_as_deny() {
        // ACP approvals have no kernel call; their timeout must
        // still settle the pending entry exactly once (issue #117),
        // so a late click cannot revive an abandoned approval.
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let task = core.create(&repo_id, "ACP 审批超时", false).unwrap();
        let (cancel, stopped) = std::sync::mpsc::channel();
        core.start(&task, Box::new(jobs::Cancel(cancel, stopped)))
            .unwrap();
        let turn = core.active_turn(&task).unwrap();
        let answer = core
            .request_approval(&task, Some(&turn), "acp-timeout", "acp:edit:notes.txt")
            .unwrap();
        core.decide_from(
            "acp-timeout",
            "deny",
            DecisionSource::Timeout {
                task: &task,
                turn: &turn,
            },
        )
        .unwrap();
        assert_eq!(answer.blocking_recv().unwrap(), "deny");
        assert!(core.pending_approval(&task).unwrap().is_none());
        let decision = core
            .events(&task, 0)
            .unwrap()
            .into_iter()
            .find(|event| {
                event.kind == "permission.decision" && event.data["reqId"] == "acp-timeout"
            })
            .unwrap();
        assert_eq!(decision.data["decision"], "deny");
        assert_eq!(decision.data["decidedBy"], "timeout");
        assert_eq!(decision.data["reason"], "审批超时");
        assert!(core.decide("acp-timeout", "allow_once").is_err());
        core.stop(&task).unwrap();
    }

    #[test]
    fn removing_missing_engine_mcp_or_policy_errors_instead_of_fake_success() {
        // issue #170：id 过期/打错时 DELETE 影响 0 行，不得报删除成功，
        // 也不得推进 revision 让界面误以为状态已变化。
        let home = tempfile::tempdir().unwrap();
        let core = Core::open(home.path().to_owned()).unwrap();
        let revision = core.revision();
        assert!(core.remove_engine("missing-engine").is_err());
        assert!(core.remove_mcp("missing-mcp").is_err());
        assert!(core.remove_policy("missing-policy").is_err());
        assert_eq!(core.revision(), revision);

        {
            let db = core.db().unwrap();
            db.execute(
                "INSERT INTO engine_profiles(id,name,command,args_json,env_json,status,digest,reason,updated_at) VALUES('engine-1','引擎','/bin/true','[]','{}','unverified','','',0)",
                [],
            )
            .unwrap();
            db.execute(
                "INSERT INTO mcp_profiles(id,name,command,args_json,preset,status,digest,reason,updated_at) VALUES('mcp-1','MCP','/bin/true','[]','','unverified','','',0)",
                [],
            )
            .unwrap();
        }
        let policy = core.set_policy("mcp:*", "Deny", "禁止派发").unwrap();
        core.remove_engine("engine-1").unwrap();
        core.remove_mcp("mcp-1").unwrap();
        core.remove_policy(&policy).unwrap();
        // 已删除后再删同样必须报错，而不是假成功。
        assert!(core.remove_engine("engine-1").is_err());
        assert!(core.remove_mcp("mcp-1").is_err());
        assert!(core.remove_policy(&policy).is_err());
    }

    #[test]
    fn policy_pattern_star_wildcard_and_percent_underscore_are_literal() {
        // 界面提示的 `*` 必须真的通配（旧版 LIKE 里只是字面量，Deny 静默失效）
        assert!(policy_pattern_matches(
            "mcp:prompt_send:*",
            "mcp:prompt_send:task-1",
            false
        ));
        assert!(policy_pattern_matches("*", "anything", false));
        assert!(policy_pattern_matches("a*c", "abbbc", false));
        assert!(!policy_pattern_matches("a*c", "abbbd", false));
        // `%`、`_` 是字面量，精确 Allow 不得被放大成通配
        assert!(policy_pattern_matches(
            "edit:notes_1%",
            "edit:notes_1%",
            false
        ));
        assert!(!policy_pattern_matches(
            "edit:notes_1%",
            "edit:notesA1xyz",
            false
        ));
        assert!(!policy_pattern_matches("edit:%", "edit:anything", false));
        // 大小写敏感（LIKE 对 ASCII 不敏感）
        assert!(!policy_pattern_matches("MCP:*", "mcp:prompt_send:t", false));
        // `?` 单字符，`\\*` 是字面星号
        assert!(policy_pattern_matches("edit:notes?", "edit:notes1", false));
        assert!(!policy_pattern_matches(
            "edit:notes?",
            "edit:notes12",
            false
        ));
        assert!(policy_pattern_matches(
            "edit:notes\\*",
            "edit:notes*",
            false
        ));
        assert!(!policy_pattern_matches(
            "edit:notes\\*",
            "edit:notes1",
            false
        ));
    }

    #[test]
    fn legacy_like_policy_patterns_migrate_without_losing_deny() {
        let home = tempfile::tempdir().unwrap();
        let core = Core::open(home.path().to_owned()).unwrap();
        {
            let db = core.db().unwrap();
            for (id, pattern) in [
                ("legacy-percent", "kernel:vela_create:%"),
                ("legacy-star", "mcp:prompt_send:*"),
                ("legacy-underscore", "edit:notes_1%"),
            ] {
                db.execute(
                    "INSERT INTO operator_policies(id,scope,action_pattern,decision,reason,created_at,pattern_syntax) VALUES(?1,'global',?2,'Deny','旧版规则',1,0)",
                    params![id, pattern],
                )
                .unwrap();
            }
            migrate_legacy_policy_patterns(&db).unwrap();
            let mut stmt = db
                .prepare("SELECT action_pattern FROM operator_policies")
                .unwrap();
            let patterns: Vec<String> = stmt
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            drop(stmt);
            assert!(patterns.contains(&"kernel:vela?create:*".to_owned()));
            assert!(patterns.contains(&"mcp:prompt?send:*".to_owned()));
            assert!(patterns.contains(&"edit:notes?1*".to_owned()));
            // 迁移后旧 Deny 仍命中，且按直觉写的 `*` 规则开始生效
            assert_eq!(
                matching_policy(&db, "kernel:vela_create:标题")
                    .unwrap()
                    .unwrap()
                    .0,
                "legacy-percent"
            );
            assert_eq!(
                matching_policy(&db, "mcp:prompt_send:task-1")
                    .unwrap()
                    .unwrap()
                    .0,
                "legacy-star"
            );
        }
        // 新写入的精确 pattern 含 `%_` 时不通配
        core.set_policy("file:read_1%", "Allow", "精确允许")
            .unwrap();
        let db = core.db().unwrap();
        assert!(matching_policy(&db, "file:read_1%").unwrap().is_some());
        assert!(matching_policy(&db, "file:readA1xyz").unwrap().is_none());
    }

    #[test]
    fn legacy_allow_star_migrates_to_literal_not_wildcard() {
        // 旧版 LIKE 下 `*` 是字面量：旧 Allow `mcp:prompt_send:*` 从未命中，
        // 迁移后不得放大成通配免审通道（issue #224）；Deny/Ask 的 `*` 仍按
        // 界面直觉转通配，旧 `%` 本就是通配、迁移后保持通配。
        let home = tempfile::tempdir().unwrap();
        let core = Core::open(home.path().to_owned()).unwrap();
        let db = core.db().unwrap();
        for (id, pattern, decision) in [
            ("legacy-allow-star", "mcp:prompt_send:*", "Allow"),
            ("legacy-allow-write", "kernel:write_file:*", "Allow"),
            ("legacy-ask-star", "mcp:ask_send:*", "Ask"),
            ("legacy-allow-percent", "file:read:%", "Allow"),
        ] {
            db.execute(
                "INSERT INTO operator_policies(id,scope,action_pattern,decision,reason,created_at,pattern_syntax) VALUES(?1,'global',?2,?3,'旧版规则',1,0)",
                params![id, pattern, decision],
            )
            .unwrap();
        }
        migrate_legacy_policy_patterns(&db).unwrap();
        let migrated = |id: &str| {
            db.query_row(
                "SELECT action_pattern FROM operator_policies WHERE id=?1",
                [id],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
        };
        assert_eq!(migrated("legacy-allow-star"), "mcp:prompt?send:\\*");
        assert_eq!(migrated("legacy-allow-write"), "kernel:write?file:\\*");
        assert_eq!(migrated("legacy-ask-star"), "mcp:ask?send:*");
        assert_eq!(migrated("legacy-allow-percent"), "file:read:*");
        // 迁移后的 Allow 只命中字面 `*`，不放行任意任务/任意路径
        assert!(matching_policy(&db, "mcp:prompt_send:task-1")
            .unwrap()
            .is_none());
        assert!(matching_policy(&db, "kernel:write_file:AGENTS.md")
            .unwrap()
            .is_none());
        assert_eq!(
            matching_policy(&db, "mcp:prompt_send:*")
                .unwrap()
                .unwrap()
                .1,
            "Allow"
        );
        // Ask 的 `*` 与 Allow 的旧 `%` 迁移后仍通配
        assert_eq!(
            matching_policy(&db, "mcp:ask_send:task-1")
                .unwrap()
                .unwrap()
                .1,
            "Ask"
        );
        assert_eq!(
            matching_policy(&db, "file:read:anything")
                .unwrap()
                .unwrap()
                .1,
            "Allow"
        );
    }

    #[test]
    fn legacy_uppercase_policy_migration_keeps_ascii_case_insensitive() {
        // 旧版 LIKE 对 ASCII 大小写不敏感：含大写字母的旧 Deny/Ask 迁移后若变
        // 大小写敏感，会不再命中小写 target 而静默失效（issue #226）。迁移结果
        // 标 pattern_syntax=2 保留不敏感；新建规则仍大小写敏感。旧 Allow 的
        // 不敏感本就实际生效，保留它不算放大授权（与 #224 的字面 `*` 不同）。
        let home = tempfile::tempdir().unwrap();
        let core = Core::open(home.path().to_owned()).unwrap();
        let db = core.db().unwrap();
        for (id, pattern, decision) in [
            ("legacy-upper-deny", "MCP:%", "Deny"),
            ("legacy-mixed-deny", "Kernel:Vela_Create:%", "Deny"),
            ("legacy-upper-file", "kernel:WRITE_FILE:AGENTS.MD", "Deny"),
            ("legacy-upper-allow", "FILE:READ:%", "Allow"),
            ("legacy-nonascii", "edit:\u{c4}nderung%", "Deny"),
        ] {
            db.execute(
                "INSERT INTO operator_policies(id,scope,action_pattern,decision,reason,created_at,pattern_syntax) VALUES(?1,'global',?2,?3,'旧版规则',1,0)",
                params![id, pattern, decision],
            )
            .unwrap();
        }
        migrate_legacy_policy_patterns(&db).unwrap();
        let syntax: i64 = db
            .query_row(
                "SELECT pattern_syntax FROM operator_policies WHERE id='legacy-upper-deny'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(syntax, 2);
        // 迁移后的大写 Deny 仍命中小写 target
        assert_eq!(
            matching_policy(&db, "mcp:prompt_send:task-1")
                .unwrap()
                .unwrap()
                .0,
            "legacy-upper-deny"
        );
        assert_eq!(
            matching_policy(&db, "kernel:vela_create:标题")
                .unwrap()
                .unwrap()
                .0,
            "legacy-mixed-deny"
        );
        assert_eq!(
            matching_policy(&db, "kernel:write_file:agents.md")
                .unwrap()
                .unwrap()
                .0,
            "legacy-upper-file"
        );
        // 旧 Allow 的大小写不敏感本就生效，迁移后保持
        assert_eq!(
            matching_policy(&db, "file:read:notes.txt")
                .unwrap()
                .unwrap()
                .1,
            "Allow"
        );
        // 只保留 ASCII 不敏感（与 SQLite LIKE 一致）：非 ASCII 大小写仍敏感
        assert!(matching_policy(&db, "edit:\u{e4}nderung")
            .unwrap()
            .is_none());
        assert!(matching_policy(&db, "edit:\u{c4}nderung")
            .unwrap()
            .is_some());
        drop(db);
        // 新建规则大小写敏感，不受旧规则标记影响
        core.set_policy("ACP:*", "Deny", "新规则").unwrap();
        let db = core.db().unwrap();
        assert!(matching_policy(&db, "acp:prompt_send:task-1")
            .unwrap()
            .is_none());
        assert!(matching_policy(&db, "ACP:prompt_send:task-1")
            .unwrap()
            .is_some());
    }

    #[test]
    fn operator_deny_is_loud_and_session_grants_cannot_override_it() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let fixture = workspace::desktop().unwrap();
        let engine = core
            .add_engine("fixture", &fixture, &["--acp-fixture".into()])
            .unwrap();
        core.probe_engine(&engine).unwrap();
        let task = core
            .create_with_engine(&repo_id, "策略", false, Some(&engine))
            .unwrap();
        core.prompt(&task, "写文件").unwrap();
        let request = wait_event(&core, &task, "permission.request");
        core.decide(request.data["reqId"].as_str().unwrap(), "allow_session")
            .unwrap();
        wait(&core, &task);
        let policy = core
            .set_policy("*vela-acp-probe.txt*", "Deny", "L3 禁止写入探针文件")
            .unwrap();
        let grants: i64 = core
            .db()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM session_grants", [], |row| row.get(0))
            .unwrap();
        assert_eq!(grants, 1);
        let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
        core.prompt(&task, "写文件").unwrap();
        wait(&core, &task);
        let events = core.events(&task, cursor).unwrap();
        let decision = events
            .iter()
            .find(|event| event.kind == "permission.decision")
            .unwrap();
        assert_eq!(decision.data["decision"], "deny");
        assert_eq!(decision.data["decidedBy"], "operator_policy");
        assert_eq!(decision.data["rule"], policy);
        assert_eq!(decision.data["reason"], "L3 禁止写入探针文件");
        assert!(!events
            .iter()
            .any(|event| event.kind == "permission.request"));
        assert!(events
            .iter()
            .any(|event| event.data["chunk"].as_str() == Some("L3 硬拦截：L3 禁止写入探针文件")));
        assert_eq!(core.policies().unwrap().len(), 1);
        core.remove_policy(&policy).unwrap();
        assert!(core.policies().unwrap().is_empty());
    }

    #[test]
    fn allow_session_grant_reuses_approval_without_a_new_prompt() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let fixture = workspace::desktop().unwrap();
        let engine = core
            .add_engine("fixture", &fixture, &["--acp-fixture".into()])
            .unwrap();
        core.probe_engine(&engine).unwrap();
        let task = core
            .create_with_engine(&repo_id, "会话授权", false, Some(&engine))
            .unwrap();
        core.prompt(&task, "写文件").unwrap();
        let request = wait_event(&core, &task, "permission.request");
        core.decide(request.data["reqId"].as_str().unwrap(), "allow_session")
            .unwrap();
        wait(&core, &task);
        let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
        core.prompt(&task, "写文件").unwrap();
        wait(&core, &task);
        let events = core.events(&task, cursor).unwrap();
        assert!(!events
            .iter()
            .any(|event| event.kind == "permission.request"));
        assert!(events.iter().any(|event| {
            event.kind == "permission.decision" && event.data["decidedBy"] == "session_grant"
        }));
        assert!(repo.path().join("vela-acp-probe.txt").exists());
        let policies: i64 = core
            .db()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM operator_policies", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(policies, 0, "会话授权不得修改全局策略");
        let grants: i64 = core
            .db()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM session_grants", [], |row| row.get(0))
            .unwrap();
        assert_eq!(grants, 1);
    }

    #[test]
    fn verified_mcp_server_is_not_exposed_directly_to_acp_sessions() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let templates = core.mcp_templates();
        assert_eq!(templates.len(), 2);
        assert!(templates.iter().any(|template| template.preset == "serena"));
        assert!(templates
            .iter()
            .any(|template| template.preset == "playwright"));
        let repo_id = core.register(repo.path()).unwrap();
        let fixture = workspace::desktop().unwrap();
        let mcp = core
            .add_mcp("fixture", &fixture, &["--mcp-fixture".into()], "test")
            .unwrap();
        let mcp = core.probe_mcp(&mcp).unwrap();
        assert_eq!(mcp.status, "verified");
        assert_eq!(mcp.protocol.as_deref(), Some(mcp::PROTOCOL));
        assert!(mcp.reason.contains("tools=1"));
        let engine = core
            .add_engine("fixture", &fixture, &["--acp-fixture".into()])
            .unwrap();
        core.probe_engine(&engine).unwrap();
        let task = core
            .create_with_engine(&repo_id, "MCP", false, Some(&engine))
            .unwrap();
        core.prompt(&task, "你好").unwrap();
        wait(&core, &task);
        assert!(core
            .events(&task, 0)
            .unwrap()
            .iter()
            .any(|event| { event.kind == "acp.session" && event.data["mcpServers"] == 0 }));
        let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32")
            .join("cmd.exe");
        let bad = core
            .add_mcp("bad", &shell, &["/c".into(), "exit".into()], "")
            .unwrap();
        assert_eq!(core.probe_mcp(&bad).unwrap().status, "failed");
    }

    #[test]
    fn mcp_tools_call_uses_approval_and_session_grant() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let fixture = workspace::desktop().unwrap();
        let server = core
            .add_mcp("fixture", &fixture, &["--mcp-fixture".into()], "test")
            .unwrap();
        core.probe_mcp(&server).unwrap();
        let task = core.create(&repo_id, "MCP 调用", false).unwrap();
        let (cancel, stopped) = std::sync::mpsc::channel();
        core.start(&task, Box::new(jobs::Cancel(cancel, stopped)))
            .unwrap();
        assert!(core.mcp_call(&task, &server, "echo", &json!({})).is_err());
        fs::write(
            repo.path().join(".vela.yaml"),
            format!("mcpServers: [{server}]\n"),
        )
        .unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        let worker = core.clone();
        let call_task = task.clone();
        let call_server = server.clone();
        let call = std::thread::spawn(move || {
            worker.mcp_call(&call_task, &call_server, "echo", &json!({"text":"你好"}))
        });
        let request = wait_event(&core, &task, "permission.request");
        assert!(request.data["target"].as_str().unwrap().contains("echo"));
        core.decide(request.data["reqId"].as_str().unwrap(), "allow_session")
            .unwrap();
        let result = call.join().unwrap().unwrap();
        assert_eq!(result["content"][0]["text"], "echo:你好");
        let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
        let second = core
            .mcp_call(&task, &server, "echo", &json!({"text":"你好"}))
            .unwrap();
        assert_eq!(second["content"][0]["text"], "echo:你好");
        let events = core.events(&task, cursor).unwrap();
        assert!(!events
            .iter()
            .any(|event| event.kind == "permission.request"));
        assert!(events.iter().any(|event| {
            event.kind == "permission.decision" && event.data["decidedBy"] == "session_grant"
        }));
        core.stop(&task).unwrap();
    }

    #[test]
    fn mcp_call_revalidates_after_approval() {
        // Issue #191: 审批前 validate 通过后，等待期间相对路径组件被
        // 换成指向 worktree 外的 junction，审批后必须重跑 validate
        // 拒绝 spawn；preset/protocol 在等待期间被改同样拒绝。
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.txt"), "outside\n").unwrap();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let fixture = workspace::desktop().unwrap();
        // fixture 只提供 echo，serena 预设探针要求 search_for_pattern，
        // 故先以 test 预设探针通过，再把行 preset 改为 serena，
        // 模拟已注册核验的 Serena 服务器（digest 不覆盖 preset）。
        let server = core
            .add_mcp("fixture", &fixture, &["--mcp-fixture".into()], "test")
            .unwrap();
        assert_eq!(core.probe_mcp(&server).unwrap().status, "verified");
        core.db()
            .unwrap()
            .execute(
                "UPDATE mcp_profiles SET preset='serena' WHERE id=?",
                [&server],
            )
            .unwrap();
        fs::write(
            repo.path().join(".vela.yaml"),
            format!("mcpServers: [{server}]\n"),
        )
        .unwrap();
        core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
            .unwrap();
        let task = core.create(&repo_id, "MCP 复核", false).unwrap();
        let (cancel, stopped) = std::sync::mpsc::channel();
        core.start(&task, Box::new(jobs::Cancel(cancel, stopped)))
            .unwrap();
        let linked = repo.path().join("linked");
        fs::create_dir(&linked).unwrap();
        fs::write(linked.join("inside.txt"), "inside\n").unwrap();

        let call = |core: &Arc<Core>| {
            let worker = core.clone();
            let call_task = task.clone();
            let call_server = server.clone();
            std::thread::spawn(move || {
                worker.mcp_call(
                    &call_task,
                    &call_server,
                    "search_for_pattern",
                    &json!({"relative_path":"linked","substring_pattern":"inside"}),
                )
            })
        };

        // 1) 审批窗口内目录被换成指向 worktree 外的 junction。
        let handle = call(&core);
        let request = wait_event(&core, &task, "permission.request");
        fs::remove_dir_all(&linked).unwrap();
        let output = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&linked)
            .arg(outside.path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        core.decide(request.data["reqId"].as_str().unwrap(), "allow_once")
            .unwrap();
        let error = handle.join().unwrap().unwrap_err().to_string();
        assert!(error.contains("拒绝链接路径"), "{error}");
        assert!(!core
            .events(&task, 0)
            .unwrap()
            .iter()
            .any(|event| event.kind == "mcp.tool_result"));
        fs::remove_dir(&linked).unwrap();
        fs::create_dir(&linked).unwrap();
        fs::write(linked.join("inside.txt"), "inside\n").unwrap();

        // 2) 审批窗口内 preset 被改（validate 口径随之变化）。
        let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
        let handle = call(&core);
        let request = wait_event_after(&core, &task, cursor, "permission.request");
        core.db()
            .unwrap()
            .execute(
                "UPDATE mcp_profiles SET preset='test' WHERE id=?",
                [&server],
            )
            .unwrap();
        core.decide(request.data["reqId"].as_str().unwrap(), "allow_once")
            .unwrap();
        let error = handle.join().unwrap().unwrap_err().to_string();
        assert!(error.contains("审批后 MCP 服务器已变化"), "{error}");
        core.db()
            .unwrap()
            .execute(
                "UPDATE mcp_profiles SET preset='serena' WHERE id=?",
                [&server],
            )
            .unwrap();

        // 3) 审批窗口内 protocol 被改。
        let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
        let handle = call(&core);
        let request = wait_event_after(&core, &task, cursor, "permission.request");
        core.db()
            .unwrap()
            .execute(
                "UPDATE mcp_profiles SET protocol_version='2099-01-01' WHERE id=?",
                [&server],
            )
            .unwrap();
        core.decide(request.data["reqId"].as_str().unwrap(), "allow_once")
            .unwrap();
        let error = handle.join().unwrap().unwrap_err().to_string();
        assert!(error.contains("审批后 MCP 服务器已变化"), "{error}");
        assert!(!core
            .events(&task, 0)
            .unwrap()
            .iter()
            .any(|event| event.kind == "mcp.tool_result"));
        core.stop(&task).unwrap();
    }

    #[test]
    fn stopping_a_task_closes_its_terminal() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let task = core.create(&repo_id, "停止终端", false).unwrap();
        let pid = core.terminal_open(&task, 20, 80).unwrap();
        let (cancel, stopped) = std::sync::mpsc::channel();
        core.start(&task, Box::new(jobs::Cancel(cancel, stopped)))
            .unwrap();
        core.stop(&task).unwrap();
        assert!(!process_alive(pid));
        assert!(!core.task(&task).unwrap().terminal_open);
        assert!(core.events(&task, 0).unwrap().iter().any(|event| {
            event.kind == "terminal.closed" && event.data["reason"] == "已停止"
        }));
    }

    #[test]
    fn stop_cancels_the_engine_even_while_the_workspace_lock_is_held() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let task = core.create(&repo_id, "锁争用停止", false).unwrap();
        let (cancel, cancelled) = std::sync::mpsc::channel();
        let (stopped, ack) = std::sync::mpsc::channel();
        core.start(&task, Box::new(jobs::Cancel(cancel, ack)))
            .unwrap();
        // Simulate a long workspace operation (e.g. a network push)
        // holding the lock: the engine must still be cancelled promptly,
        // with only the bookkeeping waiting for the lock.
        let guard = core.workspace_lock().unwrap();
        let worker = core.clone();
        let stop_task = task.clone();
        let stop = std::thread::spawn(move || worker.stop(&stop_task));
        cancelled
            .recv_timeout(Duration::from_secs(10))
            .expect("engine cancelled despite the held workspace lock");
        stopped.send(()).unwrap();
        drop(guard);
        stop.join().unwrap().unwrap();
        assert_eq!(core.task(&task).unwrap().state, "READY_FOR_REVIEW");
    }

    #[test]
    fn stale_agent_events_cannot_modify_or_stop_the_replacement_turn() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let task = core.create(&repo_id, "换轮", false).unwrap();
        core.prompt(&task, "写文件").unwrap();
        let request = wait_event(&core, &task, "permission.request");
        let old = core.active().unwrap()[&task].turn.clone();
        core.stop(&task).unwrap();
        core.prompt(&task, "再次写文件").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while core.task(&task).unwrap().state != "NEEDS_YOU" {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let cursor = core.events(&task, request.seq).unwrap().last().unwrap().seq;
        assert!(core
            .agent_update(&task, &old, &json!({"type":"chunk","text":"旧轮输出"}))
            .is_err());
        assert!(core
            .agent_update(&task, &old, &json!({"type":"steered","steerId":"stale"}))
            .is_err());
        assert!(core.complete(&task, &old).is_err());
        core.interrupt(&task, Some(&old), "旧进程退出").unwrap();
        assert!(core.events(&task, cursor).unwrap().is_empty());
        assert_eq!(core.task(&task).unwrap().state, "NEEDS_YOU");
        core.cancel(&task).unwrap();
    }

    #[test]
    fn queue_interrupted_handoff_is_neither_cancelled_nor_replayed() {
        struct Sender {
            fail: bool,
            attempts: Arc<AtomicU64>,
        }
        impl Work for Sender {
            fn accepts_follow_up(&self) -> bool {
                true
            }
            fn follow_up(&mut self, _turn: &str, text: &str) -> Result<FollowUpDelivery> {
                assert_eq!(text, "第一条");
                self.attempts.fetch_add(1, Ordering::Relaxed);
                ensure!(!self.fail, "交接失败");
                // Local handoff only; nobody confirms transmission, so the
                // prompt must never be recorded as sent.
                Ok(FollowUpDelivery::Pending)
            }
            fn cancel(&mut self) {}
            fn join(self) {}
        }

        for fail in [true, false] {
            let home = tempfile::tempdir().unwrap();
            let repo = repo();
            let core = Core::open(home.path().to_owned()).unwrap();
            let repo_id = core.register(repo.path()).unwrap();
            let key = core.create(&repo_id, "排队中断", false).unwrap();
            let attempts = Arc::new(AtomicU64::new(0));
            core.start(
                &key,
                Box::new(Sender {
                    fail,
                    attempts: attempts.clone(),
                }),
            )
            .unwrap();
            let turn = core.active_turn(&key).unwrap();
            core.queue(&key, "第一条").unwrap();
            core.queue(&key, "第二条").unwrap();
            if fail {
                let error = core.complete(&key, &turn).unwrap_err();
                assert!(error.to_string().contains("交接失败"));
                core.stop(&key).unwrap();
            } else {
                // Handoff entered the local channel but was never confirmed
                // as transmitted: no sent user message may appear, and a
                // restart settles it as delivery-unknown below.
                assert!(core.complete(&key, &turn).unwrap().is_some());
                let events = core.events(&key, 0).unwrap();
                assert!(events
                    .iter()
                    .any(|event| event.kind == "prompt.dispatching"));
                assert!(!events.iter().any(|event| event.data["queued"] == true));
            }
            drop(core);
            for _ in 0..2 {
                let core = Core::open(home.path().to_owned()).unwrap();
                let events = core.events(&key, 0).unwrap();
                let ids = |kind: &str| {
                    events
                        .iter()
                        .filter(|event| event.kind == kind)
                        .map(|event| event.data["queueId"].clone())
                        .collect::<Vec<_>>()
                };
                let queued = ids("prompt.queued");
                assert_eq!(ids("prompt.dispatching"), queued[..1]);
                assert_eq!(ids("prompt.delivery_unknown"), queued[..1]);
                assert_eq!(ids("prompt.cancelled"), queued[1..]);
                assert!(!events.iter().any(|event| event.data["queued"] == true));
                assert_eq!(attempts.load(Ordering::Relaxed), 1);
                assert!(!events.iter().any(|event| event.kind == "kernel.interrupt"));
            }
        }
    }

    #[test]
    fn queue_pending_handoff_confirms_once_and_settles_unknown_before_confirmation() {
        struct Pending;
        impl Work for Pending {
            fn accepts_follow_up(&self) -> bool {
                true
            }
            fn follow_up(&mut self, _turn: &str, _text: &str) -> Result<FollowUpDelivery> {
                Ok(FollowUpDelivery::Pending)
            }
            fn cancel(&mut self) {}
            fn join(self) {}
        }

        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let key = core.create(&repo_id, "排队确认", false).unwrap();
        core.start(&key, Box::new(Pending)).unwrap();
        let turn = core.active_turn(&key).unwrap();
        core.queue(&key, "第一条").unwrap();
        core.queue(&key, "第二条").unwrap();
        let sent = |core: &Core| {
            core.events(&key, 0)
                .unwrap()
                .iter()
                .filter(|event| event.data["queued"] == true)
                .map(|event| event.data["chunk"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };

        // Dispatch alone (local handoff) records nothing as sent.
        let next = core.complete(&key, &turn).unwrap().unwrap();
        assert!(sent(&core).is_empty());
        // Confirmation records it exactly once; repeats and stale turns
        // write nothing.
        core.confirm_prompt_delivery(&key, &next).unwrap();
        core.confirm_prompt_delivery(&key, &next).unwrap();
        core.confirm_prompt_delivery(&key, &turn).unwrap();
        assert_eq!(sent(&core), ["第一条"]);

        // The next prompt settles as delivery-unknown when stopped before
        // confirmation, and a late confirmation cannot resurrect it.
        let following = core.complete(&key, &next).unwrap().unwrap();
        assert_eq!(sent(&core), ["第一条"]);
        core.stop(&key).unwrap();
        core.confirm_prompt_delivery(&key, &following).unwrap();
        assert_eq!(sent(&core), ["第一条"]);
        let events = core.events(&key, 0).unwrap();
        let unknown: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "prompt.delivery_unknown")
            .map(|event| event.data["text"].as_str().unwrap())
            .collect();
        assert_eq!(unknown, ["第二条"]);
        assert!(!events.iter().any(|event| event.kind == "prompt.cancelled"));
    }

    #[test]
    fn restart_settles_only_unconfirmed_prompts_and_does_not_replay_them() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let key = core.create(&repo_id, "中断恢复", false).unwrap();
        for request in ["done", "pending"] {
            core.event(
                &key,
                "prompt.queued",
                json!({"queueId":request,"text":"排队"}),
            )
            .unwrap();
            core.event(
                &key,
                "prompt.steer_requested",
                json!({"turnId":"current","steerId":request,"text":"插话"}),
            )
            .unwrap();
        }
        core.event(
            &key,
            "message.delta",
            json!({"queueId":"done","queued":true,"role":"user","chunk":"已发送"}),
        )
        .unwrap();
        core.event(
            &key,
            "prompt.steered",
            json!({"turnId":"current","steerId":"done"}),
        )
        .unwrap();
        let cursor = core.events(&key, 0).unwrap().last().unwrap().seq;
        drop(core);
        for _ in 0..2 {
            let reopened = Core::open(home.path().to_owned()).unwrap();
            let events = reopened.events(&key, cursor).unwrap();
            assert_eq!(
                events
                    .iter()
                    .filter(|event| event.kind == "prompt.cancelled")
                    .map(|event| &event.data["queueId"])
                    .collect::<Vec<_>>(),
                ["pending"]
            );
            assert_eq!(
                events
                    .iter()
                    .filter(|event| event.kind == "prompt.steer_rejected")
                    .map(|event| &event.data["steerId"])
                    .collect::<Vec<_>>(),
                ["pending"]
            );
            assert!(!events.iter().any(|event| event.kind == "kernel.interrupt"));
            assert!(!events.iter().any(|event| event.data["role"] == "user"));
            assert_eq!(reopened.task(&key).unwrap().state, "READY_FOR_REVIEW");
        }
    }

    #[test]
    fn cancelled_approval_is_denied_once_and_never_replayed() {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let task = core.create(&repo_id, "审批中断", false).unwrap();
        let (cancel, _receiver) = std::sync::mpsc::channel();
        let (_, stopped) = std::sync::mpsc::channel();
        core.start(&task, Box::new(jobs::Cancel(cancel, stopped)))
            .unwrap();
        let worker = core.clone();
        let key = task.clone();
        let answer = std::thread::spawn(move || worker.ask(&key, "pending", "demo.txt"));
        let deadline = Instant::now() + Duration::from_secs(5);
        while core.task(&task).unwrap().state != "NEEDS_YOU" {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
        core.cancel(&task).unwrap();
        assert_eq!(answer.join().unwrap().unwrap(), "deny");
        assert!(core.decide("pending", "allow_once").is_err());
        drop(core);
        let core = Core::open(home.path().to_owned()).unwrap();
        let events = core.events(&task, cursor).unwrap();
        let decisions: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "permission.decision")
            .collect();
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].data["reqId"], "pending");
        assert_eq!(decisions[0].data["decision"], "deny");
        assert!(!events.iter().any(|event| event.kind == "kernel.interrupt"));
        assert_eq!(core.task(&task).unwrap().state, "READY_FOR_REVIEW");
    }

    #[test]
    fn job_exec_runs_cmd_and_powershell_adapters_with_utf8_arguments() {
        let home = tempfile::tempdir().unwrap();
        let cmd = home.path().join("adapter.cmd");
        fs::write(&cmd, "@echo off\r\necho cmd-%1\r\n").unwrap();
        let output = workspace::job_exec(home.path(), &cmd, &["中文".into()])
            .unwrap()
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("cmd-中文"), "stdout={stdout}");
        let ps1 = home.path().join("adapter.ps1");
        fs::write(&ps1, "param($Name)\r\nWrite-Output \"ps-$Name\"\r\n").unwrap();
        let output = workspace::job_exec(home.path(), &ps1, &["中文".into()])
            .unwrap()
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        if output.status.success() {
            assert!(stdout.contains("ps-中文"), "stdout={stdout}");
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                stderr.contains("UnauthorizedAccess") && stderr.contains("SecurityError"),
                "{stderr}"
            );
            let baseline = workspace::job(home.path(), "run")
                .unwrap()
                .arg(
                    PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
                )
                .args(["-NoProfile", "-NonInteractive", "-File"])
                .arg(&ps1)
                .arg("中文")
                .output()
                .unwrap();
            assert!(!baseline.status.success());
            assert!(String::from_utf8_lossy(&baseline.stderr).contains("UnauthorizedAccess"));
        }
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 2);
        assert!(workspace::job_exec(home.path(), &cmd, &["& echo extra".into()]).is_err());
    }

    #[test]
    fn config_hash_changes_with_trusted_bytes_and_rejects_unsafe_paths() {
        let repo = repo();
        let (_, empty) = workspace::load(repo.path()).unwrap();
        fs::write(repo.path().join(".vela.yaml"), "version: 1\n").unwrap();
        let (_, changed) = workspace::load(repo.path()).unwrap();
        assert_ne!(empty, changed);
        assert!(workspace::safe_path(repo.path(), ".git/config").is_err());
        assert!(workspace::safe_path(repo.path(), "../outside").is_err());
        assert!(workspace::safe_path(repo.path(), "src/file").is_ok());
    }
}
