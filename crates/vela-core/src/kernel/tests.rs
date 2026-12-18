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

fn wait_task(core: &Core, task: &str) -> crate::Task {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let current = core.task(task).unwrap();
        if current.state == "READY_FOR_REVIEW" {
            return current;
        }
        assert!(Instant::now() < deadline, "任务未完成：{}", current.state);
        thread::sleep(Duration::from_millis(20));
    }
}

struct EnvGuard(Vec<(&'static str, Option<std::ffi::OsString>)>);

impl EnvGuard {
    fn set(&mut self, name: &'static str, value: Option<&str>) {
        if !self.0.iter().any(|(saved, _)| *saved == name) {
            self.0.push((name, std::env::var_os(name)));
        }
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (name, value) in self.0.drain(..) {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

fn fixture_task(core: &Core, repo_id: &str, title: &str) -> Result<String> {
    core.create_with_engine(repo_id, title, false, Some(ENGINE_ID))
}

fn fixture_model_env() -> EnvGuard {
    let mut env = EnvGuard(Vec::new());
    let command = crate::workspace::desktop()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    env.set(MODEL_COMMAND_ENV, Some(&command));
    env.set(MODEL_ARGS_ENV, Some(r#"["--model-fixture","中文 参数"]"#));
    env
}

fn mock_turn_padding(
    core: &Core,
    repo: &Path,
    repo_id: &str,
    task: &str,
    decision: &str,
    next: &str,
) -> Result<(u64, u64)> {
    let tools = tools_for(core, &core.repo(repo_id)?)?;
    let prefix = context_prefix(repo, &tools)?;
    let dynamic = dynamic_context(core, task)?;
    let total = estimate_messages(&prefix)
        + estimate_tokens(decision)
        + estimate_tokens("中文回复")
        + estimate_tokens(&format!("{next}\n\n{dynamic}"));
    let summary_tokens = estimate_tokens(SUMMARY_INSTRUCTION);
    let mut window = 1000;
    loop {
        let usable = usable_window(window, DEFAULT_RESERVED_OUTPUT_TOKENS.min(window / 4));
        let watermark = usable.saturating_mul(AUTO_COMPACT_PERCENT) / 100;
        if total >= watermark && total + summary_tokens <= usable {
            return Ok((window, total));
        }
        window += 100;
        assert!(window < 1_000_000, "无法构造压缩测试窗口");
    }
}

#[test]
fn turn_budget_checks_token_watermark_and_byte_fallback() -> Result<()> {
    let mut budget = TurnBudget {
        context_tokens: Some(10_000),
        reserved_output_tokens: 2_000,
        ..Default::default()
    };
    assert_eq!(usable_window(10_000, 2_000), 7_000);
    let watermark = budget.token_watermark().context("缺少 token 水位")?;
    assert_eq!(watermark, 5_600);
    budget.input = watermark - 1;
    assert!(!budget.should_auto_compact());
    budget.input = watermark;
    assert!(budget.should_auto_compact());

    let mut fallback = TurnBudget {
        request_bytes: BYTE_FALLBACK_WATERMARK - 1,
        ..Default::default()
    };
    assert!(!fallback.should_auto_compact());
    fallback.request_bytes = BYTE_FALLBACK_WATERMARK;
    assert!(fallback.should_auto_compact());
    Ok(())
}

#[test]
fn model_usage_supports_both_cache_fields_and_rejects_double_count() -> Result<()> {
    let current = model::parse_usage(&json!({
        "input_tokens": 100,
        "cached_input_tokens": 40,
        "cache_creation_input_tokens": 7,
        "output_tokens": 10
    }))?;
    assert_eq!(current.cached, 40);
    assert_eq!(current.cache_creation, Some(7));

    let fallback = model::parse_usage(&json!({
        "input_tokens": 100,
        "cache_read_input_tokens": 65,
        "output_tokens": 10
    }))?;
    assert_eq!(fallback.cached, 65);
    assert_eq!(fallback.cache_creation, None);

    for invalid in [
        json!({"input_tokens": 10, "cached_input_tokens": 11, "output_tokens": 1}),
        json!({"input_tokens": 10, "cache_read_input_tokens": 11, "output_tokens": 1}),
    ] {
        assert!(model::parse_usage(&invalid).is_err());
    }
    Ok(())
}

#[test]
fn context_prefix_is_byte_stable_and_sorts_mcp_servers() -> Result<()> {
    let _model = fixture_model_env();
    let repo = crate::tests::repo();
    fs::write(
        repo.path().join(".vela.yaml"),
        "mcpServers:\n  - zeta\n  - alpha\n  - beta\n",
    )?;
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let task = fixture_task(&core, &repo_id, "前缀")?;

    let first_tools = tools_for(&core, &core.repo(&repo_id)?)?;
    let second_tools = tools_for(&core, &core.repo(&repo_id)?)?;
    let mcp = first_tools
        .iter()
        .find(|tool| tool.name == "mcp_call")
        .context("缺少 mcp_call")?;
    assert_eq!(
        mcp.schema["properties"]["server"]["enum"],
        json!(["alpha", "beta", "zeta"])
    );
    let first = serde_json::to_vec(&context_prefix(repo.path(), &first_tools)?)?;
    let second = serde_json::to_vec(&context_prefix(repo.path(), &second_tools)?)?;
    assert_eq!(first, second);

    core.prompt(&task, "前缀检查")?;
    wait_task(&core, &task);
    assert_eq!(
        serde_json::to_vec(&context_prefix(repo.path(), &first_tools)?)?,
        first
    );
    Ok(())
}

#[test]
fn dynamic_context_only_enters_model_request_tail() -> Result<()> {
    let _model = fixture_model_env();
    let repo = crate::tests::repo();
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    let task = fixture_task(&core, &repo_id, "动态")?;
    let tools = tools_for(&core, &core.repo(&repo_id)?)?;
    let prefix = serde_json::to_vec(&context_prefix(repo.path(), &tools)?)?;

    core.prompt(&task, "第一轮原文")?;
    wait_task(&core, &task);
    core.prompt(&task, "动态检查")?;
    wait_task(&core, &task);

    let user_chunks: Vec<_> = core
        .events(&task, 0)?
        .into_iter()
        .filter(|event| event.kind == "message.delta" && event.data["role"] == "user")
        .map(|event| event.data["chunk"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(user_chunks, ["第一轮原文", "动态检查"]);
    assert!(user_chunks
        .iter()
        .all(|chunk| !chunk.contains("[动态上下文]")));
    assert_eq!(
        serde_json::to_vec(&context_prefix(repo.path(), &tools)?)?,
        prefix
    );
    Ok(())
}

#[test]
fn chunk_coalescer_batches_500_chunks_and_survives_reconnect() -> Result<()> {
    let _model = fixture_model_env();
    let repo = crate::tests::repo();
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    let task = fixture_task(&core, &repo_id, "合批")?;
    core.prompt(&task, "五百")?;
    wait_task(&core, &task);

    let expected = fixture_500_chunks().concat();
    let events = core.events(&task, 0)?;
    let chunks: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "message.delta" && event.data["role"] == "agent")
        .map(|event| event.data["chunk"].as_str().unwrap().to_owned())
        .collect();
    assert!(chunks.len() < 50, "合批未生效：{} 条", chunks.len());
    assert_eq!(chunks.concat(), expected);

    let cursor = events[events.len() / 2].seq;
    let prefix_text: String = events
        .iter()
        .filter(|event| event.seq <= cursor && event.data["role"] == "agent")
        .map(|event| event.data["chunk"].as_str().unwrap_or_default())
        .collect();
    let tail_before: Vec<_> = events
        .iter()
        .filter(|event| event.seq > cursor && event.data["role"] == "agent")
        .map(|event| event.data["chunk"].as_str().unwrap().to_owned())
        .collect();
    drop(core);

    let reopened = Core::open(home.path().to_owned())?;
    let tail_after: Vec<_> = reopened
        .events(&task, cursor)?
        .into_iter()
        .filter(|event| event.kind == "message.delta" && event.data["role"] == "agent")
        .map(|event| event.data["chunk"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(tail_after, tail_before);
    assert_eq!(prefix_text + &tail_after.concat(), expected);
    Ok(())
}

#[test]
fn chunk_coalescer_honors_time_and_utf8_byte_thresholds() {
    let mut coalescer = ChunkCoalescer::default();
    assert!(coalescer.push("中文").is_none());
    thread::sleep(CHUNK_FLUSH_INTERVAL + Duration::from_millis(10));
    assert_eq!(coalescer.due().as_deref(), Some("中文"));
    let large = "界".repeat(CHUNK_FLUSH_BYTES / "界".len() + 1);
    assert_eq!(coalescer.push(&large).as_deref(), Some(large.as_str()));
    assert!(coalescer.take().is_none());
}

#[test]
fn auto_compact_summary_carries_decisions_into_next_request() -> Result<()> {
    let _model = fixture_model_env();
    let repo = crate::tests::repo();
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    let task = fixture_task(&core, &repo_id, "摘要")?;
    let decision = format!("保留蓝色按钮 {}", "x".repeat(1200));
    core.prompt(&task, &decision)?;
    wait_task(&core, &task);

    let (window, _) = mock_turn_padding(&core, repo.path(), &repo_id, &task, &decision, "继续")?;
    let _env = {
        let mut env = EnvGuard(Vec::new());
        env.set(MODEL_CONTEXT_TOKENS_ENV, Some(&window.to_string()));
        env.set(MODEL_RESERVED_OUTPUT_TOKENS_ENV, None);
        env
    };
    core.prompt(&task, "继续")?;
    wait_task(&core, &task);

    let compacted = core
        .events(&task, 0)?
        .into_iter()
        .find(|event| event.kind == "kernel.compacted")
        .context("缺少主动压缩事件")?;
    assert_eq!(compacted.data["mode"], "summary");
    assert!(compacted.data["summary"]
        .as_str()
        .unwrap()
        .contains("保留蓝色按钮"));
    assert_eq!(compacted.data["reason"], "context_watermark");
    let usage: Vec<_> = core
        .events(&task, 0)?
        .into_iter()
        .filter(|event| event.kind == "kernel.usage" && event.data["source"] == "compact-summary")
        .collect();
    assert_eq!(usage.len(), 1);
    assert_eq!(usage[0].data["input"], 20);
    assert_eq!(usage[0].data["cached"], 15);
    assert_eq!(usage[0].data["output"], 8);
    let ledger: (i64, i64, i64, i64) = core.db()?.query_row(
        "SELECT COUNT(*),MAX(fresh_input_tokens),MAX(cached_input_tokens),MAX(output_tokens)
         FROM usage_ledger WHERE task_id=? AND model_id='compact-summary'",
        [&task],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    assert_eq!(ledger, (1, 5, 15, 8));
    Ok(())
}

#[test]
fn auto_compact_falls_back_to_truncate_when_summary_fails() -> Result<()> {
    let _model = fixture_model_env();
    let repo = crate::tests::repo();
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    let task = fixture_task(&core, &repo_id, "截断")?;
    let decision = format!("摘要失败 {}", "x".repeat(1200));
    core.prompt(&task, &decision)?;
    wait_task(&core, &task);

    let (window, _) =
        mock_turn_padding(&core, repo.path(), &repo_id, &task, &decision, "摘要后续")?;
    let _env = {
        let mut env = EnvGuard(Vec::new());
        env.set(MODEL_CONTEXT_TOKENS_ENV, Some(&window.to_string()));
        env.set(MODEL_RESERVED_OUTPUT_TOKENS_ENV, None);
        env
    };
    core.prompt(&task, "摘要后续")?;
    wait_task(&core, &task);

    let compacted = core
        .events(&task, 0)?
        .into_iter()
        .find(|event| event.kind == "kernel.compacted")
        .context("缺少降级压缩事件")?;
    assert_eq!(compacted.data["mode"], "truncate");
    assert!(compacted.data["summary"].is_null());
    assert_eq!(compacted.data["reason"], "summary_failed");
    Ok(())
}

#[test]
fn auto_compact_truncate_preserves_current_turn_tool_result() -> Result<()> {
    let _model = fixture_model_env();
    let repo = crate::tests::repo();
    let content = format!("保留工具结果 {}", "x".repeat(20_000));
    fs::write(repo.path().join("big.txt"), &content)?;
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    let task = fixture_task(&core, &repo_id, "工具压缩")?;
    let prompt = "工具压缩 摘要失败";
    let tools = tools_for(&core, &core.repo(&repo_id)?)?;
    let prefix = context_prefix(repo.path(), &tools)?;
    let dynamic = dynamic_context(&core, &task)?;
    let first = estimate_messages(&prefix) + estimate_tokens(&format!("{prompt}\n\n{dynamic}"));
    let assistant = json!({
        "text": "",
        "name": "read_file",
        "arguments": {"path": "big.txt"}
    })
    .to_string();
    let tool_result = json!({"text": content}).to_string();
    let after_tool = first + estimate_tokens(&assistant) + estimate_tokens(&tool_result);
    let summary_tokens = after_tool + estimate_tokens(SUMMARY_INSTRUCTION);
    let mut window = 1000;
    loop {
        let usable = usable_window(window, DEFAULT_RESERVED_OUTPUT_TOKENS.min(window / 4));
        let watermark = usable.saturating_mul(AUTO_COMPACT_PERCENT) / 100;
        if watermark > first && watermark <= after_tool && summary_tokens <= usable {
            break;
        }
        window += 100;
        assert!(window < 1_000_000, "无法构造工具后压缩窗口");
    }
    let _env = {
        let mut env = EnvGuard(Vec::new());
        env.set(MODEL_CONTEXT_TOKENS_ENV, Some(&window.to_string()));
        env.set(MODEL_RESERVED_OUTPUT_TOKENS_ENV, None);
        env
    };
    core.prompt(&task, prompt)?;
    wait_task(&core, &task);

    let events = core.events(&task, 0)?;
    let tool_calls = events
        .iter()
        .filter(|event| event.kind == "tool.call" && event.data["name"] == "read_file")
        .count();
    assert_eq!(
        tool_calls,
        1,
        "{:?}",
        events
            .iter()
            .map(|event| (&event.kind, &event.data))
            .collect::<Vec<_>>()
    );
    let compacted = events
        .iter()
        .find(|event| event.kind == "kernel.compacted")
        .context("缺少工具后压缩事件")?;
    assert_eq!(compacted.data["mode"], "truncate");
    assert!(compacted.data["summary"].is_null());
    assert_eq!(compacted.data["reason"], "summary_failed");
    assert!(events.iter().any(|event| {
        event.kind == "message.delta"
            && event.data["role"] == "agent"
            && event.data["chunk"]
                .as_str()
                .is_some_and(|chunk| chunk.contains("中文回复"))
    }));
    Ok(())
}

#[test]
fn auto_compact_runs_at_most_once_per_turn() -> Result<()> {
    let _model = fixture_model_env();
    let repo = crate::tests::repo();
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    let task = fixture_task(&core, &repo_id, "单次")?;
    let _env = {
        let mut env = EnvGuard(Vec::new());
        env.set(MODEL_CONTEXT_TOKENS_ENV, Some("1"));
        env.set(MODEL_RESERVED_OUTPUT_TOKENS_ENV, None);
        env
    };
    core.prompt(&task, "单次保护")?;
    wait_task(&core, &task);
    let compacted: Vec<_> = core
        .events(&task, 0)?
        .into_iter()
        .filter(|event| event.kind == "kernel.compacted")
        .collect();
    assert_eq!(compacted.len(), 1);
    assert_eq!(compacted[0].data["mode"], "truncate");
    Ok(())
}

#[test]
fn twenty_turn_usage_curve_and_status_keep_stable_prefix() -> Result<()> {
    let _model = fixture_model_env();
    let repo = crate::tests::repo();
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    let task = fixture_task(&core, &repo_id, "二十轮")?;
    let tools = tools_for(&core, &core.repo(&repo_id)?)?;
    let prefix = serde_json::to_vec(&context_prefix(repo.path(), &tools)?)?;

    for index in 0..20 {
        core.prompt(&task, &format!("第 {index} 轮"))?;
        wait_task(&core, &task);
    }
    let series = core.kernel_usage_series(&task)?;
    assert_eq!(series.len(), 20);
    for entry in &series {
        assert_eq!(entry["input"], 12);
        assert_eq!(entry["cached"], 9);
        assert_eq!(entry["output"], 2);
        assert_eq!(entry["cacheHitRatio"], 0.75);
        assert!(entry["turnId"].is_string());
    }

    core.prompt(&task, "/status")?;
    wait_task(&core, &task);
    let status = core
        .events(&task, 0)?
        .into_iter()
        .filter(|event| event.kind == "message.delta" && event.data["role"] == "agent")
        .filter_map(|event| event.data["chunk"].as_str().map(str::to_owned))
        .find(|chunk| chunk.starts_with("status "))
        .context("缺少 /status 输出")?;
    let report: Value = serde_json::from_str(status.trim_start_matches("status "))?;
    assert_eq!(report["usage"]["turns"], 20);
    assert_eq!(report["usage"]["cacheHitRatio"], 0.75);
    assert_eq!(report["usage"]["latest"]["cached"], 9);
    assert_eq!(
        serde_json::to_vec(&context_prefix(repo.path(), &tools)?)?,
        prefix
    );
    Ok(())
}

#[test]
fn ten_vela_create_calls_in_one_turn_are_not_capped() -> Result<()> {
    // The fixture emits ten vela_create calls in a single turn; the
    // bounded per-turn limit is 8, so all ten succeeding (with paired
    // completed events) proves the registry exemption end to end.
    let _model = fixture_model_env();
    let repo = crate::tests::repo();
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let task = fixture_task(&core, &repo_id, "批量")?;
    core.prompt(&task, "批量创建十个")?;
    wait_task(&core, &task);

    let created: Vec<_> = core
        .tasks()?
        .into_iter()
        .filter(|entry| entry.title.starts_with("批量任务 "))
        .collect();
    assert_eq!(created.len(), 10);
    assert!(created.iter().all(|entry| entry.managed));

    let events = core.events(&task, 0)?;
    let calls = events
        .iter()
        .filter(|event| event.kind == "tool.call" && event.data["name"] == "vela_create")
        .count();
    let completed = events
        .iter()
        .filter(|event| event.kind == "tool.result" && event.data["status"] == "completed")
        .count();
    assert_eq!(calls, 10);
    assert_eq!(completed, 10);
    Ok(())
}
