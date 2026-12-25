use super::{Binding, ToolEntry};
use crate::kernel::{Turn, ENGINE_ID};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

fn task_id_schema() -> Value {
    json!({"type":"string","minLength":1,"description":"Vela task ID"})
}

pub(super) const TOOLS: &[ToolEntry] = &[
    ToolEntry::new(
        "vela_tasks",
        "Read-only list of managed Vela task summaries. Set includePaths to get absolute worktree paths.",
        |_| {
            json!({"type":"object","properties":{"includePaths":{"type":"boolean","default":false}},"additionalProperties":false})
        },
        Binding::VelaRead(|turn, args, _, call, timeout| {
            let include_paths = match args.get("includePaths") {
                None => false,
                Some(value) => value.as_bool().context("includePaths 必须是布尔值")?,
            };
            let target = if include_paths {
                "kernel:vela_tasks:paths"
            } else {
                "kernel:vela_tasks:summary"
            };
            turn.approve(call, target, timeout)?;
            let repos = turn.core.repositories()?;
            let mut tasks = Vec::new();
            for entry in turn.core.tasks()?.into_iter().filter(|entry| entry.managed) {
                let repo = repos
                    .iter()
                    .find(|repo| repo.id == entry.repo)
                    .context("任务所属仓库不存在")?;
                let mut summary = json!({
                    "id":entry.id, "title":entry.title, "state":entry.state,
                    "repo":repo.id, "repoName":repo.name, "branch":entry.branch, "engine":entry.engine
                });
                if include_paths {
                    summary["path"] = json!(entry.path);
                }
                tasks.push(summary);
            }
            Ok(json!({"tasks":tasks}))
        }),
    ),
    ToolEntry::new(
        "vela_task",
        "Read-only status, engine, and worktree details for a Vela task.",
        |_| {
            json!({"type":"object","properties":{"task":task_id_schema()},"required":["task"],"additionalProperties":false})
        },
        Binding::VelaRead(|turn, args, name, call, timeout| {
            Ok(json!(turn.core.task(task_id(turn, args, name, call, timeout)?)?))
        }),
    ),
    ToolEntry::new(
        "vela_events",
        "Read-only events for a Vela task after cursor; use nextCursor to continue.",
        |_| {
            json!({"type":"object","properties":{"task":task_id_schema(),"cursor":{"type":"integer","minimum":0,"default":0},"limit":{"type":"integer","minimum":1,"maximum":500,"default":200}},"required":["task"],"additionalProperties":false})
        },
        Binding::VelaRead(|turn, args, name, call, timeout| {
            let cursor = match args.get("cursor") {
                None => 0,
                Some(value) => value
                    .as_i64()
                    .filter(|n| *n >= 0)
                    .context("cursor 必须是非负整数")?,
            };
            let limit = match args.get("limit") {
                None => 200,
                Some(value) => value
                    .as_u64()
                    .context("limit 必须是非负整数")?
                    .clamp(1, 500) as i64,
            };
            let id = task_id(turn, args, name, call, timeout)?;
            turn.core.task(id)?;
            let events = turn.core.event_page(id, cursor, limit)?;
            let next = events.last().map_or(cursor, |event| event.seq);
            Ok(json!({"events":events, "nextCursor":next}))
        }),
    ),
    ToolEntry::new(
        "vela_diff",
        "Read-only Git diff of a Vela task, marked truncated above 256 KiB.",
        |_| {
            json!({"type":"object","properties":{"task":task_id_schema()},"required":["task"],"additionalProperties":false})
        },
        Binding::VelaRead(|turn, args, name, call, timeout| {
            const LIMIT: usize = 256 * 1024;
            let mut diff = turn.core.diff(task_id(turn, args, name, call, timeout)?)?;
            let truncated = diff.len() > LIMIT;
            if truncated {
                diff.truncate(diff.floor_char_boundary(LIMIT));
            }
            Ok(json!({"diff":diff, "truncated":truncated}))
        }),
    ),
    ToolEntry::new(
        "vela_approvals",
        "Read-only list of pending Vela approval requests, optionally filtered by task.",
        |_| {
            json!({"type":"object","properties":{"task":task_id_schema()},"additionalProperties":false})
        },
        Binding::VelaRead(|turn, args, name, call, timeout| {
            let filter = if args.get("task").is_some() {
                Some(task_id(turn, args, name, call, timeout)?)
            } else {
                turn.approve(call, "kernel:vela_approvals:all", timeout)?;
                None
            };
            let approvals: Vec<_> = crate::pending_requests(&*turn.core.db()?, filter)?
                .into_iter()
                .map(|(task, data)| crate::approval_summary(&task, &data))
                .collect();
            Ok(json!({"approvals":approvals}))
        }),
    ),
    ToolEntry::new(
        "vela_create",
        "Create a managed Vela task with its own worktree; does not dispatch a prompt. Defaults to the current repository and Vela; optionally specify a repository ID and a verified engine ID.",
        |_| {
            json!({"type":"object","properties":{"repo":{"type":"string","minLength":1},"title":{"type":"string","minLength":1},"engine":{"type":"string","minLength":1,"default":ENGINE_ID}},"required":["title"],"additionalProperties":false})
        },
        Binding::VelaWrite(|turn, args, call, timeout| {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Create<'a> {
                title: &'a str,
                repo: Option<&'a str>,
                engine: Option<&'a str>,
            }
            let request = Create::deserialize(args)?;
            ensure!(!request.title.trim().is_empty(), "任务标题不能为空");
            let default_repo;
            let repo = match request.repo {
                Some(repo) => repo,
                None => {
                    default_repo = turn.core.task(turn.task)?.repo;
                    &default_repo
                }
            };
            let engine = request.engine.unwrap_or(ENGINE_ID);
            let key = serde_json::to_string(&[repo, engine, request.title])?;
            turn.approve(call, &format!("kernel:vela_create:{key}"), timeout)?;
            turn.create(repo, engine, request.title)
        }),
    )
    .without_call_limit(),
];

fn task_id<'a>(
    turn: &Turn<'_>,
    args: &'a Value,
    name: &str,
    call: &str,
    timeout: Duration,
) -> Result<&'a str> {
    let id = args["task"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .context("缺少任务 ID")?;
    if id != turn.task {
        turn.approve(call, &format!("kernel:{name}:task:{id}"), timeout)?;
    }
    Ok(id)
}

impl Turn<'_> {
    pub(in crate::kernel) fn create(&self, repo: &str, engine: &str, title: &str) -> Result<Value> {
        let guard = self.core.workspace_lock()?;
        ensure!(
            self.core.active_turn(self.task).as_deref() == Some(self.turn),
            "工具轮次已结束"
        );
        let id = self
            .core
            .create_with_engine_locked(&guard, repo, title, true, Some(engine))?;
        Ok(json!({"task":id, "repo":repo, "engine":engine}))
    }
}
