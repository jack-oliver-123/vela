use super::*;

fn with_turn(test: impl FnOnce(&Turn<'_>) -> Result<()>) -> Result<()> {
    let home = tempfile::tempdir()?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let id = core.register(repo.path())?;
    core.trust(&id, &core.preview(&id)?.0)?;
    let task = core.create_with_engine(&id, "对话", false, Some(ENGINE_ID))?;
    let turn = crate::id();
    core.active()?.insert(
        task.clone(),
        crate::Active {
            turn: turn.clone(),
            ..Default::default()
        },
    );
    test(&Turn {
        core: &core,
        task: &task,
        turn: &turn,
        cwd: repo.path(),
    })
}

#[test]
fn catalog_exposes_only_workspace_and_task_tools() -> Result<()> {
    let tools = tools();
    let expected = [
        "read_file",
        "glob",
        "grep",
        "write_file",
        "vela_tasks",
        "vela_task",
        "vela_events",
        "vela_diff",
        "vela_approvals",
        "vela_create",
    ];
    assert_eq!(tools.len(), expected.len());
    for name in expected {
        let tool = tools.iter().find(|t| t.name == name).context(name)?;
        assert!(!tool.description.is_empty());
        assert_eq!(tool.schema["type"], "object");
        assert!(tool.schema["properties"].is_object());
    }
    Ok(())
}

#[test]
fn managed_tasks_have_optional_paths_and_no_automatic_prompt() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        let unverified = core.add_engine("未验证", &std::env::current_exe()?, &[])?;
        let error = turn
            .tool("vela_create", &json!({"title":"拒绝", "engine":unverified}))
            .unwrap_err();
        assert!(error.to_string().contains("unverified"));
        assert!(error.to_string().contains("尚未运行准入探针"));
        assert!(!core.home.join("wt").exists());
        assert!(turn
            .tool("vela_create", &json!({"title":"拒绝", "managed":false}))
            .is_err());
        for i in 0..2 {
            let created = turn.tool("vela_create", &json!({"title":format!("任务 {i}")}))?;
            let id = created["task"].as_str().context("缺少 task")?;
            let details = turn.tool("vela_task", &json!({"task":id}))?;
            assert_eq!(details["managed"], true);
            assert_eq!(details["engine"], ENGINE_ID);
            assert!(core.home.join("wt").join(id).join(".git").is_file());
            assert!(core.active_turn(id).is_none());
            assert!(core.events(id, 0)?.is_empty());
        }
        let list = turn.tool("vela_tasks", &json!({}))?;
        let tasks = list["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 2);
        assert!(tasks.iter().all(|task| task.get("path").is_none()));
        let paths = turn.tool("vela_tasks", &json!({"includePaths":true}))?;
        for task in paths["tasks"].as_array().unwrap() {
            assert!(Path::new(task["path"].as_str().unwrap()).is_absolute());
        }
        Ok(())
    })
}

#[test]
fn stopped_turn_cannot_create_a_worktree_after_waiting_for_workspace() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        // Emulate a stop winning the workspace lock after the tool was selected.
        core.stop(turn.task)?;
        let error = turn
            .vela_tool("vela_create", &json!({"title":"已取消"}))
            .unwrap_err();
        assert!(error.to_string().contains("工具轮次已结束"));
        assert_eq!(core.tasks()?.len(), 1);
        assert!(!core.home.join("wt").exists());
        Ok(())
    })
}

