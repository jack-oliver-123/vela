//! 审批与授权 deep module（issue #236）。
//!
//! 独占：策略 pattern 匹配与旧规则迁移、会话授权键的构造/查询/落库、
//! 待决项生命周期（请求/裁决/超时/取消结算）、`permission.request` /
//! `permission.decision` 事件落库、待审项对外摘要与崩溃恢复结算原语。
//! 调用方（内核工具、ACP、MCP、桌面命令）只提交目标、内容与来源，
//! 经 `Core::request_approval*` / `decide*` / `evaluate` 拿回决定，
//! 不再直接碰 `operator_policies`、`session_grants` 与审批事件 SQL。
//! `Active.pending` 仍是运行时待决项的存放处（回合占位与阶段在
//! turn_lifecycle，issue #239），其类型与裁决语义都收敛在本 module；重启恢复与正常裁决共用 `record_decision`。

use super::{
    append, event_log, id, kernel, now, transition, turn_lifecycle, Core, PromptDispatchResult,
};
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::sync::oneshot;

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
        "sha256": hex::encode(Sha256::digest(content.as_bytes())),
        "sensitive": sensitive,
    })
}

/// 递归剔除 detail 里的内容预览与命令清单，只留可落库/可回给模型
/// 的元数据（哈希/大小/标记）。预览只驻内存经审批卡展示（#95），
/// steps 含 verify/hook 命令原文（#466）；嵌套转发原待审 detail
/// （#467）时子对象里的同名字段同样不得泄漏。
pub(crate) fn strip_preview_fields(value: &mut Value) {
    match value {
        Value::Object(object) => {
            object.remove("preview");
            object.remove("steps");
            for child in object.values_mut() {
                strip_preview_fields(child);
            }
        }
        Value::Array(items) => {
            for child in items {
                strip_preview_fields(child);
            }
        }
        _ => {}
    }
}

/// 没有可核对内容预览时，任何 allow 都不可用，不分敏感与否
/// （issues #410、#504：非敏感 edit 无内容、read 未绑定当前
/// 文件同样是盲批）；含无法核对的未知语义字段时同样不可用
/// （issue #411，
/// 未知字段可能改变目标/范围，预览与实际执行可不一致）；预览
/// 被截断时同样不可用（issue #413，哈希覆盖全文但用户只看得
/// 到前 2000 字符，尾部从未审阅，allow_once 与会话授权都是
/// 盲批；完整预览分页需改协议/存储，暂 fail-closed 只能拒绝，
/// 超长内容拆小后重新请求）。ACP 侧已把这几类请求自动拒绝，
/// 这里再兜底其他生产方（kernel write_file、hook、prompt 等）
/// 与旧事件，前端同口径门控。拒绝不受影响。受保护文件 read
/// 的 detail 故意不带预览且 previewTruncated=false（按路径+
/// 哈希审批），不在此列。
pub(crate) fn approval_allow_blocked(detail: Option<&Value>) -> bool {
    detail.is_some_and(|detail| {
        detail["unknownSemantics"] == true
            || detail["previewTruncated"] == true
            || detail["previewUnavailable"] == true
    })
}

impl Approval {
    /// 会话授权键：带内容哈希时绑定到这一份内容，同目标换内容重新审批；
    /// 旧版按裸 target 落的授权因此不再命中（issue #95）。
    fn grant_target(&self) -> String {
        Self::grant_target_for(&self.target, self.detail.as_ref())
    }

    /// 会话授权键的唯一构造点：请求侧（尚无 Approval）与裁决侧共用，
    /// 避免两处拼法漂移后授权查不到或串到别的内容（issue #236）。
    fn grant_target_for(target: &str, detail: Option<&Value>) -> String {
        match detail.and_then(|detail| detail["sha256"].as_str()) {
            Some(hash) => format!("{target}#sha256:{hash}"),
            None => target.to_owned(),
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
            // 事件只记元数据（哈希/大小/敏感标记），预览不落库；steps 含
            // verify/hook 命令原文，同样不得落库（#251/#466）。嵌套转发
            // 原待审 detail 时（#467）预览可能藏在子对象里，递归剔除。
            let mut meta = detail.clone();
            strip_preview_fields(&mut meta);
            data["detail"] = meta;
        }
        if let Some((turn, call)) = kernel {
            data["turnId"] = json!(turn);
            data["callId"] = json!(call);
        }
        append(db, &self.task, "permission.request", data)?;
        crate::transition_with_code(db, &self.task, "NEEDS_YOU", "等待批准", "awaiting-approval")
    }
}

