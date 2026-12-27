use super::{registry, ToolSpec, Turn};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::time::Duration;

const MAX_STEPS: usize = 32;
const MAX_TOOLS: usize = 8;
const MAX_REPEATS: usize = 3;

#[derive(Debug)]
pub(super) struct Stop {
    pub kind: &'static str,
    pub reason: &'static str,
}

impl std::fmt::Display for Stop {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.reason)
    }
}

#[derive(Default)]
pub(super) struct Guard {
    steps: usize,
    calls: usize,
    previous: Option<Value>,
    repeats: usize,
    denied: Vec<(String, Value, Value)>,
}

impl Guard {
    pub fn begin_step(&mut self) -> Result<()> {
        if self.steps >= MAX_STEPS {
            bail!(Stop {
                kind: "budget_exhausted",
                reason: "本轮已达到 32 个模型步骤，请确认进度后继续",
            });
        }
        self.steps += 1;
        Ok(())
    }

    fn check_progress(&mut self, name: &str, args: &Value, result: &Value) -> Result<()> {
        let mut current = json!([name, args, result]);
        if let Some(fields) = current[2].as_object_mut() {
            for key in ["durationMs", "startedAt", "finishedAt"] {
                fields.remove(key);
            }
        }
        if self.previous.as_ref() == Some(&current) {
            self.repeats += 1;
        } else {
            self.previous = Some(current);
            self.repeats = 1;
        }
        if self.repeats >= MAX_REPEATS {
            bail!(Stop {
                kind: "loop_guard",
                reason: "连续三次调用相同工具，参数和结果没有变化，本轮已停止",
            });
        }
        Ok(())
    }

    pub fn observe(
        &mut self,
        turn: &Turn<'_>,
        tools: &[ToolSpec],
        name: &str,
        args: &Value,
    ) -> Result<Value> {
        let counted = registry::counts_toward_call_limit(name);
        let skipped = if counted && self.calls >= MAX_TOOLS {
            Some(
                json!({"kind":"tool_limit","reason":"达到单轮工具调用上限，请根据已有结果回答，不要继续调用工具"}),
            )
        } else if !tools.iter().any(|tool| tool.name == name) {
            Some(json!({"kind":"unknown_tool","reason":"工具不存在或未启用"}))
        } else if !args.is_object() {
            Some(json!({"kind":"invalid_arguments","reason":"工具参数必须是 JSON 对象"}))
        } else {
            self.denied
                .iter()
                .find(|(tool, input, _)| tool == name && args == input)
                .map(|(_, _, error)| error.clone())
        };
        let result = if let Some(error) = skipped {
            let active = turn.core.active()?;
            if !active
                .get(turn.task)
                .is_some_and(|entry| entry.turn == turn.turn && entry.work.is_some())
            {
                bail!("工具轮次已结束");
            }
            turn.core.event(
                turn.task,
                "kernel.tool_skipped",
                json!({
                    "turnId":turn.turn,"name":name,"error":error
                }),
            )?;
            json!({"error":error})
        } else {
            self.calls += usize::from(counted);
            match turn.settled_tool(name, args, Duration::from_secs(300))? {
                Ok(value) => value,
                Err(error) => {
                    if error.is::<crate::SkillInvalidated>()
                        || error.is::<rusqlite::Error>()
                        || turn.cancelled()
                    {
                        return Err(error);
                    }
                    if let Some(denied) = error.downcast_ref::<crate::approvals::Denied>() {
                        let detail = json!({
                            "kind":"approval_denied","rule":denied.rule,"reason":denied.reason,
                            "instruction":"Respect the denial. Do not repeat or bypass this action."
                        });
                        self.denied
                            .push((name.to_owned(), args.clone(), detail.clone()));
                        json!({"error":detail})
                    } else {
                        json!({"error":{"kind":"tool_failed","reason":error.to_string()}})
                    }
                }
            }
        };
        self.check_progress(name, args, &result)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_results_ignore_timing_but_changing_results_reset_the_guard() -> Result<()> {
        let mut guard = Guard::default();
        for count in [1, 1, 2, 2] {
            guard.begin_step()?;
            guard.check_progress(
                "read",
                &json!({}),
                &json!({"value":count,"durationMs":guard.steps}),
            )?;
        }
        let error = guard
            .check_progress("read", &json!({}), &json!({"value":2}))
            .unwrap_err();
        assert_eq!(error.downcast_ref::<Stop>().unwrap().kind, "loop_guard");
        Ok(())
    }

    #[test]
    fn step_budget_is_independent_of_tool_exemptions() -> Result<()> {
        let mut guard = Guard::default();
        for _ in 0..MAX_STEPS {
            guard.begin_step()?;
        }
        assert_eq!(guard.calls, 0);
        let error = guard.begin_step().unwrap_err();
        assert_eq!(
            error.downcast_ref::<Stop>().unwrap().kind,
            "budget_exhausted"
        );
        Ok(())
    }
}
