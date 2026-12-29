//! 任务投影 module（issue #237）：桌面 Core、stdio MCP server（只读 SQLite）
//! 与内置内核工具共用同一份任务 / 事件 / Diff / 审批投影，字段、排序与
//! 截断规则只在这里维护一处，避免三处各自实现后漂移。
//!
//! 两种来源的唯一差别是运行时状态：桌面与内核能拿到实时
//! `accepting_prompts` / `terminal_open`，MCP 只读快照拿不到、恒为
//! `null`（工具描述已声明）。调用方只负责协议 adapter、审批与参数校验
//! 的入口选择，不再自拼投影字段。

use crate::{event_log, Event, Task};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::PathBuf;

/// 任务的运行时状态。`None` 表示来源拿不到（只读快照），投影输出
/// `null` 而不是伪造 `false`。
#[derive(Clone, Copy, Default)]
pub(crate) struct RuntimeState {
    pub accepting_prompts: Option<bool>,
    pub accepting_steers: Option<bool>,
    pub terminal_open: Option<bool>,
}

impl RuntimeState {
    pub(crate) fn live(accepting_prompts: bool, terminal_open: bool) -> Self {
        Self {
            accepting_prompts: Some(accepting_prompts),
            accepting_steers: Some(false),
            terminal_open: Some(terminal_open),
        }
    }

    pub(crate) fn read_only() -> Self {
        Self::default()
    }
}

/// tasks 表一行 + 所属仓库名。桌面 `Task`、MCP / 内核摘要都从这里派生，
/// 不再各写一份 SELECT 与字段拼装。
pub(crate) struct TaskRow {
    pub id: String,
    pub repo: String,
    pub repo_name: Option<String>,
    pub title: String,
    pub state: String,
    pub path: PathBuf,
    pub branch: Option<String>,
    pub base: String,
    pub slot: Option<u16>,
    pub ports_json: String,
    pub managed: bool,
    pub engine: String,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub updated: i64,
}

const TASK_COLUMNS: &str = "SELECT t.id,t.repo_id,r.name,t.title,t.state,t.worktree_path,t.branch_name,t.base_ref,t.slot,t.ports_json,t.owns_worktree,t.engine_id,t.updated_at,s.provider_id,s.model_id \
    FROM tasks t LEFT JOIN repositories r ON r.id=t.repo_id \
    LEFT JOIN sessions s ON s.task_id=t.id AND s.id=('session-'||t.id) \
    WHERE t.worktree_path IS NOT NULL";

fn map_task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRow> {
    Ok(TaskRow {
        id: row.get(0)?,
        repo: row.get(1)?,
        repo_name: row.get(2)?,
        title: row.get(3)?,
        state: row.get(4)?,
        path: PathBuf::from(row.get::<_, String>(5)?),
        branch: row.get(6)?,
        base: row.get(7)?,
        slot: row.get(8)?,
        ports_json: row.get(9)?,
        managed: row.get(10)?,
        engine: row.get(11)?,
        updated: row.get(12)?,
        provider_id: row.get(13)?,
        model_id: row.get(14)?,
    })
}

