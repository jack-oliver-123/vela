//! prompt 派发：prompt/steer/queue、agent 更新落库与送达确认（issue #240 从 lib.rs 拆出）。

use super::{acp, agent, id, kernel, personal, Core, Task, Work};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc};

impl Core {
    pub fn prompt(self: &Arc<Self>, task: &str, text: &str) -> Result<()> {
        let _guard = self.workspace_lock()?;
        self.prompt_locked(task, text).map(drop)
    }

    pub(crate) fn check_managed_task_directory(&self, task: &Task) -> Result<()> {
        if task.managed {
            self.check_worktree(task)?;
        }
        Ok(())
    }

    pub(crate) fn prompt_task(&self, task: &str, text: &str) -> Result<Task> {
        ensure!(!text.trim().is_empty(), "消息不能为空");
        personal::check_budget(&*self.db()?, task)?;
        let current = self.task(task)?;
        ensure!(current.slot.is_some(), "请先唤醒任务");
        ensure!(!self.has_active_turn(task)?, "任务正在运行");
        // 停用/已删除 Bot 的已有私聊任务不能继续派发
        // （issue #476）：enabled 此前只在 bot_chat 建任务时查。
        if let Some((rule, reason)) = {
            let db = self.db()?;
            crate::bots::dispatch_denial(&db, task)?
        } {
            anyhow::bail!("{reason}（规则 {rule}）");
        }
        // Bot 权限模式不能覆盖 operator_policies 全局裁决：命中 Deny/Ask 时
        // 显式透传规则名与原因，Bot 侧没有写策略或自批入口。
        let bot_id = {
            let db = self.db()?;
            crate::bots::bot_for_task(&db, task)?
        };
        if let Some(bot_id) = bot_id {
            let target = ["bot:prompt:", bot_id.as_str()].concat();
            let policy = {
                let db = self.db()?;
                crate::approvals::evaluate(&db, &target)?
            };
            if let Some((rule, decision, reason)) = policy {
                if decision != "Allow" {
                    anyhow::bail!(
                        "全局策略优先于 Bot 权限模式：{decision}（规则 {rule}：{reason}）"
                    );
                }
            }
        }
        Ok(current)
    }

    pub(crate) fn prompt_locked(self: &Arc<Self>, task: &str, text: &str) -> Result<String> {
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
        self.begin_turn(task, work, turn.clone(), true)?;
        Ok(turn)
    }

