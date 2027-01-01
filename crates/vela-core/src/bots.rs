//! Bot 身份、私有私聊与 Bot×任务映射（Bots P0）。

use crate::{append, id, now, Core, MemoryStatus};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;

use crate::{Bot, BotTask};

const BOT_COLUMNS: &str = "id,name,role,model,permission,enabled,created_at,updated_at";

/// Bot id 同时用于磁盘路径 `bots/<botId>/...`，仅允许字母数字、`-` 与 `_`。
pub(crate) fn validate_bot_id(bot_id: &str) -> Result<()> {
    ensure!(!bot_id.is_empty() && bot_id.len() <= 64, "Bot 编号无效");
    ensure!(
        bot_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
        "Bot 编号无效"
    );
    Ok(())
}

fn validate_name(name: &str) -> Result<String> {
    let name = name.trim().to_owned();
    ensure!(
        (1..=40).contains(&name.chars().count()),
        "Bot 名称需为 1–40 个字符"
    );
    Ok(name)
}

fn validate_permission(permission: &str) -> Result<()> {
    ensure!(
        matches!(permission, "discuss" | "ask"),
        "Bot 权限仅支持 discuss 或 ask"
    );
    Ok(())
}

fn row_to_bot(row: &rusqlite::Row<'_>) -> rusqlite::Result<Bot> {
    Ok(Bot {
        id: row.get(0)?,
        name: row.get(1)?,
        role: row.get(2)?,
        model: row.get(3)?,
        permission: row.get(4)?,
        enabled: row.get::<_, i64>(5)? != 0,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

/// 「仅讨论」Bot 的写操作拒绝规则名（issue #475）：透传给模型与
/// 用户，与 operator_policies 的规则名同口径显式呈现，不静默拦截。
pub(crate) const DISCUSS_RULE: &str = "BOT_DISCUSS_READONLY";

/// 任务绑定的是「仅讨论」（discuss）Bot 时返回拒绝的规则名与
/// 原因；ask Bot 与普通任务返回 None。每次调用现查 bots 表，
/// Bot 权限中途改动（ask→discuss）立即生效，不依赖建任务时快照。
/// permission 此前只落库不消费，discuss 与 ask 行为一致（#475）。
pub(crate) fn discuss_denial(
    db: &Connection,
    task: &str,
) -> Result<Option<(&'static str, String)>> {
    let name: Option<String> = db
        .query_row(
            "SELECT b.name FROM bot_tasks bt JOIN bots b ON b.id=bt.bot_id
             WHERE bt.task_id=?1 AND b.permission='discuss'",
            [task],
            |row| row.get(0),
        )
        .optional()?;
    Ok(name.map(|name| {
        (
            DISCUSS_RULE,
            format!(
                "Bot「{name}」权限为仅讨论（discuss），不能执行写操作；\
                 如需操作请在 Bot 设置中改为「操作前询问」"
            ),
        )
    }))
}

/// 停用/已删除 Bot 的派发拒绝规则名（issue #476）：与 discuss
/// 规则同口径显式透传，不静默拦截。
pub(crate) const BOT_DISABLED_RULE: &str = "BOT_DISABLED";
pub(crate) const BOT_DELETED_RULE: &str = "BOT_DELETED";

fn deleted_reason(name: Option<&str>) -> String {
    match name.filter(|name| !name.is_empty()) {
        Some(name) => format!(
            "Bot「{name}」已删除，其历史私聊任务不能继续运行，\
             也不会回退注入个人共享记忆；如需继续请新建任务"
        ),
        None => "该任务曾属于已删除的 Bot，不能继续运行，\
                 也不会回退注入个人共享记忆；如需继续请新建任务"
            .into(),
    }
}

/// 任务绑定 Bot 已停用/已删除时返回拒绝的规则名与原因；启用中
/// 的 Bot 与普通任务返回 None。每次调用现查，不依赖建任务时
/// 快照：停用立即生效，重新启用立即恢复；删除靠
/// bot_task_tombstones 记住曾属 Bot（issue #476）。enabled
/// 此前只在 bot_chat 建任务时查，已有私聊任务可绕过停用/删除
/// 继续 prompt/steer/queue。
pub(crate) fn dispatch_denial(
    db: &Connection,
    task: &str,
) -> Result<Option<(&'static str, String)>> {
    let bound: Option<(Option<String>, Option<i64>)> = db
        .query_row(
            "SELECT b.name,b.enabled FROM bot_tasks bt
             LEFT JOIN bots b ON b.id=bt.bot_id WHERE bt.task_id=?1",
            [task],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((name, enabled)) = bound {
        return Ok(match (name, enabled) {
            (Some(name), Some(0)) => Some((
                BOT_DISABLED_RULE,
                format!(
                    "Bot「{name}」已停用，其私聊任务不能继续运行；\
                     如需继续请在 Bot 设置中重新启用"
                ),
            )),
            (Some(_), Some(_)) => None,
            // 映射还在但 Bot 行已消失（外键本应级联删映射）：
            // 按已删除处理，绝不回退成普通任务。
            _ => Some((BOT_DELETED_RULE, deleted_reason(None))),
        });
    }
    let former: Option<String> = db
        .query_row(
            "SELECT bot_name FROM bot_task_tombstones WHERE task_id=?1",
            [task],
            |row| row.get(0),
        )
        .optional()?;
    Ok(former.map(|name| (BOT_DELETED_RULE, deleted_reason(Some(&name)))))
}

/// 任务是否曾属于已删除的 Bot（记忆隔离用，issue #476）。
pub(crate) fn former_bot_task(db: &Connection, task: &str) -> Result<bool> {
    Ok(former_bot_id(db, task)?.is_some())
}

/// 曾属已删除 Bot 的任务原 Bot 编号（记忆写侧分流用，
/// issue #477）：墓碑保留 bot_id，已落盘候选补记事件时
/// 仍能定位原 Bot 记忆文件，不回退共享记忆。
pub(crate) fn former_bot_id(db: &Connection, task: &str) -> Result<Option<String>> {
    db.query_row(
        "SELECT bot_id FROM bot_task_tombstones WHERE task_id=?1",
        [task],
        |row| row.get(0),
    )
    .optional()
    .map_err(Into::into)
}

/// 存量回填（issue #476）：本修复前删除 Bot 会直接删掉
/// bot_tasks 映射，但 bot.session 事件还在。启动时据此为
/// Bot 已不存在、且当前无映射的历史任务补墓碑标记，恢复
/// 派发拒绝与记忆隔离；事件也已被清理的任务无法恢复。
pub(crate) fn backfill_bot_task_tombstones(db: &Connection) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO bot_task_tombstones(task_id,bot_id,bot_name,deleted_at)
         SELECT e.task_id, json_extract(e.payload_json,'$.botId'), '', ?1
         FROM events e
         WHERE e.kind='bot.session'
           AND json_extract(e.payload_json,'$.botId') IS NOT NULL
           AND EXISTS(SELECT 1 FROM tasks t WHERE t.id=e.task_id)
           AND NOT EXISTS(SELECT 1 FROM bots b
                          WHERE b.id=json_extract(e.payload_json,'$.botId'))
           AND NOT EXISTS(SELECT 1 FROM bot_tasks bt WHERE bt.task_id=e.task_id)",
        [now()],
    )?;
    Ok(())
}

pub(crate) fn bot_for_task(db: &Connection, task: &str) -> Result<Option<String>> {
    db.query_row(
        "SELECT bot_id FROM bot_tasks WHERE task_id=?1",
        [task],
        |row| row.get(0),
    )
    .optional()
    .map_err(Into::into)
}

fn bot_task_ids(db: &Connection, bot_id: &str) -> Result<Vec<String>> {
    let mut stmt =
        db.prepare("SELECT task_id FROM bot_tasks WHERE bot_id=?1 ORDER BY created_at,rowid")?;
    let rows = stmt.query_map([bot_id], |row| row.get(0))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Into::into)
}

pub(crate) fn bot_memory_location(db: &Connection, bot_id: &str, repo_id: &str) -> Result<String> {
    validate_bot_id(bot_id)?;
    let bot_exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM bots WHERE id=?1)",
        [bot_id],
        |row| row.get(0),
    )?;
    ensure!(bot_exists, "Bot 不存在");
    let repo_exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM repositories WHERE id=?1)",
        [repo_id],
        |row| row.get(0),
    )?;
    ensure!(repo_exists, "仓库不存在");
    Ok(format!("bots/{bot_id}/projects/{repo_id}/memory/INDEX.md"))
}

