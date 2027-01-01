use super::{Binding, ToolEntry};
use crate::kernel::Turn;
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

pub(super) const TOOLS: &[ToolEntry] = &[
    ToolEntry::new(
        "skill_read",
        "Activate a skill by name from this turn's catalog, or read a supporting file of an activated skill by path.",
        |_| json!({"type":"object","properties":{"name":{"type":"string"},"path":{"type":"string"}},"required":["name"],"additionalProperties":false}),
        Binding::Skill(|turn, args, call, timeout| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Input {
                name: String,
                path: Option<String>,
            }
            let input: Input = serde_json::from_value(args.clone()).context("技能读取参数无效")?;
            ensure!(crate::skills::valid_name(&input.name), "技能名称无效");
            let core = turn.core;
            let already = core.activated_digest(turn.task, turn.turn, &input.name)?;
            if input.path.is_none() && already.is_none() {
                let status = core
                    .skills(Some(turn.task))?
                    .into_iter()
                    .find(|item| item.name == input.name)
                    .context("技能不存在")?;
                ensure!(
                    !status.disable_model_invocation,
                    "技能仅支持显式调用：{}",
                    input.name
                );
                ensure!(
                    core.skill_was_disclosed(turn.task, turn.turn, &input.name)?,
                    "技能未在本轮目录中披露：{}",
                    input.name
                );
                ensure!(
                    status.valid,
                    "技能无效：{}",
                    status.reason.unwrap_or_default()
                );
                ensure!(
                    status.trusted,
                    "技能未信任：{}",
                    status.reason.unwrap_or_default()
                );
                ensure!(
                    status.enabled,
                    "技能已禁用：{}",
                    status.reason.unwrap_or_default()
                );
                ensure!(!status.external_only, "技能仅供外部安装：{}", input.name);
            }
            if input.path.is_some() {
                ensure!(already.is_some(), "技能未在本轮激活：{}", input.name);
            }
            core.set_pending_skill(turn.task, turn.turn, Some(input.name.clone()))?;
            let result = (|| {
                let target = format!(
                    "kernel:skill_read:{}",
                    serde_json::to_string(&json!([input.name, input.path]))?
                );
                turn.policy_approval(call, &target, timeout, false)?;
                ensure!(
                    core.active_turn(turn.task).as_deref() == Some(turn.turn),
                    "工具轮次已结束"
                );
                core.check_turn_skills(turn.task, turn.turn, true)?;
                if let Some(path) = input.path {
                    let digest = core
                        .activated_digest(turn.task, turn.turn, &input.name)?
                        .context("技能未在本轮激活")?;
                    return core.skill_content(turn.task, &input.name, &digest, Some(&path));
                }
                if already.is_some() {
                    let digest = already.context("技能摘要缺失")?;
                    return core.skill_content(turn.task, &input.name, &digest, None);
                }
                let (text, _) =
                    core.activate_skill(turn.task, turn.turn, &input.name, "implicit")?;
                Ok(json!({"text": text}))
            })();
            if let Ok(mut active) = core.active() {
                if let Some(entry) = active
                    .get_mut(turn.task)
                    .filter(|entry| entry.turn == turn.turn)
                {
                    entry.pending_skill = None;
                }
            }
            result
        }),
    ),
    ToolEntry::new(
        "memory_suggest",
        "Propose a memory item for user confirmation; does not write any file.",
        |_| json!({"type":"object","properties":{"text":{"type":"string"}},"required":["text"],"additionalProperties":false}),
        Binding::Memory(|turn, args, call, timeout| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Input {
                text: String,
            }
            let input: Input = serde_json::from_value(args.clone()).context("记忆建议参数无效")?;
            let core = turn.core;
            ensure!(!input.text.trim().is_empty(), "记忆建议不能为空");
            ensure!(input.text.len() <= 4096, "记忆建议不能超过 4096 字节");
            ensure!(core.memory_enabled(turn.task)?, "当前会话记忆已关闭");
            ensure!(
                core.memory_candidate(turn.task, turn.turn)?.is_none(),
                "本轮已有记忆建议"
            );
            turn.policy_approval(call, "kernel:memory_suggest", timeout, true)?;
            ensure!(
                core.active_turn(turn.task).as_deref() == Some(turn.turn),
                "工具轮次已结束"
            );
            core.check_turn_skills(turn.task, turn.turn, true)?;
            ensure!(core.memory_enabled(turn.task)?, "当前会话记忆已关闭");
            core.suggest_memory(turn.task, turn.turn, &input.text)?;
            Ok(json!({"pending":true}))
        }),
    ),
];

impl Turn<'_> {
    fn policy_approval(
        &self,
        call: &str,
        target: &str,
        timeout: Duration,
        agent_mutation: bool,
    ) -> Result<()> {
        let policy = {
            let db = self.core.db()?;
            crate::approvals::evaluate(&db, target)?
        };
        if policy.is_some_and(|(_, decision, _)| matches!(decision.as_str(), "Ask" | "Deny")) {
            if agent_mutation {
                self.approve_write(call, target, timeout)?;
            } else {
                self.approve(call, target, timeout)?;
            }
        }
        Ok(())
    }
}