    pub(crate) fn work_for(
        self: &Arc<Self>,
        engine_id: &str,
        text: &str,
        cwd: &Path,
    ) -> Result<Box<dyn Work>> {
        if engine_id == "mock-acp" {
            return Ok(Box::new(agent::Mock::spawn(text.to_owned(), cwd)?));
        }
        if engine_id == kernel::ENGINE_ID {
            return Ok(Box::new(kernel::KernelWork::new(
                self,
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
        // 停用/已删除 Bot 的任务不能插话续跑（issue #476）。
        if let Some((rule, reason)) = {
            let db = self.db()?;
            crate::bots::dispatch_denial(&db, task)?
        } {
            anyhow::bail!("{reason}（规则 {rule}）");
        }
        let mut active = self.active()?;
        let entry = active.get_mut(task).context("任务未运行")?;
        let work = entry.work.as_mut().context("任务未运行")?;
        if entry.step_steering {
            ensure!(
                !text.trim_start().starts_with("/skill:"),
                "技能指令请排队发送"
            );
        } else {
            ensure!(work.accepts_steer(), "当前引擎不支持当前轮插话");
        }
        let request = id();
        self.event(
            task,
            "prompt.steer_requested",
            json!({"turnId":entry.turn,"steerId":request,"text":text.trim()}),
        )?;
        let delivery = if entry.step_steering {
            Ok(())
        } else {
            work.steer(&request, text.trim())
        };
        if let Err(error) = delivery {
            self.event(
                task,
                "prompt.steer_rejected",
                json!({"turnId":entry.turn,"steerId":request,"reason":error.to_string()}),
            )?;
            return Err(error);
        }
        entry.steering.push((request, text.trim().into()));
        Ok(())
    }

    pub(crate) fn model_steers(
        &self,
        task: &str,
        turn: &str,
        finishing: bool,
    ) -> Result<Vec<(String, String)>> {
        // 插话结算时复查 Bot 状态（issue #476）：停用/删除
        // 本应已 interrupt 本轮；若停止失败，已排队插话也不能
        // 再喂给模型续跑。
        if let Some((rule, reason)) = {
            let db = self.db()?;
            crate::bots::dispatch_denial(&db, task)?
        } {
            anyhow::bail!("{reason}（规则 {rule}）");
        }
        let mut active = self.active()?;
        let entry = active
            .get_mut(task)
            .filter(|entry| entry.turn == turn)
            .context("插话轮次已结束")?;
        let accepting = !finishing || !entry.steering.is_empty();
        if entry.step_steering != accepting {
            entry.step_steering = accepting;
            self.changed();
        }
        Ok(entry.steering.clone())
    }

    /// 落库并确认插话（issue #472）：内核把插话以 User 项写入历史的
    /// 同一临界区内立即结算，发 `prompt.steered` 并从待结算列表
    /// 移除。此后即使本轮被 loop_guard / 预算 / 模型错误 / 取消
    /// 中断，teardown 也不会再对已落库插话发
    /// `prompt.steer_rejected`，与下一轮从库中读到的历史保持一致。
    ///
    /// `items` 末尾 `steers.len()` 项须为这些插话的 User 项。
    /// append 与 confirm 全程持有 active 锁（锁序 active→db，与
    /// interrupt_bookkeeping / steer / agent_update 一致），与
    /// teardown 结算互斥：内核先拿到锁时插话落库并确认，teardown
    /// 随后看到的待结算列表已无此编号；teardown 先完成时
    /// （`teardown == true`，或占位已移除 / 轮次已换）插话已被
    /// `prompt.steer_rejected` 结算，此时只落库非插话前缀、跳过
    /// 插话项与确认，避免 rejected+steered 双重结算，也避免已
    /// 拒绝插话仍进历史。预取消（`cancelled && !teardown`）时
    /// teardown 尚未结算，仍落库并确认。未在待结算列表中的编号
    /// 跳过确认，避免重复确认。
    ///
    /// 返回 `false` 表示 teardown 已抢先结算，调用方应结束本轮。
    pub(crate) fn append_and_confirm_steers(
        &self,
        task: &str,
        turn: &str,
        items: &[kernel::history::KernelItem],
        steers: &[(String, String)],
    ) -> Result<bool> {
        if steers.is_empty() {
            kernel::history::append_items(self, task, items)?;
            return Ok(true);
        }
        let mut active = self.active()?;
        let Some(entry) = active
            .get_mut(task)
            .filter(|entry| entry.turn == turn && !entry.teardown)
        else {
            drop(active);
            let prefix = items.len().saturating_sub(steers.len());
            kernel::history::append_items(self, task, &items[..prefix])?;
            return Ok(false);
        };
        kernel::history::append_items(self, task, items)?;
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
        for (request, _) in steers {
            if let Some(index) = entry.steering.iter().position(|(id, _)| id == request) {
                let text = &entry.steering[index].1;
                self.event(
                    task,
                    "prompt.steered",
                    json!({"turnId":turn,"steerId":request,"text":text}),
                )?;
                entry.steering.remove(index);
            }
        }
        Ok(true)
    }

    pub(crate) fn agent_update(&self, task: &str, turn: &str, message: &Value) -> Result<()> {
        let mut active = self.active()?;
        let entry = active.get_mut(task).context("任务已停止")?;
        ensure!(entry.turn == turn && !entry.cancelled, "回复轮次已失效");
        match message["type"].as_str() {
            Some("reasoning") => {
                let text = message["text"].as_str().context("缺少思考内容")?;
                self.event(
                    task,
                    "message.delta",
                    json!({"role":"thinking","chunk":text,"turnId":turn}),
                )?;
            }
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
                if let Some(index) = entry.steering.iter().position(|(id, _)| id == request) {
                    let text = &entry.steering[index].1;
                    self.event(
                        task,
                        "prompt.steered",
                        json!({"turnId":turn,"steerId":request,"text":text}),
                    )?;
                    entry.steering.remove(index);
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
            .filter(|entry| entry.turn == turn && !entry.cancelled && entry.coalescer.is_some())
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
        // 停用/已删除 Bot 的任务不能排队续跑（issue #476）。
        if let Some((rule, reason)) = {
            let db = self.db()?;
            crate::bots::dispatch_denial(&db, task)?
        } {
            anyhow::bail!("{reason}（规则 {rule}）");
        }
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
            .filter(|entry| entry.turn == turn && entry.is_live())
        else {
            return Ok(());
        };
        entry.queued.confirm(self, task, turn)
    }
}