pub(crate) struct Pending {
    pub(crate) info: Approval,
    pub(crate) reply: oneshot::Sender<String>,
    pub(crate) kernel_call: Option<String>,
    pub(crate) requested_at: std::time::Instant,
    /// 放行后由任务的 agent 产生副作用（写文件/产品写工具/MCP/
    /// ACP edit 等）。「仅讨论」Bot 的这类审批一律拒绝（#475）；
    /// 只读披露与用户本人发起的操作（合并、交付、验收钩子）为
    /// false，不受 Bot 权限影响。待审期间 Bot 改成 discuss 时
    /// decide 据此强制拒绝，故须随待审项保存。
    pub(crate) agent_mutation: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum DecisionSource<'a> {
    Gui,
    BuiltinChat { task: &'a str, turn: &'a str },
    Timeout { task: &'a str, turn: &'a str },
    AgentTool,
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

pub(crate) fn pending_requests(
    db: &Connection,
    task: Option<&str>,
) -> Result<Vec<(String, Value)>> {
    event_log::pending_permission_requests(db, task)
}

/// 待审项对外列表（MCP approvals_list 与内核工具共用同一口径）。
pub(crate) fn pending_summaries(db: &Connection, task: Option<&str>) -> Result<Vec<Value>> {
    Ok(pending_requests(db, task)?
        .into_iter()
        .map(|(task, data)| approval_summary(&task, &data))
        .collect())
}

fn session_granted(db: &Connection, task: &str, target: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_grants WHERE session_id='session-'||?1 AND action_pattern=?2)",
        params![task, target], |row| row.get(0),
    )?)
}

/// 策略 pattern 语法（pattern_syntax=3，新建规则）：`*` 匹配任意长度字符，
/// `?` 匹配单个字符，`\` 转义下一个字符为字面量；其余字符（含 `%`、`_`）
/// 都是字面量，匹配大小写敏感。不再用 SQL LIKE：LIKE 的 `%`/`_` 通配与
/// ASCII 大小写不敏感会让 Allow 被意外放大，而界面提示的 `*` 在 LIKE 里
/// 只是字面量、Deny 会静默失效（issue #96）。
/// pattern_syntax=2 是从旧版 LIKE 迁移来的规则：语法同上，但字面量保留旧 LIKE 的
/// ASCII 大小写不敏感（`ascii_case_insensitive`），否则含大写字母的旧 Deny/Ask
/// 迁移后不再命中小写 target、静默失效（issue #226）。
/// pattern_syntax=1 是 #409 修复前的存量规则：已发布的 v0.2.0-beta.1 把旧
/// LIKE 规则迁移成 1（字面 `*` 被写成通配、大小写不敏感丢失），与当时
/// 新建的规则不可区分。补救口径见 `migrate_legacy_policy_patterns` 与
/// `evaluate`：Deny/Ask 升级为 2 恢复不敏感；含未转义 `*` 的 Allow 降级
/// 为 Ask 待用户复核（删除后重新添加即按 3 生效）。
pub(crate) fn policy_pattern_matches(
    pattern: &str,
    target: &str,
    ascii_case_insensitive: bool,
) -> bool {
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

/// pattern 是否含未转义的 `*` 通配（`\\*` 是字面量，不算）。
fn pattern_has_unescaped_star(pattern: &str) -> bool {
    let mut chars = pattern.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '*' => return true,
            '\\' => {
                chars.next();
            }
            _ => {}
        }
    }
    false
}

