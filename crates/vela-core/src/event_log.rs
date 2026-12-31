//! 事件日志 deep module（issue #238）。
//!
//! `events` 表是任务投影与状态真相源：追加、按任务/类型/游标读取与
//! 常用投影（待决审批、对话历史、队列恢复、用量、技能统计、今日
//! 动态等）全部收在这里，`payload_json` 字段名（`turnId` / `reqId` /
//! `queueId` / `role` / `chunk` 等）只在本 module 的 SQL 里出现。
//! 调用方只消费结构化类型，不再各自拼 `json_extract` 与 `ORDER BY seq`。
//!
//! 各投影的口径与迁移前逐字一致（包括 NULL 处理差异，见
//! [`conversation`] 的 [`UntaggedTurns`]），本 module 只搬运不改义。

use super::{json_column, now, Event};
use anyhow::{Context, Result};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde_json::Value;
use std::iter::once;

/// 追加一条事件。`session_id` 恒为 `session-<task>`，与既有写入一致。
pub(crate) fn append(db: &Connection, task: &str, kind: &str, data: Value) -> Result<()> {
    db.execute("INSERT INTO events(task_id,session_id,kind,payload_json,created_at) VALUES(?1,'session-'||?1,?2,?3,?4)",params![task,kind,data.to_string(),now()])?;
    Ok(())
}

/// 按游标读一页事件（`seq > cursor`，升序）。`limit` 为负数表示不限。
pub(crate) fn read_page(
    db: &Connection,
    task: &str,
    cursor: i64,
    limit: i64,
) -> Result<Vec<Event>> {
    let mut stmt = db.prepare(
        "SELECT seq,kind,payload_json FROM events WHERE task_id=? AND seq>? ORDER BY seq LIMIT ?",
    )?;
    let rows = stmt.query(params![task, cursor, limit])?;
    read_events(task, rows)
}

/// 只取游标之后最新的一页，按时间正序交给运行概览。
pub(crate) fn read_tail(
    db: &Connection,
    task: &str,
    cursor: i64,
    limit: i64,
) -> Result<Vec<Event>> {
    let mut stmt = db.prepare(
        "SELECT seq,kind,payload_json FROM events WHERE task_id=? AND seq>? ORDER BY seq DESC LIMIT ?",
    )?;
    let mut events = read_events(task, stmt.query(params![task, cursor, limit])?)?;
    events.reverse();
    Ok(events)
}