impl Core {
    pub fn bots(&self) -> Result<Vec<Bot>> {
        let db = self.db()?;
        let mut stmt = db.prepare(&format!(
            "SELECT {BOT_COLUMNS} FROM bots ORDER BY created_at,rowid"
        ))?;
        let rows = stmt.query_map([], row_to_bot)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn bot_create(
        &self,
        name: &str,
        role: &str,
        model: Option<&str>,
        permission: &str,
    ) -> Result<Bot> {
        let name = validate_name(name)?;
        validate_permission(permission)?;
        let model = model.map(str::trim).filter(|value| !value.is_empty());
        let db = self.db()?;
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM bots WHERE name=?1)",
            [&name],
            |row| row.get(0),
        )?;
        ensure!(!exists, "Bot 名称已存在：{name}");
        let key = id();
        validate_bot_id(&key)?;
        let stamp = now();
        db.execute(
            "INSERT INTO bots(id,name,role,model,permission,enabled,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,1,?6,?6)",
            params![key, name, role.trim(), model, permission, stamp],
        )?;
        let bot = db.query_row(
            &format!("SELECT {BOT_COLUMNS} FROM bots WHERE id=?1"),
            [&key],
            row_to_bot,
        )?;
        self.changed();
        Ok(bot)
    }

    pub fn bot_update(
        &self,
        id: &str,
        name: &str,
        role: &str,
        model: Option<&str>,
        permission: &str,
        enabled: bool,
    ) -> Result<Bot> {
        validate_bot_id(id)?;
        let name = validate_name(name)?;
        validate_permission(permission)?;
        let model = model.map(str::trim).filter(|value| !value.is_empty());
        // 与 prompt 派发同一把锁落库（issue #476）：prompt/
        // MCP prompt/repair 全程持 workspace_lock 从
        // prompt_task 现查到 begin_turn 占位。停用若不持锁，
        // 现查通过后、占位落下前停用落库且 stop 因无占位空转，
        // 随后仍能在已停用 Bot 上跑完整轮次。持锁后二选一：
        // 派发先占位（stop 能停到），或停用先落库（现查拒绝）。
        // 锁在 stop 前释放，勿持锁 interrupt 防死锁。
        let guard = self.workspace_lock()?;
        let db = self.db()?;
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM bots WHERE id=?1)",
            [id],
            |row| row.get(0),
        )?;
        ensure!(exists, "Bot 不存在");
        let conflict: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM bots WHERE name=?1 AND id<>?2)",
            params![&name, id],
            |row| row.get(0),
        )?;
        ensure!(!conflict, "Bot 名称已存在：{name}");
        db.execute(
            "UPDATE bots SET name=?1,role=?2,model=?3,permission=?4,enabled=?5,updated_at=?6
             WHERE id=?7",
            params![
                name,
                role.trim(),
                model,
                permission,
                enabled as i64,
                now(),
                id
            ],
        )?;
        let bot = db.query_row(
            &format!("SELECT {BOT_COLUMNS} FROM bots WHERE id=?1"),
            [id],
            row_to_bot,
        )?;
        let tasks = if enabled {
            Vec::new()
        } else {
            bot_task_ids(&db, id)?
        };
        drop(db);
        drop(guard);
        self.changed();
        // 停用必须真的停（issue #476）：正在运行的轮次、排队
        // 追问与待审批一并结算，不能靠已排队/待审批继续执行。
        // 先落库再停，停的过程中新派发已被 dispatch_denial 拒绝。
        if !enabled {
            self.stop_bot_tasks(&tasks, "bot_disabled", "Bot 已停用")
                .context("Bot 已停用，但停止其运行中的任务失败")?;
        }
        Ok(bot)
    }

    pub fn bot_delete(&self, id: &str) -> Result<()> {
        validate_bot_id(id)?;
        // 同 bot_update：持 workspace_lock 落库墓碑与删除，
        // 与 prompt 派发现查→占位互斥，关闭 TOCTOU（issue
        // #476）；释放后再 stop，勿持锁 interrupt。
        let tasks = {
            let _guard = self.workspace_lock()?;
            let mut db = self.db()?;
            let tx = db.transaction()?;
            let name: Option<String> = tx
                .query_row("SELECT name FROM bots WHERE id=?1", [id], |row| row.get(0))
                .optional()?;
            let name = name.context("Bot 不存在")?;
            let tasks = bot_task_ids(&tx, id)?;
            // 历史任务保留「曾属 Bot」标记（issue #476）：删
            // 映射后任务不得回退成普通任务注入个人共享记忆，
            // 派发也一律拒绝。Bot 记忆文件保留不动。
            for task in &tasks {
                tx.execute(
                    "INSERT OR REPLACE INTO bot_task_tombstones(task_id,bot_id,bot_name,deleted_at)
                     VALUES(?1,?2,?3,?4)",
                    params![task, id, name, now()],
                )?;
            }
            tx.execute("DELETE FROM bot_tasks WHERE bot_id=?1", [id])?;
            ensure!(
                tx.execute("DELETE FROM bots WHERE id=?1", [id])? == 1,
                "Bot 不存在"
            );
            tx.commit()?;
            tasks
        };
        self.changed();
        // 删除同样停活跃轮次/待审批（issue #476）；先落库，
        // 停止期间新派发已被墓碑标记拒绝。
        self.stop_bot_tasks(&tasks, "bot_deleted", "Bot 已删除")
            .context("Bot 已删除，但停止其运行中的任务失败")?;
        Ok(())
    }

    /// 停止 Bot 名下 prompt 类回合与 MCP 待派发占位（运行中、
    /// 审批挂起或待派发）：interrupt 事务内拒绝待审批、取消
    /// 排队追问与未确认插话。verify/review/merge 系统回合
    /// 不打断，删除 Bot 后历史分支仍可审查/交付/合并（issue
    /// #476）。逐个尝试，失败（含占位检查报错）汇总响亮返回，
    /// 不因单个任务报错中止整轮。
    fn stop_bot_tasks(&self, tasks: &[String], kind: &str, reason: &str) -> Result<()> {
        let mut failures = Vec::new();
        for task in tasks {
            match self.has_bot_stoppable_turn(task) {
                Ok(false) => continue,
                Ok(true) => {}
                Err(error) => {
                    failures.push(format!("{task}：{error:#}"));
                    continue;
                }
            }
            if let Err(error) = self.interrupt_with_kind(task, None, kind, reason) {
                failures.push(format!("{task}：{error:#}"));
            }
        }
        ensure!(
            failures.is_empty(),
            "停止 Bot 任务失败：{}",
            failures.join("；")
        );
        Ok(())
    }

    pub fn bot_chat(&self, bot_id: &str, repo: &str) -> Result<String> {
        validate_bot_id(bot_id)?;
        let bot: Bot = {
            let db = self.db()?;
            db.query_row(
                &format!("SELECT {BOT_COLUMNS} FROM bots WHERE id=?1"),
                [bot_id],
                row_to_bot,
            )
            .optional()?
            .context("Bot 不存在")?
        };
        ensure!(bot.enabled, "Bot 已停用：{}", bot.name);
        let guard = self.workspace_lock()?;
        // 已登记的独立会话目录（普通文件夹）直接用；否则以 repo 为工作目录，
        // managed = repo.is_git。repo 为空或未登记时懒建独立会话目录。
        let (repo_id, managed, created_session) = match self
            .repositories()?
            .into_iter()
            .find(|entry| entry.id == repo)
        {
            Some(entry) => (entry.id.clone(), entry.is_git, false),
            None => (
                self.session_workspace(&format!("bot-{}", bot.name))?,
                false,
                true,
            ),
        };
        {
            let db = self.db()?;
            let existing: Option<String> = db
                .query_row(
                    "SELECT bt.task_id FROM bot_tasks bt
                     JOIN tasks t ON t.id=bt.task_id
                     WHERE bt.bot_id=?1 AND bt.repo_id=?2
                       AND t.worktree_path IS NOT NULL AND t.state<>'SLEEPING_DONE'
                     ORDER BY bt.created_at LIMIT 1",
                    params![bot_id, repo_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(task_id) = existing {
                return Ok(task_id);
            }
        }
        let task_id = match self.create_with_engine_locked(
            &guard,
            &repo_id,
            &format!("@{} 私聊", bot.name),
            managed,
            None,
        ) {
            Ok(task_id) => task_id,
            Err(error) => {
                // 刚懒建的会话工作区建任务失败就回滚，不留孤儿目录与
                // 登记行（issue #461）；回滚失败保留原错误并记日志。
                if created_session {
                    if let Err(cleanup) = self.discard_session_workspace_locked(&repo_id) {
                        eprintln!("回滚 Bot 会话工作区 {repo_id} 失败：{cleanup:#}");
                    }
                }
                return Err(error);
            }
        };
        let mut db = self.db()?;
        let tx = db.transaction()?;
        tx.execute(
            "INSERT INTO bot_tasks(bot_id,task_id,repo_id,created_at) VALUES(?1,?2,?3,?4)",
            params![bot_id, task_id, repo_id, now()],
        )?;
        append(
            &tx,
            &task_id,
            "bot.session",
            json!({"botId":bot_id,"taskId":task_id,"repoId":repo_id}),
        )?;
        tx.commit()?;
        self.changed();
        Ok(task_id)
    }

    pub fn bot_tasks(&self) -> Result<Vec<BotTask>> {
        let db = self.db()?;
        let mut stmt =
            db.prepare("SELECT bot_id,task_id,repo_id FROM bot_tasks ORDER BY created_at,rowid")?;
        let rows = stmt.query_map([], |row| {
            Ok(BotTask {
                bot_id: row.get(0)?,
                task_id: row.get(1)?,
                repo_id: row.get(2)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn bot_memory_status(&self, bot_id: &str, repo: &str) -> Result<MemoryStatus> {
        self.bot_memory_status_inner(bot_id, repo)
    }

    pub fn bot_memory(&self, bot_id: &str, repo: &str) -> Result<String> {
        self.bot_memory_inner(bot_id, repo)
    }

    pub fn bot_save_memory(
        &self,
        bot_id: &str,
        repo: &str,
        expected: &str,
        content: &str,
    ) -> Result<()> {
        self.bot_save_memory_inner(bot_id, repo, expected, content)
    }
}

#[cfg(test)]
mod tests;