/// 存量规则是否需要用户复核：pattern_syntax=1 的 Allow 含未转义 `*` 时，
/// 该 `*` 可能是 beta.1 迁移把旧字面量放大成的通配（issue #409），
/// 也可能是用户当时有意写的通配，两者不可区分，只能降级确认。
fn policy_needs_legacy_review(pattern: &str, decision: &str, pattern_syntax: i64) -> bool {
    pattern_syntax == 1 && decision == "Allow" && pattern_has_unescaped_star(pattern)
}

pub(crate) fn migrate_legacy_policy_patterns(db: &Connection) -> Result<()> {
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
    // issue #409 补救：beta.1 已把旧 LIKE 规则迁移为 pattern_syntax=1 并
    // 丢失大小写不敏感，含大写字母的旧 Deny/Ask 因此静默失效。存量 1 与
    // 当时新建的规则不可区分，Deny/Ask 一律升级为 2 恢复 ASCII 不敏感：
    // 这只会让拦截/确认更宽（失败关闭），新建规则改标 3 不受影响。
    // 含未转义 `*` 的存量 Allow 不在此改写，由 evaluate 降级为 Ask 待复核。
    db.execute(
        "UPDATE operator_policies SET pattern_syntax=2
         WHERE pattern_syntax=1 AND decision IN ('Deny','Ask')",
        [],
    )?;
    Ok(())
}

pub(crate) fn evaluate(db: &Connection, target: &str) -> Result<Option<(String, String, String)>> {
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
            // issue #409：存量 Allow 的未转义 `*` 可能是 beta.1 迁移放大
            // 的字面量，不再免审放行，降级为 Ask 并在原因里说明复核方式；
            // 用户确认通配无误后删除重新添加，新规则标 3 恢复 Allow。
            if policy_needs_legacy_review(&pattern, &decision, pattern_syntax) {
                return Ok(Some((
                    id,
                    "Ask".into(),
                    format!(
                        "{reason}（旧版策略待复核：这条 Allow 的 * 可能来自旧版迁移放大，已暂时改为每次确认；确认无误后在设置中删除并重新添加即可恢复免审。）"
                    ),
                )));
            }
            return Ok(Some((id, decision, reason)));
        }
    }
    Ok(None)
}

/// `permission.decision` 事件的唯一落库点：正常裁决、策略拦截、
/// 会话授权命中、超时与崩溃恢复都经这里写，字段口径不再各写一份
/// （issue #236）。`extra` 里的键并入事件（如 rule/reason/note）。
pub(crate) fn record_decision(
    db: &Connection,
    task: &str,
    request: &str,
    choice: &str,
    decided_by: &str,
    extra: Value,
) -> Result<()> {
    let mut data = json!({"reqId":request,"decision":choice,"decidedBy":decided_by});
    if let (Some(object), Some(extra)) = (data.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            object.insert(key.clone(), value.clone());
        }
    }
    append(db, task, "permission.decision", data)
}