/// 全部未归档任务，`updated_at` 倒序、同刻按 id 定序（三处同一排序）。
pub(crate) fn task_rows(db: &Connection) -> Result<Vec<TaskRow>> {
    let mut stmt = db.prepare(&format!("{TASK_COLUMNS} ORDER BY t.updated_at DESC, t.id"))?;
    let rows = stmt.query_map([], map_task_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn task_row(db: &Connection, id: &str) -> Result<Option<TaskRow>> {
    Ok(db
        .query_row(&format!("{TASK_COLUMNS} AND t.id=?1"), [id], map_task_row)
        .optional()?)
}

impl TaskRow {
    /// MCP / 内核共用的任务摘要。所属仓库行缺失是数据损坏，响亮报错
    /// 而不是静默丢任务或输出空仓库名。
    pub(crate) fn summary(&self, include_paths: bool, runtime: RuntimeState) -> Result<Value> {
        let repo_name = self.repo_name.as_deref().context("任务所属仓库不存在")?;
        let mut value = json!({
            "id": self.id,
            "repo": self.repo,
            "repoName": repo_name,
            "title": self.title,
            "state": self.state,
            "branch": self.branch,
            "engine": self.engine,
            "updated": self.updated,
            "accepting_prompts": runtime.accepting_prompts,
            "accepting_steers": runtime.accepting_steers,
            "terminal_open": runtime.terminal_open,
        });
        if include_paths {
            value["path"] = json!(self.path);
        }
        Ok(value)
    }

    /// 桌面 `Task`。实时来源下运行时状态必有值；只读来源不走这里。
    pub(crate) fn into_task(self, runtime: RuntimeState) -> Result<Task> {
        Ok(Task {
            id: self.id,
            repo: self.repo,
            title: self.title,
            state: self.state,
            path: self.path,
            branch: self.branch.context("任务分支为空")?,
            base: self.base,
            slot: self.slot,
            ports: serde_json::from_str(&self.ports_json)?,
            managed: self.managed,
            engine: self.engine,
            provider_id: self.provider_id,
            model_id: self.model_id,
            updated: self.updated,
            accepting_prompts: runtime.accepting_prompts.unwrap_or(false),
            accepting_steers: runtime.accepting_steers.unwrap_or(false),
            terminal_open: runtime.terminal_open.unwrap_or(false),
        })
    }
}

/// 任务摘要列表。`managed_only` 供内核 `vela_tasks`（只列受管任务），
/// MCP 列全部未归档任务。
pub(crate) fn summaries(
    db: &Connection,
    include_paths: bool,
    managed_only: bool,
    runtime: &dyn Fn(&str) -> RuntimeState,
) -> Result<Vec<Value>> {
    task_rows(db)?
        .into_iter()
        .filter(|row| !managed_only || row.managed)
        .map(|row| row.summary(include_paths, runtime(&row.id)))
        .collect()
}

/// 单个任务摘要（MCP `task_get`）。
pub(crate) fn summary(
    db: &Connection,
    id: &str,
    include_paths: bool,
    runtime: RuntimeState,
) -> Result<Value> {
    task_row(db, id)?
        .context("任务不存在或已归档")?
        .summary(include_paths, runtime)
}

pub(crate) fn include_paths_arg(args: &Value) -> Result<bool> {
    match args.get("includePaths") {
        None => Ok(false),
        Some(value) => value.as_bool().context("includePaths 必须是布尔值"),
    }
}

/// 一页事件。`limit` 为负数表示不限（桌面内部全量读取），对外入口
/// 一律先经 `parse_limit` 收口。
pub(crate) fn events(db: &Connection, task: &str, cursor: i64, limit: i64) -> Result<Vec<Event>> {
    event_log::read_page(db, task, cursor, limit)
}

/// MCP `events_query` / 内核 `vela_events` 共用的分页形态：空页时
/// `nextCursor` 保持入参 cursor，调用方据此判断已读完。
pub(crate) fn events_value(db: &Connection, task: &str, cursor: i64, limit: i64) -> Result<Value> {
    let events = events(db, task, cursor, limit)?;
    let next = events.last().map_or(cursor, |event| event.seq);
    Ok(json!({"events": events, "nextCursor": next}))
}

pub(crate) fn parse_cursor(args: &Value) -> Result<i64> {
    match args.get("cursor") {
        None => Ok(0),
        Some(value) => value
            .as_i64()
            .filter(|n| *n >= 0)
            .context("cursor 必须是非负整数"),
    }
}

/// `limit` 两种入口口径，均为既有契约：MCP schema 公布 1..=500，
/// 越界直接拒绝不静默改义；内核工具把超限钳到上限。解析规则集中
/// 在这里，调用方只选口径。
#[derive(Clone, Copy)]
pub(crate) enum LimitMode {
    Strict,
    Clamp,
}

pub(crate) fn parse_limit(args: &Value, mode: LimitMode) -> Result<i64> {
    let Some(value) = args.get("limit") else {
        return Ok(200);
    };
    match mode {
        LimitMode::Strict => value
            .as_u64()
            .filter(|n| (1..=500).contains(n))
            .context("limit 必须是 1 到 500 的整数")
            .map(|n| n as i64),
        LimitMode::Clamp => value
            .as_u64()
            .context("limit 必须是非负整数")
            .map(|n| n.clamp(1, 500) as i64),
    }
}

/// Diff 投影的截断上限：MCP `diff_get` 与内核 `vela_diff` 同一口径。
pub(crate) const DIFF_LIMIT: usize = 256 * 1024;

pub(crate) fn diff_value(mut diff: String) -> Value {
    let truncated = diff.len() > DIFF_LIMIT;
    if truncated {
        diff.truncate(diff.floor_char_boundary(DIFF_LIMIT));
    }
    json!({"diff": diff, "truncated": truncated})
}

/// 按任务取 Diff 的工作树与基线（只读来源没有 Core 时用）。
pub(crate) fn diff_target(db: &Connection, id: &str) -> Result<(PathBuf, String)> {
    let row = task_row(db, id)?.context("任务不存在或已归档")?;
    Ok((row.path, row.base))
}

/// 待审列表：MCP `approvals_list` 与内核 `vela_approvals` 共用，
/// 已决项排除与摘要口径在 approvals module 一处（#236），这里只转发。
pub(crate) fn approvals(db: &Connection, filter: Option<&str>) -> Result<Vec<Value>> {
    crate::approvals::pending_summaries(db, filter)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE repositories(id TEXT PRIMARY KEY, name TEXT NOT NULL);
             CREATE TABLE tasks(id TEXT PRIMARY KEY, repo_id TEXT NOT NULL, title TEXT NOT NULL,
                 state TEXT NOT NULL, worktree_path TEXT, branch_name TEXT, base_ref TEXT NOT NULL,
                 slot INTEGER, ports_json TEXT NOT NULL, owns_worktree INTEGER NOT NULL,
                 engine_id TEXT NOT NULL, updated_at INTEGER NOT NULL);
             CREATE TABLE sessions(id TEXT PRIMARY KEY, task_id TEXT NOT NULL, provider_id TEXT, model_id TEXT);
             INSERT INTO sessions VALUES('session-task-a','task-a','provider-1','model-1');
             INSERT INTO sessions VALUES('other-session','task-a','other','other');
             CREATE TABLE events(seq INTEGER PRIMARY KEY AUTOINCREMENT,
                 task_id TEXT NOT NULL, session_id TEXT NOT NULL,
                 kind TEXT NOT NULL, payload_json TEXT NOT NULL,
                 created_at INTEGER NOT NULL);
             INSERT INTO repositories VALUES('repo-1','示例仓库');
             INSERT INTO tasks VALUES('task-a','repo-1','甲','WORKING','/wt/a','vela/a','main',1,'{}',1,'kernel',200);
             INSERT INTO tasks VALUES('task-b','repo-1','乙','READY','/wt/b',NULL,'main',NULL,'{}',0,'acp',200);
             INSERT INTO tasks VALUES('task-c','repo-1','丙','READY',NULL,'vela/c','main',NULL,'{}',1,'acp',300);",
        )
        .unwrap();
        db
    }

    #[test]
    fn task_models_use_the_bound_session_only() -> Result<()> {
        let db = fixture();
        let mut rows = task_rows(&db)?.into_iter();
        let bound = rows
            .next()
            .unwrap()
            .into_task(RuntimeState::live(false, false))?;
        assert_eq!(bound.provider_id.as_deref(), Some("provider-1"));
        assert_eq!(bound.model_id.as_deref(), Some("model-1"));
        let unbound = rows.next().unwrap();
        assert_eq!(unbound.id, "task-b");
        assert!(unbound.provider_id.is_none() && unbound.model_id.is_none());
        assert!(rows.next().is_none());
        Ok(())
    }

    #[test]
    fn summaries_share_fields_across_sources() -> Result<()> {
        let db = fixture();
        // 同一 updated_at 按 id 定序；已归档（worktree_path 为空）不出现。
        let readonly = summaries(&db, false, false, &|_| RuntimeState::read_only())?;
        assert_eq!(readonly.len(), 2);
        assert_eq!(readonly[0]["id"], "task-a");
        assert_eq!(readonly[0]["repoName"], "示例仓库");
        assert!(readonly[0]["accepting_prompts"].is_null());
        assert!(readonly[0]["terminal_open"].is_null());
        assert!(readonly[0].get("path").is_none());
        assert!(readonly[1]["branch"].is_null());

        // 实时来源与只读来源除运行时状态外字段一致。
        let live = summaries(&db, true, false, &|id| {
            RuntimeState::live(id == "task-a", false)
        })?;
        assert_eq!(live[0]["accepting_prompts"], true);
        assert_eq!(live[0]["terminal_open"], false);
        assert_eq!(live[0]["path"], "/wt/a");
        for field in [
            "id", "repo", "repoName", "title", "state", "branch", "engine", "updated",
        ] {
            assert_eq!(live[0][field], readonly[0][field], "{field}");
        }

        // 内核只列受管任务。
        let managed = summaries(&db, false, true, &|_| RuntimeState::read_only())?;
        assert_eq!(managed.len(), 1);
        assert_eq!(managed[0]["id"], "task-a");

        // 单查与列表同形；不存在报错。
        let one = summary(&db, "task-b", false, RuntimeState::read_only())?;
        assert_eq!(one, readonly[1]);
        assert!(summary(&db, "task-c", false, RuntimeState::read_only()).is_err());
        Ok(())
    }

    #[test]
    fn summary_errors_loudly_when_repository_missing() -> Result<()> {
        let db = fixture();
        db.execute(
            "INSERT INTO tasks VALUES('task-x','gone','丁','READY','/wt/x','vela/x','main',NULL,'{}',1,'acp',100)",
            [],
        )?;
        // 桌面 Task 不依赖仓库名，仍可投影；摘要响亮报错不静默丢弃。
        let rows = task_rows(&db)?;
        let orphan = rows.iter().find(|row| row.id == "task-x").unwrap();
        assert!(orphan.summary(false, RuntimeState::read_only()).is_err());
        let task = task_row(&db, "task-x")?
            .unwrap()
            .into_task(RuntimeState::live(true, true))?;
        assert!(task.accepting_prompts && task.terminal_open);
        Ok(())
    }

    #[test]
    fn events_page_cursor_and_limit_modes() -> Result<()> {
        let db = fixture();
        for seq in 1..=3 {
            event_log::append(&db, "task-a", "message.delta", json!({"chunk": seq}))?;
        }
        let page = events_value(&db, "task-a", 0, 2)?;
        assert_eq!(page["events"].as_array().unwrap().len(), 2);
        assert_eq!(page["nextCursor"], 2);
        let empty = events_value(&db, "task-a", 3, 2)?;
        assert_eq!(empty["events"], json!([]));
        assert_eq!(empty["nextCursor"], 3);

        assert_eq!(parse_cursor(&json!({}))?, 0);
        assert!(parse_cursor(&json!({"cursor": -1})).is_err());
        assert_eq!(parse_limit(&json!({}), LimitMode::Strict)?, 200);
        assert!(parse_limit(&json!({"limit": 501}), LimitMode::Strict).is_err());
        assert!(parse_limit(&json!({"limit": 0}), LimitMode::Strict).is_err());
        assert_eq!(parse_limit(&json!({"limit": 1000}), LimitMode::Clamp)?, 500);
        assert_eq!(parse_limit(&json!({"limit": 0}), LimitMode::Clamp)?, 1);
        assert!(parse_limit(&json!({"limit": -1}), LimitMode::Clamp).is_err());
        Ok(())
    }

    #[test]
    fn diff_truncates_at_utf8_boundary() {
        let small = diff_value("短".into());
        assert_eq!(small["truncated"], false);
        let big = diff_value("界".repeat(100_000));
        assert_eq!(big["truncated"], true);
        let len = big["diff"].as_str().unwrap().len();
        assert!((DIFF_LIMIT - 2..=DIFF_LIMIT).contains(&len));
    }

    #[test]
    fn approvals_exclude_decided() -> Result<()> {
        let db = fixture();
        let request = json!({"reqId":"r1","target":"edit:a","ruleName":"r","reason":"why"});
        event_log::append(&db, "task-a", "permission.request", request)?;
        let pending = approvals(&db, None)?;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0]["reqId"], "r1");
        assert!(pending[0].get("detail").is_none());
        event_log::append(&db, "task-a", "permission.decision", json!({"reqId":"r1"}))?;
        assert!(approvals(&db, Some("task-a"))?.is_empty());
        Ok(())
    }
}