fn read_events(task: &str, mut rows: rusqlite::Rows<'_>) -> Result<Vec<Event>> {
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

// 每个活跃任务只在部分索引中取最后一项，再按主键取一次 payload。
// 与 001_init.sql 的 idx_events_activity 使用相同的事件类型。
const ACTIVITY_SQL: &str = "SELECT t.id, t.updated_at, e.seq, e.kind, e.payload_json
    FROM tasks t JOIN events e ON e.seq = (
        SELECT seq FROM events INDEXED BY idx_events_activity
        WHERE task_id = t.id AND kind IN ('tool.call','message.delta','permission.request','prompt.queued','prompt.dispatching')
        ORDER BY seq DESC LIMIT 1
    )
    WHERE t.worktree_path IS NOT NULL AND t.state IN ('WORKING','VERIFYING','NEEDS_YOU')";

pub(crate) struct ActivityRow {
    pub task: String,
    /// 无活动回合时以最近一次任务状态更新时间兜底。
    pub started: i64,
    pub seq: i64,
    pub kind: String,
    pub payload: String,
}

pub(crate) fn activity_rows(db: &Connection) -> Result<Vec<ActivityRow>> {
    let mut stmt = db.prepare_cached(ACTIVITY_SQL)?;
    let rows = stmt.query_map([], |row| {
        Ok(ActivityRow {
            task: row.get(0)?,
            started: row.get(1)?,
            seq: row.get(2)?,
            kind: row.get(3)?,
            payload: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 某任务某类事件的全部 payload，按 seq 升序。
pub(crate) fn payloads(db: &Connection, task: &str, kind: &str) -> Result<Vec<Value>> {
    let mut stmt =
        db.prepare("SELECT payload_json FROM events WHERE task_id=?1 AND kind=?2 ORDER BY seq")?;
    let rows = stmt.query_map(params![task, kind], |row| json_column(row, 0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 某任务在给定类型中最新一条事件（seq 最大）。
pub(crate) fn latest(db: &Connection, task: &str, kinds: &[&str]) -> Result<Option<Event>> {
    let placeholders = (0..kinds.len())
        .map(|index| format!("?{}", index + 2))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT seq,kind,payload_json FROM events WHERE task_id=?1 AND kind IN ({placeholders}) \
         ORDER BY seq DESC LIMIT 1"
    );
    Ok(db
        .query_row(
            &sql,
            params_from_iter(once(task).chain(kinds.iter().copied())),
            |row| {
                Ok(Event {
                    seq: row.get(0)?,
                    task: task.to_string(),
                    kind: row.get(1)?,
                    data: json_column(row, 2)?,
                })
            },
        )
        .optional()?)
}

/// 某任务最新一条事件（任意类型，seq 最大）。
pub(crate) fn latest_any(db: &Connection, task: &str) -> Result<Option<Event>> {
    Ok(db
        .query_row(
            "SELECT seq,kind,payload_json FROM events WHERE task_id=?1 \
             ORDER BY seq DESC LIMIT 1",
            [task],
            |row| {
                Ok(Event {
                    seq: row.get(0)?,
                    task: task.to_string(),
                    kind: row.get(1)?,
                    data: json_column(row, 2)?,
                })
            },
        )
        .optional()?)
}

/// 某仓库最近一次合并队列运行报告（包括空队列与无可归属任务的失败）。
pub(crate) fn latest_merge_queue_report(db: &Connection, repo: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT report FROM merge_queue_report WHERE repo_id=?1",
            [repo],
            |row| row.get(0),
        )
        .optional()?)
}

/// 某任务是否存在某类事件。
pub(crate) fn exists(db: &Connection, task: &str, kind: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE task_id=?1 AND kind=?2)",
        params![task, kind],
        |row| row.get(0),
    )?)
}

/// 全表最大 seq（无事件时为 NULL，与原查询口径一致）。目前只有
/// 测试夹具用它取游标，production 无调用方。
#[cfg(test)]
pub(crate) fn max_seq(db: &Connection) -> Result<i64> {
    Ok(db.query_row("SELECT MAX(seq) FROM events", [], |row| row.get(0))?)
}

/// 待决审批请求：返回 `(task, permission.request payload)`，按请求
/// seq 升序。`task` 为 `None` 时跨全部任务。
///
/// Request IDs may be reused after a decision. Match within a task and
/// only subtract decisions newer than the latest request for that ID.
pub(crate) fn pending_permission_requests(
    db: &Connection,
    task: Option<&str>,
) -> Result<Vec<(String, Value)>> {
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

/// 某次审批最近一条裁决的 `(rule, reason)`。
pub(crate) fn latest_permission_decision(
    db: &Connection,
    task: &str,
    request: &str,
) -> Result<Option<(String, String)>> {
    Ok(db
        .query_row(
            "SELECT json_extract(payload_json,'$.rule'), json_extract(payload_json,'$.reason')
             FROM events WHERE task_id=?1 AND kind='permission.decision'
             AND json_extract(payload_json,'$.reqId')=?2 ORDER BY seq DESC LIMIT 1",
            [task, request],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

/// 队列恢复投影的一条待结算追问。
pub(crate) struct QueuedPrompt {
    pub id: String,
    pub text: String,
    pub dispatching: bool,
}

/// 进程中断后仍待结算的追问队列：已入队、未确认发送/取消/交接未知，
/// 按入队顺序。文本取同 queueId 各事件 `text` 的最大值，与原查询一致。
pub(crate) fn pending_queue(db: &Connection, task: &str) -> Result<Vec<QueuedPrompt>> {
    let rows = db.prepare(
        "SELECT json_extract(payload_json,'$.queueId') AS queue_id,
                COALESCE(MAX(json_extract(payload_json,'$.text')), ''), MAX(kind='prompt.dispatching')
         FROM events WHERE task_id=?1 AND kind IN
            ('prompt.queued','prompt.dispatching','message.delta','prompt.cancelled','prompt.delivery_unknown','prompt.delivery_unconfirmed')
            AND json_extract(payload_json,'$.queueId') IS NOT NULL
         GROUP BY queue_id HAVING MAX(kind='prompt.queued')=1
            AND MAX(kind IN ('message.delta','prompt.cancelled','prompt.delivery_unknown','prompt.delivery_unconfirmed'))=0
         ORDER BY MIN(seq)"
    )?.query_map([task], |row| Ok(QueuedPrompt {
        id: row.get(0)?, text: row.get(1)?, dispatching: row.get(2)?,
    }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub(crate) fn unconfirmed_deliveries(db: &Connection) -> Result<Vec<(String, String, String)>> {
    let mut query = db.prepare(
        "SELECT task_id,json_extract(payload_json,'$.queueId') AS queue_id,
                COALESCE(MAX(json_extract(payload_json,'$.text')), '')
         FROM events WHERE task_id IN (SELECT task_id FROM events WHERE kind='prompt.delivery_unconfirmed')
            AND kind IN
            ('prompt.queued','prompt.delivery_unconfirmed','prompt.delivery_unknown','prompt.cancelled','message.delta')
            AND json_extract(payload_json,'$.queueId') IS NOT NULL
         GROUP BY task_id,queue_id HAVING MAX(kind='prompt.queued')=1
            AND MAX(kind='prompt.delivery_unconfirmed')=1
            AND MAX(kind IN ('message.delta','prompt.delivery_unknown','prompt.cancelled'))=0
         ORDER BY MIN(seq)",
    )?;
    let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 对话投影中无 `turnId` 的 `message.delta` 如何处理。两处调用方
/// 语义不同，迁移时逐字保留：ACP 历史（`prior_transcript`）用
/// `IS NOT`、包含无 turnId 的行；内核历史（`Turn::history`）用
/// `<>`、排除无 turnId 的行。
#[derive(Clone, Copy)]
pub(crate) enum UntaggedTurns {
    Include,
    Exclude,
}

/// 对话投影的一条 user/agent 消息分片。
pub(crate) struct TranscriptEntry {
    pub role: String,
    pub chunk: String,
    pub turn_id: Option<String>,
}

/// 对话历史投影的唯一实现：排除 `excluded_turn` 本轮、只取
/// `seq > after_seq` 的 user/agent 分片，按 seq 升序。合并分片、
/// 跳过命令等上层语义仍由调用方处理。
pub(crate) fn conversation(
    db: &Connection,
    task: &str,
    excluded_turn: &str,
    after_seq: i64,
    untagged: UntaggedTurns,
) -> Result<Vec<TranscriptEntry>> {
    let operator = match untagged {
        UntaggedTurns::Include => "IS NOT",
        UntaggedTurns::Exclude => "<>",
    };
    let sql = format!(
        "SELECT CASE WHEN kind='prompt.steered' THEN 'user' ELSE json_extract(payload_json,'$.role') END,
         CASE WHEN kind='prompt.steered' THEN json_extract(payload_json,'$.text') ELSE json_extract(payload_json,'$.chunk') END,\
         json_extract(payload_json,'$.turnId') FROM events
         WHERE task_id=?1 AND (kind='prompt.steered' OR
             (kind='message.delta' AND json_extract(payload_json,'$.role') IN ('user','agent'))) \
         AND json_extract(payload_json,'$.turnId') {operator} ?2
         AND seq > ?3 ORDER BY seq"
    );
    let mut stmt = db.prepare(&sql)?;
    let rows = stmt.query_map(params![task, excluded_turn, after_seq], |row| {
        Ok(TranscriptEntry {
            role: row.get(0)?,
            chunk: row.get(1)?,
            turn_id: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 最新一条上下文压缩的 `(seq, summary)`。
pub(crate) fn latest_compaction(
    db: &Connection,
    task: &str,
) -> Result<Option<(i64, Option<String>)>> {
    Ok(db
        .query_row(
            "SELECT seq,json_extract(payload_json,'$.summary') FROM events
             WHERE task_id=?1 AND kind='kernel.compacted' ORDER BY seq DESC LIMIT 1",
            [task],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

/// 一条 `kernel.usage` 用量样本（缺失/负数归零，与原投影一致）。
pub(crate) struct UsageSample {
    pub turn: String,
    pub input: u64,
    pub cached: u64,
    pub output: u64,
}

pub(crate) fn usage_series(db: &Connection, task: &str) -> Result<Vec<UsageSample>> {
    let mut stmt = db.prepare(
        "SELECT json_extract(payload_json,'$.turnId'),
                json_extract(payload_json,'$.input'),
                json_extract(payload_json,'$.cached'),
                json_extract(payload_json,'$.output')
         FROM events WHERE task_id=?1 AND kind='kernel.usage' ORDER BY seq",
    )?;
    let rows = stmt.query_map([task], |row| {
        Ok(UsageSample {
            turn: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
            input: row.get::<_, Option<i64>>(1)?.unwrap_or_default().max(0) as u64,
            cached: row.get::<_, Option<i64>>(2)?.unwrap_or_default().max(0) as u64,
            output: row.get::<_, Option<i64>>(3)?.unwrap_or_default().max(0) as u64,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 未结算的 steering 请求 `(turnId, steerId)`：已请求但无
/// steered/steer_rejected 记录。
pub(crate) fn unresolved_steers(db: &Connection, task: &str) -> Result<Vec<(String, String)>> {
    let rows = db.prepare(
        "SELECT json_extract(payload_json,'$.turnId'),json_extract(payload_json,'$.steerId') FROM events
         WHERE task_id=?1 AND kind='prompt.steer_requested'
         EXCEPT SELECT json_extract(payload_json,'$.turnId'),json_extract(payload_json,'$.steerId') FROM events
         WHERE task_id=?1 AND kind IN ('prompt.steered','prompt.steer_rejected')"
    )?.query_map([task], |row| Ok((row.get::<_,String>(0)?, row.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// 该任务事件里最近出现的 `turnId`（任意类型事件）。
pub(crate) fn last_turn_id(db: &Connection, task: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT json_extract(payload_json,'$.turnId') FROM events
             WHERE task_id=?1 AND json_extract(payload_json,'$.turnId') IS NOT NULL
             ORDER BY seq DESC LIMIT 1",
            [task],
            |row| row.get(0),
        )
        .optional()?)
}

/// 最近 `limit` 条有效 `tool.result` 耗时（毫秒，新到旧）。
/// 缺失/零/负 `durationMs` 在 SQL 里排除，不占样本位。
pub(crate) fn recent_tool_durations(db: &Connection, task: &str, limit: i64) -> Result<Vec<u64>> {
    let mut stmt = db.prepare(
        "SELECT CAST(json_extract(payload_json,'$.durationMs') AS INTEGER)
         FROM events WHERE task_id=?1 AND kind='tool.result'
           AND CAST(json_extract(payload_json,'$.durationMs') AS INTEGER) > 0
         ORDER BY seq DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![task, limit], |row| row.get::<_, i64>(0))?;
    Ok(rows
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .map(|value| value as u64)
        .collect())
}

/// 归档恢复候选：拥有工作树、且最近一条归档事件是
/// `worktree.archive_started`（未被 aborted 结算）的任务 id。
pub(crate) fn archive_recovery_candidates(db: &Connection) -> Result<Vec<String>> {
    let rows = db.prepare(
        "SELECT id FROM tasks WHERE owns_worktree=1 AND worktree_path IS NOT NULL AND
         (SELECT kind FROM events WHERE task_id=tasks.id AND kind IN
          ('worktree.archive_started','worktree.archive_aborted') ORDER BY seq DESC LIMIT 1)='worktree.archive_started'"
    )?.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// 是否存在费用未知的用量（`estimatedCostUsd` 为空且有实际 token）。
/// 本地命令/本地工具的估算用量（`vela-builtin-estimate`）没有调用模型、
/// 实际零花费，费用为空不算未知，否则配齐预算与单价的任务跑一次本地
/// 命令就会被永久拦截（issue #250）。无 `source` 的旧事件仍按未知处理。
pub(crate) fn has_unknown_cost_usage(db: &Connection, task: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE task_id=? AND kind='kernel.usage' \
         AND json_extract(payload_json,'$.source') IS NOT 'vela-builtin-estimate' \
         AND json_extract(payload_json,'$.estimatedCostUsd') IS NULL \
         AND coalesce(json_extract(payload_json,'$.input'),0) \
           + coalesce(json_extract(payload_json,'$.output'),0) > 0)",
        [task],
        |row| row.get(0),
    )?)
}

/// 今日动态时间线的一条（本地时间、任务标题、类型、摘要字段）。
pub(crate) struct TimelineEntry {
    pub time: String,
    pub title: String,
    pub kind: String,
    pub detail: String,
}

pub(crate) fn today_timeline(db: &Connection) -> Result<Vec<TimelineEntry>> {
    let mut stmt = db.prepare("SELECT strftime('%H:%M',e.created_at/1000,'unixepoch','localtime'),t.title,e.kind,coalesce(json_extract(e.payload_json,'$.decision'),json_extract(e.payload_json,'$.status'),json_extract(e.payload_json,'$.nextState'),json_extract(e.payload_json,'$.action'),json_extract(e.payload_json,'$.branch'),'') FROM events e JOIN tasks t ON t.id=e.task_id WHERE date(e.created_at/1000,'unixepoch','localtime')=date('now','localtime') AND e.kind IN ('permission.decision','git.committed','git.pushed','verify.result','review.result','task.state_changed') ORDER BY e.seq DESC LIMIT 80")?;
    let rows = stmt.query_map([], |row| {
        Ok(TimelineEntry {
            time: row.get(0)?,
            title: row.get(1)?,
            kind: row.get(2)?,
            detail: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 今日用量账本的一行（按任务/引擎/来源聚合）。
pub(crate) struct TodayUsage {
    pub title: String,
    pub engine: String,
    pub source: String,
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    /// 全部样本都有费用时为总费用，否则 `None`（费用未知）。
    pub cost: Option<f64>,
}

pub(crate) fn today_usage(db: &Connection) -> Result<Vec<TodayUsage>> {
    let mut stmt = db.prepare("SELECT t.title,t.engine_id,json_extract(e.payload_json,'$.source') source,sum(json_extract(e.payload_json,'$.input')),sum(json_extract(e.payload_json,'$.cached')),sum(json_extract(e.payload_json,'$.output')),CASE WHEN count(*)=count(json_extract(e.payload_json,'$.estimatedCostUsd')) THEN sum(json_extract(e.payload_json,'$.estimatedCostUsd')) END FROM events e JOIN tasks t ON t.id=e.task_id WHERE e.kind='kernel.usage' AND date(e.created_at/1000,'unixepoch','localtime')=date('now','localtime') GROUP BY t.id,t.engine_id,source ORDER BY max(e.seq) DESC LIMIT 100")?;
    let rows = stmt.query_map([], |row| {
        Ok(TodayUsage {
            title: row.get(0)?,
            engine: row.get(1)?,
            source: row.get(2)?,
            input: row.get(3)?,
            cached: row.get(4)?,
            output: row.get(5)?,
            cost: row.get(6)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 该轮是否已提议过记忆（`memory.suggested` 按 turnId 去重）。
pub(crate) fn memory_suggested_for_turn(db: &Connection, task: &str, turn: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE task_id=?1 AND kind='memory.suggested'
         AND json_extract(payload_json,'$.turnId')=?2)",
        params![task, turn],
        |row| row.get(0),
    )?)
}

/// 某仓库全部任务的技能激活/反馈事件，按 seq 升序。payload 损坏
/// （非 JSON）的行跳过，与原统计口径一致。
pub(crate) fn skill_activity(db: &Connection, repo: &str) -> Result<Vec<Event>> {
    let mut stmt = db.prepare(
        "SELECT e.seq,e.task_id,e.kind,e.payload_json FROM events e
         JOIN tasks t ON t.id=e.task_id
         WHERE t.repo_id=?1 AND e.kind IN ('skill.activated','skill.feedback') ORDER BY e.seq",
    )?;
    let rows = stmt.query_map([repo], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    let mut events = Vec::new();
    for row in rows {
        let (seq, task, kind, payload) = row?;
        let Ok(data) = serde_json::from_str::<Value>(&payload) else {
            continue;
        };
        events.push(Event {
            seq,
            task,
            kind,
            data,
        });
    }
    Ok(events)
}

/// 按 seq 取一条技能激活记录的 payload；记录不存在返回 `None`，
/// payload 损坏响亮报错。
pub(crate) fn skill_activation(
    db: &Connection,
    task: &str,
    activation: i64,
) -> Result<Option<Value>> {
    let payload: Option<String> = db
        .query_row(
            "SELECT payload_json FROM events WHERE task_id=?1 AND seq=?2 AND kind='skill.activated'",
            params![task, activation],
            |row| row.get(0),
        )
        .optional()?;
    payload
        .map(|payload| serde_json::from_str::<Value>(&payload).context("技能激活记录损坏"))
        .transpose()
}

/// 该技能激活是否已提交反馈。
pub(crate) fn skill_feedback_recorded(
    db: &Connection,
    task: &str,
    activation: i64,
) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE task_id=?1 AND kind='skill.feedback' AND json_extract(payload_json,'$.activation')=?2)",
        params![task, activation],
        |row| row.get(0),
    )?)
}

/// 是否已有完全相同的技能安装记录（名称/版本/来源/摘要/目标全等）。
pub(crate) fn skill_install_recorded(
    db: &Connection,
    task: &str,
    name: &str,
    version: &str,
    source: &str,
    digest: &str,
    target: &str,
) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM events
            WHERE task_id=?1 AND kind='skill.installed'
              AND json_extract(payload_json,'$.name')=?2
              AND json_extract(payload_json,'$.version')=?3
              AND json_extract(payload_json,'$.source')=?4
              AND json_extract(payload_json,'$.digest')=?5
              AND json_extract(payload_json,'$.target')=?6
        )",
        params![task, name, version, source, digest, target],
        |row| row.get(0),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE tasks(id TEXT PRIMARY KEY, repo_id TEXT NOT NULL,
                 title TEXT NOT NULL, engine_id TEXT NOT NULL,
                 owns_worktree INTEGER NOT NULL DEFAULT 0, worktree_path TEXT);
             CREATE TABLE events(seq INTEGER PRIMARY KEY AUTOINCREMENT,
                 task_id TEXT NOT NULL, session_id TEXT NOT NULL,
                 kind TEXT NOT NULL, payload_json TEXT NOT NULL,
                 created_at INTEGER NOT NULL);
             INSERT INTO tasks VALUES('task-a','repo-1','甲','kernel',0,NULL);
             INSERT INTO tasks VALUES('task-b','repo-1','乙','kernel',0,NULL);",
        )
        .unwrap();
        db
    }

    #[test]
    fn append_read_page_and_latest_share_one_log() -> Result<()> {
        let db = fixture();
        append(&db, "task-a", "message.delta", json!({"chunk": 1}))?;
        append(&db, "task-b", "message.delta", json!({"chunk": 2}))?;
        append(&db, "task-a", "verify.result", json!({"status": "ok"}))?;

        let page = read_page(&db, "task-a", 0, 1)?;
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].data, json!({"chunk": 1}));
        let rest = read_page(&db, "task-a", page[0].seq, -1)?;
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].kind, "verify.result");
        assert_eq!(max_seq(&db)?, 3);
        assert!(exists(&db, "task-a", "verify.result")?);
        assert!(!exists(&db, "task-b", "verify.result")?);
        assert_eq!(
            payloads(&db, "task-a", "message.delta")?,
            vec![json!({"chunk": 1})]
        );
        let newest = latest(&db, "task-a", &["message.delta", "verify.result"])?.unwrap();
        assert_eq!(newest.kind, "verify.result");
        assert!(latest(&db, "task-b", &["verify.result"])?.is_none());
        Ok(())
    }

    #[test]
    fn conversation_keeps_untagged_turn_semantics_per_caller() -> Result<()> {
        let db = fixture();
        for data in [
            json!({"role": "user", "chunk": "问", "turnId": "t1"}),
            json!({"role": "agent", "chunk": "答", "turnId": "t1"}),
            json!({"role": "user", "chunk": "无轮次"}),
            json!({"role": "system", "chunk": "系统", "turnId": "t1"}),
            json!({"role": "user", "chunk": "本轮", "turnId": "t2"}),
        ] {
            append(&db, "task-a", "message.delta", data)?;
        }
        // ACP 口径（IS NOT）：包含无 turnId 行，排除本轮与 system。
        let included = conversation(&db, "task-a", "t2", 0, UntaggedTurns::Include)?;
        let chunks: Vec<&str> = included.iter().map(|entry| entry.chunk.as_str()).collect();
        assert_eq!(chunks, ["问", "答", "无轮次"]);
        assert_eq!(included[2].turn_id, None);
        // 内核口径（<>）：排除无 turnId 行；after_seq 再截掉 t1 的问。
        let excluded = conversation(&db, "task-a", "t2", 1, UntaggedTurns::Exclude)?;
        let chunks: Vec<&str> = excluded.iter().map(|entry| entry.chunk.as_str()).collect();
        assert_eq!(chunks, ["答"]);
        assert_eq!(excluded[0].turn_id.as_deref(), Some("t1"));
        Ok(())
    }

    #[test]
    fn pending_approval_and_queue_projections() -> Result<()> {
        let db = fixture();
        for (kind, data) in [
            ("permission.request", json!({"reqId": "r1"})),
            (
                "permission.decision",
                json!({"reqId": "r1", "rule": "rule-a", "reason": "why"}),
            ),
            // reqId 在裁决后复用：新请求重新待决。
            (
                "permission.request",
                json!({"reqId": "r1", "target": "edit:b"}),
            ),
            ("permission.request", json!({"reqId": "r2"})),
            ("prompt.queued", json!({"queueId": "q1", "text": "一"})),
            ("prompt.queued", json!({"queueId": "q2", "text": "二"})),
            ("prompt.dispatching", json!({"queueId": "q2", "text": "二"})),
            ("prompt.queued", json!({"queueId": "q3", "text": "三"})),
            ("prompt.cancelled", json!({"queueId": "q3", "text": "三"})),
        ] {
            append(&db, "task-a", kind, data)?;
        }
        let pending = pending_permission_requests(&db, Some("task-a"))?;
        let requests: Vec<&str> = pending
            .iter()
            .map(|(_, data)| data["reqId"].as_str().unwrap())
            .collect();
        assert_eq!(requests, ["r1", "r2"]);
        assert_eq!(pending[0].1["target"], "edit:b");
        assert_eq!(
            latest_permission_decision(&db, "task-a", "r1")?,
            Some(("rule-a".into(), "why".into()))
        );
        assert_eq!(latest_permission_decision(&db, "task-a", "r2")?, None);

        let queue = pending_queue(&db, "task-a")?;
        assert_eq!(queue.len(), 2);
        assert_eq!(queue[0].id, "q1");
        assert!(!queue[0].dispatching);
        assert_eq!(queue[1].id, "q2");
        assert!(queue[1].dispatching);
        Ok(())
    }

    #[test]
    fn usage_steer_and_last_turn_projections() -> Result<()> {
        let db = fixture();
        for (kind, data) in [
            (
                "kernel.usage",
                json!({"turnId": "t1", "input": 10, "cached": 4, "output": 2}),
            ),
            ("kernel.usage", json!({"input": -1})),
            (
                "prompt.steer_requested",
                json!({"turnId": "t1", "steerId": "s1"}),
            ),
            ("prompt.steered", json!({"turnId": "t1", "steerId": "s1"})),
            (
                "prompt.steer_requested",
                json!({"turnId": "t2", "steerId": "s2"}),
            ),
        ] {
            append(&db, "task-a", kind, data)?;
        }
        let series = usage_series(&db, "task-a")?;
        assert_eq!(series.len(), 2);
        assert_eq!(
            (series[0].turn.as_str(), series[0].input, series[0].cached),
            ("t1", 10, 4)
        );
        assert_eq!((series[1].turn.as_str(), series[1].input), ("", 0));
        assert_eq!(
            unresolved_steers(&db, "task-a")?,
            vec![("t2".to_string(), "s2".to_string())]
        );
        assert_eq!(last_turn_id(&db, "task-a")?.as_deref(), Some("t2"));
        assert_eq!(last_turn_id(&db, "task-b")?, None);
        Ok(())
    }

    #[test]
    fn skill_projections_skip_corrupt_payloads() -> Result<()> {
        let db = fixture();
        append(
            &db,
            "task-a",
            "skill.activated",
            json!({"name": "demo", "digest": "abc", "turnId": "t1"}),
        )?;
        // 损坏 payload：统计投影跳过，按 seq 单查响亮报错。
        db.execute(
            "INSERT INTO events(task_id,session_id,kind,payload_json,created_at) \
             VALUES('task-a','session-task-a','skill.activated','{broken',0)",
            [],
        )?;
        let activity = skill_activity(&db, "repo-1")?;
        assert_eq!(activity.len(), 1);
        assert_eq!(activity[0].data["name"], "demo");
        let activation = skill_activation(&db, "task-a", activity[0].seq)?.unwrap();
        assert_eq!(activation["digest"], "abc");
        assert!(skill_activation(&db, "task-a", 999)?.is_none());
        assert!(skill_activation(&db, "task-a", activity[0].seq + 1).is_err());

        assert!(!skill_feedback_recorded(&db, "task-a", activity[0].seq)?);
        append(
            &db,
            "task-a",
            "skill.feedback",
            json!({"activation": activity[0].seq, "useful": true}),
        )?;
        assert!(skill_feedback_recorded(&db, "task-a", activity[0].seq)?);

        append(
            &db,
            "task-a",
            "skill.installed",
            json!({"name": "demo", "version": "1", "source": "s",
                   "digest": "d", "target": "t"}),
        )?;
        assert!(skill_install_recorded(
            &db, "task-a", "demo", "1", "s", "d", "t"
        )?);
        assert!(!skill_install_recorded(
            &db, "task-a", "demo", "2", "s", "d", "t"
        )?);
        Ok(())
    }
}