/// 策略裁决落库：决定事件 + Deny 时的 L3 硬拦截消息。
fn policy_decision(
    db: &Connection,
    task: &str,
    request: &str,
    choice: &str,
    rule: &str,
    reason: &str,
) -> Result<()> {
    record_decision(
        db,
        task,
        request,
        choice,
        "operator_policy",
        json!({"rule":rule,"reason":reason}),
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

/// 会话授权落库的唯一写入点（与 session_granted 的查询口径同处一地）。
/// 返回授权行 id：裁决交付失败时按 id 回滚这一行，不误删既有授权。
fn grant_session(db: &Connection, task: &str, grant_target: &str) -> Result<String> {
    let grant = id();
    db.execute(
        "INSERT INTO session_grants(id,session_id,action_pattern,granted_at) VALUES(?1,'session-'||?2,?3,?4)",
        params![grant, task, grant_target, now()],
    )?;
    append(
        db,
        task,
        "session_grant.created",
        json!({"sessionId":format!("session-{task}"),"target":grant_target}),
    )?;
    Ok(grant)
}

/// 裁决交付失败时回滚刚落的会话授权（issue #271）：等待方已退出
/// 说明这次批准没有被任何回合消费，不能留作之后自动免审。
fn revoke_session_grant(
    db: &mut Connection,
    task: &str,
    grant: &str,
    grant_target: &str,
) -> Result<()> {
    let tx = db.transaction()?;
    let removed = tx.execute("DELETE FROM session_grants WHERE id=?1", [grant])?;
    if removed == 1 {
        append(
            &tx,
            task,
            "session_grant.revoked",
            json!({"sessionId":format!("session-{task}"),"target":grant_target}),
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// 启动恢复：会话授权只活在本进程内，重启即清空。
pub(crate) fn clear_session_grants(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM session_grants", [])?;
    Ok(())
}

#[derive(Debug)]
pub(crate) struct Denied {
    pub rule: String,
    pub reason: String,
}

impl std::fmt::Display for Denied {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "审批拒绝：{} · {}", self.rule, self.reason)
    }
}

pub(crate) fn denied(core: &Core, task: &str, request: &str) -> Result<Denied> {
    let (rule, reason) =
        latest_decision_rule_reason(&*core.db()?, task, request)?.context("审批裁决记录缺失")?;
    Ok(Denied { rule, reason })
}

/// 某次审批最近一条裁决的规则与原因（内核拒绝时拼报错用）。
pub(crate) fn latest_decision_rule_reason(
    db: &Connection,
    task: &str,
    request: &str,
) -> Result<Option<(String, String)>> {
    event_log::latest_permission_decision(db, task, request)
}

impl Core {
    pub fn ask(&self, task: &str, request: &str, target: &str) -> Result<String> {
        // 通用入口无法判定目标是否只读，按 agent 写操作保守处理：
        // 「仅讨论」Bot 任务一律拒绝（issue #475）。
        let answer = self.request_approval(task, None, request, target, true)?;
        Ok(answer.blocking_recv().unwrap_or_else(|_| "deny".into()))
    }

    pub fn policies(&self) -> Result<Vec<serde_json::Value>> {
        let db = self.db()?;
        let mut stmt = db.prepare("SELECT id,scope,action_pattern,decision,reason,pattern_syntax FROM operator_policies ORDER BY created_at DESC")?;
        let rows = stmt.query_map([], |row| {
            let pattern = row.get::<_, String>(2)?;
            let decision = row.get::<_, String>(3)?;
            let pattern_syntax = row.get::<_, i64>(5)?;
            Ok(json!({
                "id":row.get::<_,String>(0)?,
                "scope":row.get::<_,String>(1)?,
                "pattern":pattern,
                "decision":decision,
                "reason":row.get::<_,String>(4)?,
                // issue #409：存量 Allow 待复核标记，界面据此提示用户
                // 删除重新添加以确认通配（evaluate 已降级为 Ask）。
                "legacyReview":policy_needs_legacy_review(&pattern,&decision,pattern_syntax)
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_policy(&self, pattern: &str, decision: &str, reason: &str) -> Result<String> {
        ensure!(matches!(decision, "Allow" | "Ask" | "Deny"), "无效策略决定");
        ensure!(!pattern.trim().is_empty(), "策略目标不能为空");
        ensure!(!reason.trim().is_empty(), "策略原因不能为空");
        let id = id();
        // 新建规则标 pattern_syntax=3，与 #409 修复前的存量 1 区分，
        // 否则新写的 Allow 通配会被误判为待复核、Deny 会被改成不敏感。
        self.db()?.execute(
            "INSERT INTO operator_policies(id,scope,action_pattern,decision,reason,created_at,pattern_syntax) VALUES(?1,'global',?2,?3,?4,?5,3)",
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
        agent_mutation: bool,
    ) -> Result<oneshot::Receiver<String>> {
        self.request_approval_inner(
            task,
            turn,
            request,
            target,
            None,
            None,
            true,
            false,
            agent_mutation,
        )
    }

    /// 当前待审项（含内容预览），供桌面审批卡展示；无待审返回 None。
    pub fn pending_approval(&self, task: &str) -> Result<Option<Approval>> {
        Ok(self
            .active()?
            .get(task)
            .filter(|entry| !entry.cancelled)
            .and_then(|entry| entry.pending.as_ref())
            .map(|pending| pending.info.clone()))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn request_approval_inner(
        &self,
        task: &str,
        turn: Option<&str>,
        request: &str,
        target: &str,
        kernel_call: Option<&str>,
        detail: Option<Value>,
        session_allowed: bool,
        force_prompt: bool,
        agent_mutation: bool,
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
            ensure!(entry.is_live(), "任务等待派发");
            ensure!(turn.is_none_or(|turn| entry.turn == turn), "审批轮次已失效");
            ensure!(entry.pending.is_none(), "已有待处理审批");
            let mut db = self.db()?;
            let tx = db.transaction()?;
            // 停用/已删除 Bot 的 agent 写操作审批拒绝（issue
            // #476）：停用/删除本应已 interrupt 本轮；若停止
            // 失败或竞态，批准也不能让它继续执行。只读审批
            // （agent_mutation=false：verify 钩子、review/
            // integrate/deliver、merge_queue 合并）豁免，删除
            // Bot 后历史分支仍可审查/交付/合并；MCP 待派发
            // 批准后仍经 prompt_task 现查，不留派发通道。规则
            // 名与原因经 policy_decision 透传，不出审批卡。
            if agent_mutation {
                if let Some((rule, reason)) = crate::bots::dispatch_denial(&tx, task)? {
                    entry.retry = None;
                    policy_decision(&tx, task, request, "deny", rule, &reason)?;
                    tx.commit()?;
                    self.changed();
                    let _ = reply.send("deny".into());
                    return Ok(answer);
                }
            }
            // 「仅讨论」Bot 的 agent 写操作在审批入口直接拒绝
            // （issue #475）：先于全局 Allow 策略与会话授权检查，
            // allow_session 落的旧授权也不能免审续写；规则名与
            // 原因经 policy_decision 透传，不出审批卡。
            if agent_mutation {
                if let Some((rule, reason)) = crate::bots::discuss_denial(&tx, task)? {
                    entry.retry = None;
                    policy_decision(&tx, task, request, "deny", rule, &reason)?;
                    tx.commit()?;
                    self.changed();
                    let _ = reply.send("deny".into());
                    return Ok(answer);
                }
            }
            let policy = evaluate(&tx, target)?;
            // 不允许会话授权的操作（敏感路径等）不查授权表，
            // 旧版裸 target 授权也不能让它免审（issue #95）。
            let grant_target = Approval::grant_target_for(target, detail.as_ref());
            // 无可核对预览/未知语义/预览截断时连既有会话授权也
            // 不重放（issue #410、#411、#413）：旧版落的授权不能
            // 让未完整审阅的内容免审，只呈现可拒绝的卡片。
            let allow_blocked = approval_allow_blocked(detail.as_ref());
            let granted = session_allowed
                && !allow_blocked
                && policy.is_none()
                && session_granted(&tx, task, &grant_target)?;
            let (rule, decision, reason) = policy.unwrap_or_else(|| {
                (
                    "NATIVE_APPROVAL".into(),
                    "Ask".into(),
                    "需要确认后继续。".into(),
                )
            });
            // 敏感且无可核对预览、含未知语义字段或预览截断时，
            // 连显式 Allow 策略也不自动放行（issue #410、#411、
            // #413）。
            if granted
                || !force_prompt && decision == "Allow" && !allow_blocked
                || decision == "Deny"
            {
                let choice = if granted {
                    "allow_session"
                } else if decision == "Allow" && !force_prompt {
                    "allow_once"
                } else {
                    "deny"
                };
                if choice == "deny" {
                    entry.retry = None;
                }
                if granted {
                    record_decision(
                        &tx,
                        task,
                        request,
                        choice,
                        "session_grant",
                        json!({"rule":grant_target}),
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
                session: session_allowed && !allow_blocked && rule == "NATIVE_APPROVAL",
                rule,
                reason,
                detail,
            };
            info.request(&tx, turn.zip(kernel_call))?;
            tx.commit()?;
            entry.suspend(Pending {
                info,
                reply,
                kernel_call: kernel_call.map(str::to_owned),
                requested_at: std::time::Instant::now(),
                agent_mutation,
            });
        }
        self.changed();
        Ok(answer)
    }

    pub fn decide(&self, request: &str, choice: &str) -> Result<()> {
        self.decide_from(request, choice, DecisionSource::Gui)
    }

    pub(crate) fn decide_for_agent(&self, request: &str, choice: &str) -> Result<()> {
        self.decide_from(request, choice, DecisionSource::AgentTool)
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

    pub(crate) fn decide_from(
        &self,
        request: &str,
        choice: &str,
        source: DecisionSource<'_>,
    ) -> Result<()> {
        ensure!(
            matches!(choice, "allow_once" | "allow_session" | "deny"),
            "无效审批选项"
        );
        let mut choice = choice;
        let (pending, granted) = {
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
            // stop 已发起（预取消/teardown）的审批一律失效：GUI
            // 来源此前不做轮次校验，stop 窗口内点「会话允许」会
            // 先落 grant 再因等待方退出报错且不回滚（issue #271）。
            if entry.cancelled {
                if matches!(source, DecisionSource::Timeout { .. }) {
                    return Ok(());
                }
                bail!("审批已失效");
            }
            let pending = entry.pending.as_ref().context("审批已失效")?;
            if choice != "deny" && approval_allow_blocked(pending.info.detail.as_ref()) {
                bail!("该操作没有完整可核对的内容预览，不能允许，只能拒绝");
            }
            // 等待方已退出时批准无从交付，先失效再谈落库，避免
            // grant 落了却没人消费（交付竞态另有回滚兜底）。
            if choice != "deny" && pending.reply.is_closed() {
                bail!("审批已失效");
            }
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
                        && entry.is_live()
                        && (!kernel_only || pending.kernel_call.is_some()),
                    "审批已失效"
                );
            }
            let decided_by = match source {
                DecisionSource::Gui => "user",
                DecisionSource::AgentTool => "agent_tool",
                DecisionSource::BuiltinChat { .. } => "builtin_harness_user",
                DecisionSource::Timeout { .. } => {
                    ensure!(choice == "deny", "无效审批选项");
                    "timeout"
                }
            };
            let mut granted: Option<(String, String, String)> = None;
            let mut db = self.db()?;
            let tx = db.transaction()?;
            let info = &pending.info;
            let policy = evaluate(&tx, &info.target)?;
            // 待审期间 Bot 被停用/删除、或被改成「仅讨论」时，
            // agent 写操作强制拒绝（issue #476/#475）：审批卡
            // 已出也不能批准，更不能落会话授权；与全局 Deny
            // 同口径透传规则名与原因。只读审批（verify/review/
            // merge 等 agent_mutation=false）豁免停用/删除，
            // 历史分支仍可审查/交付/合并（issue #476）。
            let discuss = if pending.agent_mutation {
                match crate::bots::dispatch_denial(&tx, task)? {
                    Some(denial) => Some(denial),
                    None => crate::bots::discuss_denial(&tx, task)?,
                }
            } else {
                None
            };
            if let Some((rule, reason)) = discuss {
                choice = "deny";
                if !entry.is_live() {
                    record_decision(
                        &tx,
                        task,
                        request,
                        choice,
                        "operator_policy",
                        json!({"rule":rule,"reason":reason}),
                    )?;
                } else {
                    policy_decision(&tx, task, request, choice, rule, &reason)?;
                }
            } else if let Some((rule, _, reason)) = policy
                .as_ref()
                .filter(|(_, decision, _)| decision == "Deny")
            {
                choice = "deny";
                if !entry.is_live() {
                    record_decision(
                        &tx,
                        task,
                        request,
                        choice,
                        "operator_policy",
                        json!({"rule":rule,"reason":reason}),
                    )?;
                } else {
                    policy_decision(&tx, task, request, choice, rule, reason)?;
                }
            } else {
                if choice == "allow_session" {
                    ensure!(info.session && policy.is_none(), "此操作不允许会话授权");
                    let target = info.grant_target();
                    let grant = grant_session(&tx, task, &target)?;
                    granted = Some((task.clone(), grant, target));
                }
                let extra = if choice == "deny" {
                    json!({"rule":info.rule,"reason":if matches!(source, DecisionSource::Timeout { .. }) {
                        "审批超时"
                    } else {
                        "用户拒绝"
                    }})
                } else {
                    json!({})
                };
                record_decision(&tx, task, request, choice, decided_by, extra)?;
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
            let pending = entry.resume().context("审批已处理")?;
            if let Some(key) = remove {
                active.remove(&key);
            }
            (pending, granted)
        };
        self.changed();
        if pending.reply.send(choice.into()).is_err() {
            // 交付失败回滚刚落的会话授权：这次批准没被消费，
            // 不能留作之后同 target 自动免审（issue #271）。
            if let Some((task, grant, target)) = granted {
                let mut db = self.db()?;
                revoke_session_grant(&mut db, &task, &grant, &target)?;
                self.changed();
            }
            bail!("审批已记录，但等待方已退出");
        }
        Ok(())
    }

    pub fn prompt_from_mcp(
        self: &Arc<Self>,
        task: &str,
        text: &str,
    ) -> Result<PromptDispatchResult> {
        self.prompt_with_deadline(task, text, std::time::Duration::from_secs(300))
    }

    pub(crate) fn prompt_with_deadline(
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
        let policy = evaluate(&tx, &target)?;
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
        // 预览截断的超长指令连显式 Allow 策略也不自动派发
        // （issue #413），与 request_approval_inner 同口径：只
        // 呈现可拒绝的卡片，拆小后重新请求。
        let detail = content_approval_detail("prompt", text, false);
        if decision == "Allow" && !approval_allow_blocked(Some(&detail)) {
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
            detail: Some(detail),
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
        turn_lifecycle::place_pending_dispatch(
            &mut active,
            task,
            req_id.clone(),
            idle_state,
            Pending {
                info,
                reply,
                kernel_call: None,
                requested_at: std::time::Instant::now(),
                // 派发 prompt 本身不是 agent 写操作：「仅讨论」Bot
                // 仍可被派发讨论，写工具在派发/审批层另行拒绝。
                agent_mutation: false,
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
            // 超时结算走回合状态机（issue #239）：仍挂起该审批时
            // 记录裁决、恢复派发前状态并移除占位。
            let settled = self.settle_pending_dispatch(task, request, |core, previous| {
                let mut db = core.db()?;
                let tx = db.transaction()?;
                record_decision(
                    &tx,
                    task,
                    request,
                    "deny",
                    "timeout",
                    json!({"reason":"审批超时"}),
                )?;
                transition(&tx, task, previous, "审批超时")?;
                tx.commit()?;
                Ok(())
            })?;
            if settled {
                return Ok(());
            }
        }
        let _guard = self.workspace_lock()?;
        let Some(previous) = self.take_awaiting_dispatch(task, request)? else {
            return Ok(());
        };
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_pattern_syntax_is_literal_except_star_and_question() {
        assert!(policy_pattern_matches(
            "mcp:prompt_send:*",
            "mcp:prompt_send:t1",
            false
        ));
        assert!(policy_pattern_matches("a?c", "abc", false));
        assert!(!policy_pattern_matches("a?c", "ac", false));
        assert!(!policy_pattern_matches("a%c", "abc", false));
        assert!(!policy_pattern_matches("a_c", "abc", false));
        assert!(!policy_pattern_matches("ABC", "abc", false));
        assert!(policy_pattern_matches("ABC", "abc", true));
        assert!(policy_pattern_matches(r"a\*c", "a*c", false));
        assert!(!policy_pattern_matches(r"a\*c", "abc", false));
    }

    #[test]
    fn legacy_pattern_migration_keeps_decision_scope() {
        assert_eq!(legacy_policy_pattern("mcp:%", "Deny"), "mcp:*");
        assert_eq!(legacy_policy_pattern("a_b", "Ask"), "a?b");
        assert_eq!(legacy_policy_pattern("mcp:*", "Allow"), r"mcp:\*");
        assert_eq!(legacy_policy_pattern("mcp:*", "Deny"), "mcp:*");
    }

    #[test]
    fn grant_target_binds_content_hash_when_present() {
        assert_eq!(
            Approval::grant_target_for("write:a.txt", None),
            "write:a.txt"
        );
        let detail = content_approval_detail("write", "hello", false);
        let bound = Approval::grant_target_for("write:a.txt", Some(&detail));
        assert!(bound.starts_with("write:a.txt#sha256:"));
        let other = content_approval_detail("write", "changed", false);
        assert_ne!(
            bound,
            Approval::grant_target_for("write:a.txt", Some(&other))
        );
        assert_eq!(detail["bytes"], 5);
    }

    #[test]
    fn without_preview_blocks_allow_regardless_of_sensitivity() {
        let blocked = json!({"kind":"acp_edit","sensitive":true,"previewUnavailable":true});
        assert!(approval_allow_blocked(Some(&blocked)));
        let shown = json!({"kind":"acp_edit","sensitive":true,"preview":"x"});
        assert!(!approval_allow_blocked(Some(&shown)));
        // Non-sensitive is no exception (issue #504): a plain
        // edit with no content / read unbound from its file is
        // the same blind allow.
        let plain = json!({"kind":"acp_edit","sensitive":false,"previewUnavailable":true});
        assert!(approval_allow_blocked(Some(&plain)));
        let plain_read = json!({"kind":"acp_read","sensitive":false,"previewUnavailable":true});
        assert!(approval_allow_blocked(Some(&plain_read)));
        // Unknown semantics block allow even with a preview and a
        // non-sensitive target (issue #411).
        let unknown =
            json!({"kind":"acp_edit","sensitive":false,"preview":"hi","unknownSemantics":true});
        assert!(approval_allow_blocked(Some(&unknown)));
        assert!(!approval_allow_blocked(None));
    }

    #[test]
    fn truncated_preview_blocks_allow() {
        // Preview cut at 2000 chars while the hash covers the
        // whole content: the tail was never reviewed, so neither
        // allow_once nor a session grant may approve it (issue
        // #413). Exactly at the cap nothing is hidden.
        let long = content_approval_detail("write_file", &"a".repeat(2001), false);
        assert_eq!(long["previewTruncated"], true);
        assert!(approval_allow_blocked(Some(&long)));
        let exact = content_approval_detail("write_file", &"a".repeat(2000), false);
        assert_eq!(exact["previewTruncated"], false);
        assert!(!approval_allow_blocked(Some(&exact)));
        // Protected-file read detail carries no preview by design
        // and reports previewTruncated=false (path+hash approval);
        // it stays approvable.
        let protected = json!({"kind":"acp_read","sensitive":true,"previewTruncated":false});
        assert!(!approval_allow_blocked(Some(&protected)));
    }

    #[test]
    fn strip_preview_fields_removes_nested_preview_and_steps() {
        // decide 卡嵌套转发原待审 detail（#467）：落库元数据里任何
        // 层级的 preview/steps 都不得保留，哈希等元数据保留。
        let mut detail = json!({
            "kind": "decide",
            "preview": "outer",
            "approval": {
                "detail": {
                    "kind": "write_file",
                    "preview": "inner",
                    "steps": [{"run": "echo hi"}],
                    "sha256": "abc",
                }
            },
            "items": [{"preview": "listed", "bytes": 3}],
        });
        strip_preview_fields(&mut detail);
        let persisted = detail.to_string();
        assert!(!persisted.contains("outer"), "{persisted}");
        assert!(!persisted.contains("inner"), "{persisted}");
        assert!(!persisted.contains("echo hi"), "{persisted}");
        assert!(!persisted.contains("listed"), "{persisted}");
        assert_eq!(detail["approval"]["detail"]["sha256"], "abc");
        assert_eq!(detail["items"][0]["bytes"], 3);
    }
}
