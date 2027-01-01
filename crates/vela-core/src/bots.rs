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

pub(crate) fn bot_for_task(db: &Connection, task: &str) -> Result<Option<String>> {
    db.query_row(
        "SELECT bot_id FROM bot_tasks WHERE task_id=?1",
        [task],
        |row| row.get(0),
    )
    .optional()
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
        self.changed();
        Ok(bot)
    }

    pub fn bot_delete(&self, id: &str) -> Result<()> {
        validate_bot_id(id)?;
        let mut db = self.db()?;
        let tx = db.transaction()?;
        tx.execute("DELETE FROM bot_tasks WHERE bot_id=?1", [id])?;
        ensure!(
            tx.execute("DELETE FROM bots WHERE id=?1", [id])? == 1,
            "Bot 不存在"
        );
        tx.commit()?;
        self.changed();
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