#[test]
fn pages_use_exclusive_event_sequence_and_preserve_empty_cursor() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        let repo = core.task(turn.task)?.repo;
        let other = core.create_with_engine(&repo, "历史", false, Some(ENGINE_ID))?;
        for i in 0..702 {
            core.event(&other, "message.delta", json!({"chunk":i}))?;
            if i == 199 {
                core.event(turn.task, "message.delta", json!({"chunk":"隔离"}))?;
            }
        }
        let page = turn.tool("vela_events", &json!({"task":other}))?;
        assert_eq!(page["events"].as_array().unwrap().len(), 200);
        assert_eq!(page["nextCursor"], page["events"][199]["seq"]);
        let page = turn.tool(
            "vela_events",
            &json!({"task":other,"cursor":page["nextCursor"],"limit":1000}),
        )?;
        assert_eq!(page["events"].as_array().unwrap().len(), 500);
        assert_eq!(page["events"][0]["data"]["chunk"], 200);
        let tail = turn.tool(
            "vela_events",
            &json!({"task":other,"cursor":page["nextCursor"]}),
        )?;
        assert_eq!(tail["events"].as_array().unwrap().len(), 2);
        let empty = turn.tool(
            "vela_events",
            &json!({"task":other,"cursor":tail["nextCursor"]}),
        )?;
        assert_eq!(empty["events"], json!([]));
        assert_eq!(empty["nextCursor"], tail["nextCursor"]);
        Ok(())
    })
}

#[test]
fn diff_truncates_real_worktree_at_utf8_boundary() -> Result<()> {
    with_turn(|turn| {
        let args = json!({"task":turn.task});
        assert_eq!(
            turn.tool("vela_diff", &args)?,
            json!({"diff":"", "truncated":false})
        );
        fs::write(turn.cwd.join("README.md"), "界".repeat(100_000))?;
        let full = turn.core.diff(turn.task)?;
        let result = turn.tool("vela_diff", &args)?;
        assert_eq!(result["truncated"], true);
        let diff = result["diff"].as_str().unwrap();
        assert!((262_142..=262_144).contains(&diff.len()));
        assert!(full.starts_with(diff));
        Ok(())
    })
}

#[test]
fn approvals_match_task_and_request_and_exclude_decisions() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        let repo = core.task(turn.task)?.repo;
        let other = core.create_with_engine(&repo, "其他", false, Some(ENGINE_ID))?;
        let request = json!({"reqId":"same","ruleName":"check","reason":"原因","target":"test","riskLevel":"L2","allowSessionOption":true});
        for task in [turn.task, other.as_str()] {
            core.event(task, "permission.request", request.clone())?;
        }
        core.event(
            &other,
            "permission.decision",
            json!({"reqId":"same","decision":"deny","decidedBy":"timeout"}),
        )?;
        let pending = turn.tool("vela_approvals", &json!({}))?;
        assert_eq!(
            pending["approvals"],
            json!([{"task":turn.task,"reqId":"same","ruleName":"check","reason":"原因","target":"test"}])
        );
        core.event(
            turn.task,
            "permission.decision",
            json!({"reqId":"same","decision":"allow_once"}),
        )?;
        assert_eq!(
            turn.tool("vela_approvals", &json!({}))?["approvals"],
            json!([])
        );
        core.event(&other, "permission.request", request)?;
        assert_eq!(
            turn.tool("vela_approvals", &json!({"task":turn.task}))?["approvals"],
            json!([])
        );
        assert_eq!(
            turn.tool("vela_approvals", &json!({"task":other}))?["approvals"][0]["task"],
            other
        );
        Ok(())
    })
}

#[test]
fn successful_and_rejected_calls_have_paired_events() -> Result<()> {
    with_turn(|turn| {
        turn.tool("vela_tasks", &json!({}))?;
        let before = turn.core.policies()?;
        let error = turn.tool("vela_trust", &json!({})).unwrap_err();
        assert!(error.to_string().contains("未知内置工具"));
        assert_eq!(turn.core.policies()?, before);
        let events = turn.core.events(turn.task, 0)?;
        assert_eq!(events.len(), 4);
        for (pair, status) in events
            .as_chunks::<2>()
            .0
            .iter()
            .zip(["completed", "failed"])
        {
            assert_eq!(pair[0].kind, "tool.call");
            assert_eq!(pair[1].kind, "tool.result");
            assert_eq!(pair[0].data["callId"], pair[1].data["callId"]);
            assert_eq!(pair[1].data["status"], status);
            assert!(pair[1].data["durationMs"].is_u64());
        }
        Ok(())
    })
}
