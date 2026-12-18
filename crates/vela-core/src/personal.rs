use crate::{append, kernel::TurnBudget, workspace::safe_path, Core};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde_json::json;
use std::{env, fs, io::Write, path::PathBuf};

pub(super) fn cost(usage: &TurnBudget) -> Result<Option<f64>> {
    let Some(rates) = env::var_os("VELA_USD_PER_MILLION") else {
        return Ok(None);
    };
    if !usage.measured {
        return Ok(None);
    }
    let rates: [f64; 3] = serde_json::from_str(&rates.to_string_lossy())
        .context("VELA_USD_PER_MILLION 应为 [新输入,缓存输入,输出]")?;
    ensure!(
        rates.iter().all(|price| price.is_finite() && *price >= 0.),
        "单价必须非负"
    );
    let amount = ((usage.input - usage.cached) as f64 * rates[0]
        + usage.cached as f64 * rates[1]
        + usage.output as f64 * rates[2])
        / 1_000_000.;
    ensure!(amount.is_finite(), "费用溢出");
    Ok(Some(amount))
}

pub(super) fn check_budget(db: &Connection, task: &str) -> Result<()> {
    if let Some(limit) = env::var_os("VELA_TASK_BUDGET_USD") {
        let limit: f64 = limit
            .to_string_lossy()
            .parse()
            .context("任务预算需要正数")?;
        ensure!(limit.is_finite() && limit > 0., "任务预算需要正数");
        let spent: f64 = db.query_row(
            "SELECT total(estimated_cost_usd) FROM usage_ledger WHERE task_id=?",
            [task],
            |row| row.get(0),
        )?;
        ensure!(
            spent < limit,
            "已暂停：已知费用 ${spent:.6} 达到任务预算 ${limit:.6}"
        );
    }
    Ok(())
}

impl Core {
    pub fn today(&self) -> Result<String> {
        let db = self.db()?;
        let mut timeline = db.prepare("SELECT strftime('%H:%M',e.created_at/1000,'unixepoch','localtime'),t.title,e.kind,coalesce(json_extract(e.payload_json,'$.decision'),json_extract(e.payload_json,'$.status'),json_extract(e.payload_json,'$.nextState'),json_extract(e.payload_json,'$.action'),json_extract(e.payload_json,'$.branch'),'') FROM events e JOIN tasks t ON t.id=e.task_id WHERE date(e.created_at/1000,'unixepoch','localtime')=date('now','localtime') AND e.kind IN ('permission.decision','git.committed','git.pushed','verify.result','review.result','task.state_changed') ORDER BY e.seq DESC LIMIT 80")?;
        let lines = timeline
            .query_map([], |row| {
                Ok(format!(
                    "{}  {} · {}  {}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut ledger = db.prepare("SELECT t.title,t.engine_id,json_extract(e.payload_json,'$.source') source,sum(json_extract(e.payload_json,'$.input')),sum(json_extract(e.payload_json,'$.cached')),sum(json_extract(e.payload_json,'$.output')),CASE WHEN count(*)=count(json_extract(e.payload_json,'$.estimatedCostUsd')) THEN sum(json_extract(e.payload_json,'$.estimatedCostUsd')) END FROM events e JOIN tasks t ON t.id=e.task_id WHERE e.kind='kernel.usage' AND date(e.created_at/1000,'unixepoch','localtime')=date('now','localtime') GROUP BY t.id,t.engine_id,source ORDER BY max(e.seq) DESC LIMIT 100")?;
        let usage = ledger
            .query_map([], |row| {
                let input: u64 = row.get(3)?;
                let cached: u64 = row.get(4)?;
                let price = row
                    .get::<_, Option<f64>>(6)?
                    .map(|amount| format!("${amount:.6}"))
                    .unwrap_or_else(|| "费用未知".into());
                let ratio = if input == 0 {
                    "—".into()
                } else {
                    format!("{:.1}%", cached as f64 * 100. / input as f64)
                };
                Ok(format!(
                    "{} / {} · {}\n新输入 {} · 缓存 {cached} ({ratio}) · 输出 {} · {price}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    input.saturating_sub(cached),
                    row.get::<_, u64>(5)?
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(format!(
            "Today · 最近动态\n{}\n\n今日 Token 与已知费用 · 按任务和引擎\n{}",
            if lines.is_empty() {
                "今日暂无动态".into()
            } else {
                lines.join("\n")
            },
            if usage.is_empty() {
                "今日暂无用量数据，费用未知".into()
            } else {
                usage.join("\n\n")
            }
        ))
    }

    pub fn memory_enabled(&self, task: &str) -> Result<bool> {
        Ok(self.db()?.query_row("SELECT memory_capture_on AND EXISTS(SELECT 1 FROM events WHERE task_id=?1 AND kind='memory.switch') FROM sessions WHERE task_id=?1", [task], |row| row.get(0))?)
    }

    pub fn set_memory(&self, task: &str, enabled: bool) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        ensure!(
            tx.execute(
                "UPDATE sessions SET memory_capture_on=? WHERE task_id=?",
                (enabled, task)
            )? == 1,
            "会话不存在"
        );
        append(&tx, task, "memory.switch", json!({"enabled":enabled}))?;
        tx.commit()?;
        self.changed();
        Ok(())
    }

    fn memory_relative(&self, task: &str, project: bool) -> Result<String> {
        let repo: String =
            self.db()?
                .query_row("SELECT repo_id FROM tasks WHERE id=?", [task], |row| {
                    row.get(0)
                })?;
        Ok(if project {
            format!("projects/{repo}/memory/INDEX.md")
        } else {
            "memory/INDEX.md".into()
        })
    }

    /// 记忆索引相对 `~/.vela` 的位置，供 `/memory` 报告，不暴露绝对路径。
    pub(super) fn memory_location(&self, task: &str, project: bool) -> Result<String> {
        self.memory_relative(task, project)
    }

    fn memory_path(&self, task: &str, project: bool) -> Result<PathBuf> {
        safe_path(&self.home, &self.memory_relative(task, project)?)
    }

    pub fn memory(&self, task: &str, project: bool) -> Result<String> {
        let path = self.memory_path(task, project)?;
        if !path.try_exists()? {
            return Ok(String::new());
        }
        ensure!(
            path.is_file() && path.metadata()?.len() <= 16384,
            "记忆索引必须是 16 KiB 以内的 Markdown 文件"
        );
        Ok(fs::read_to_string(path)?)
    }

    pub fn save_memory(
        &self,
        task: &str,
        project: bool,
        expected: &str,
        content: &str,
    ) -> Result<()> {
        let _guard = self.workspace_lock()?;
        ensure!(self.memory_enabled(task)?, "当前会话记忆已关闭");
        ensure!(content.len() <= 16384, "记忆索引不能超过 16 KiB");
        ensure!(
            self.memory(task, project)? == expected,
            "记忆已在别处修改，请重新加载"
        );
        let path = self.memory_path(task, project)?;
        let parent = path.parent().context("记忆目录无效")?;
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(content.as_bytes())?;
        file.persist(path)?;
        self.event(task, "memory.saved", json!({"project":project}))
    }

    pub(super) fn with_memory(&self, task: &str, text: &str) -> Result<String> {
        let mut content = text.to_owned();
        if self.memory_enabled(task)? {
            for (project, label) in [(false, "个人"), (true, "项目")] {
                let note = self.memory(task, project)?;
                if !note.trim().is_empty() {
                    content.push_str(&format!("\n\n{label}记忆（仅参考）：\n{note}"));
                }
            }
        }
        Ok(content)
    }
}
