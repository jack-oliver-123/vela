//! 回合上下文与用量：活动回合/外部会话、对话历史、用量账本、技能激活与监控（issue #240 从 lib.rs 拆出）。

use super::{append, event_log, kernel, now, personal, skills, Core, SkillInvalidated};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, MutexGuard},
    thread,
    time::Duration,
};

impl Core {
    pub(crate) fn active_turn(&self, task: &str) -> Option<String> {
        self.active()
            .ok()?
            .get(task)
            .filter(|entry| entry.is_live())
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

    pub(crate) fn prior_transcript(&self, task: &str, turn: &str) -> Result<Vec<(String, String)>> {
        // 与内核 Turn::history 共用 event_log 对话投影；此处保留
        // 包含无 turnId 行、且无 seq 下界的既有口径。
        let db = self.db()?;
        Ok(
            event_log::conversation(&db, task, turn, i64::MIN, event_log::UntaggedTurns::Include)?
                .into_iter()
                .map(|entry| (entry.role, entry.chunk))
                .collect(),
        )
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

    pub(crate) fn record_usage_with_source(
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
        Ok(event_log::usage_series(&db, task_id)?
            .into_iter()
            .map(|sample| {
                let cache_hit_ratio = if sample.input == 0 {
                    0.0
                } else {
                    sample.cached as f64 / sample.input as f64
                };
                json!({
                    "turnId": sample.turn,
                    "input": sample.input,
                    "cached": sample.cached,
                    "output": sample.output,
                    "cacheHitRatio": cache_hit_ratio
                })
            })
            .collect())
    }

    pub(crate) fn workspace_lock(&self) -> Result<MutexGuard<'_, ()>> {
        self.workspace_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("工作区锁异常"))
    }
    /// Try to take `workspace_lock` for up to `wait`; `None` means another
    /// operation (possibly a long git/gh run) still holds it. Used by
    /// interrupt so stop is not starved behind that operation.
    pub(crate) fn workspace_lock_try(&self, wait: Duration) -> Option<MutexGuard<'_, ()>> {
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
            .filter(|entry| entry.turn == turn && entry.is_live())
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
    pub(crate) fn validate_activated(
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
                .filter(|entry| entry.turn == turn && entry.is_live())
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
            .filter(|entry| entry.turn == turn && entry.is_live())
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
            .filter(|entry| entry.turn == turn && entry.is_live())
        {
            entry.skill_disclosed = names;
        }
        Ok(())
    }
    pub(crate) fn skill_was_disclosed(&self, task: &str, turn: &str, name: &str) -> Result<bool> {
        Ok(self
            .active()?
            .get(task)
            .filter(|entry| entry.turn == turn && entry.is_live())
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
            .filter(|entry| entry.turn == turn && entry.is_live())
        {
            entry.pending_skill = name;
        }
        Ok(())
    }
    pub(crate) fn start_skill_monitor(self: &Arc<Self>, task: String, turn: String) {
        let weak = Arc::downgrade(self);
        thread::spawn(move || loop {
            let Some(core) = weak.upgrade() else { break };
            let snapshot = core.active().ok().and_then(|active| {
                active
                    .get(&task)
                    .filter(|entry| {
                        entry.turn == turn && !entry.cancelled && !entry.skills.is_empty()
                    })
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
}
