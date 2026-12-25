use super::*;
use crate::Core;
use std::sync::Arc;

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(dir.path())
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Vela Test"]);
    git(&["config", "user.email", "vela@localhost"]);
    std::fs::write(dir.path().join("README.md"), "base\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "base"]);
    dir
}

fn fixture() -> (tempfile::TempDir, tempfile::TempDir, Arc<Core>, String) {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_path_buf()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let task = core
        .create_with_engine(&repo_id, "任务", true, Some(crate::kernel::ENGINE_ID))
        .unwrap();
    (home, repo, core, task)
}

fn task_path(core: &Core, id: &str) -> PathBuf {
    core.task(id).unwrap().path
}

#[test]
fn catalog_is_read_only_and_names_stable() {
    let names: Vec<_> = tools(false).into_iter().map(|tool| tool.name).collect();
    assert_eq!(
        names,
        [
            "tasks_list",
            "task_get",
            "events_query",
            "diff_get",
            "verify_evidence",
            "approvals_list"
        ]
    );
    assert!(!names.contains(&"prompt_send"));
    let enabled = tools(true);
    assert_eq!(enabled.len(), 7);
    assert_eq!(enabled[6].name, "prompt_send");
    assert_eq!(enabled[6].schema["required"], json!(["task", "text"]));
    assert_eq!(enabled[6].schema["additionalProperties"], false);
}

#[test]
fn readonly_queries_work_while_core_holds_lock() {
    let (home, _repo, core, id) = fixture();
    core.event(&id, "message.delta", json!({"chunk":"一"}))
        .unwrap();
    let db = open_read_only(home.path()).unwrap();
    let list = tasks(&db, &json!({}), None).unwrap();
    let rows = list["tasks"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].get("path").is_none());
    assert!(rows[0]["accepting_prompts"].is_null());
    assert!(rows[0]["terminal_open"].is_null());
    let with_path = tasks(&db, &json!({"includePaths":true}), None).unwrap();
    assert!(Path::new(with_path["tasks"][0]["path"].as_str().unwrap()).is_dir());
    assert_eq!(
        task_path(&core, &id),
        PathBuf::from(with_path["tasks"][0]["path"].as_str().unwrap())
    );
}

#[test]
fn events_are_paged_and_isolated() -> Result<()> {
    let (home, _repo, core, id) = fixture();
    for i in 0..702 {
        core.event(&id, "message.delta", json!({"chunk":i}))?;
    }
    let db = open_read_only(home.path()).unwrap();
    let first = events_query(&db, &json!({"task":id}))?;
    assert_eq!(first["events"].as_array().unwrap().len(), 200);
    let cursor = first["nextCursor"].as_i64().unwrap();
    let next = events_query(&db, &json!({"task":id,"cursor":cursor,"limit":500}))?;
    assert_eq!(next["events"].as_array().unwrap().len(), 500);
    let tail = events_query(&db, &json!({"task":id,"cursor":next["nextCursor"]}))?;
    assert_eq!(tail["events"].as_array().unwrap().len(), 2);
    let empty = events_query(&db, &json!({"task":id,"cursor":tail["nextCursor"]}))?;
    assert_eq!(empty["events"], json!([]));
    assert_eq!(empty["nextCursor"], tail["nextCursor"]);
    Ok(())
}

#[test]
fn diff_is_real_and_truncated_at_utf8_boundary() -> Result<()> {
    let (home, _repo, core, id) = fixture();
    let db = open_read_only(home.path()).unwrap();
    assert_eq!(diff_get(&db, &json!({"task":id}))?["truncated"], false);
    fs::write(
        task_path(&core, &id).join("README.md"),
        "界".repeat(100_000),
    )?;
    let full = core.diff(&id)?;
    let result = diff_get(&db, &json!({"task":id}))?;
    assert_eq!(result["truncated"], true);
    let truncated = result["diff"].as_str().unwrap();
    assert!((262_142..=262_144).contains(&truncated.len()));
    assert!(full.starts_with(truncated));
    Ok(())
}

#[test]
fn evidence_uses_registered_artifact_paths_only() -> Result<()> {
    let (home, _repo, core, id) = fixture();
    let dir = home.path().join("evidence").join(&id).join("r1").join("0");
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("report.md"), "ok")?;
    fs::write(dir.join("other.md"), "not registered")?;
    core.event(
        &id,
        "verify.result",
        json!({"runId":"r1","stepIndex":0,"artifactPaths":["report.md"]}),
    )?;
    let db = open_read_only(home.path()).unwrap();
    let result = verify_evidence(&db, home.path(), &json!({"task":id,"run":"r1","step":0}))?;
    assert_eq!(result["evidence"][0]["name"], "report.md");
    assert_eq!(result["evidence"].as_array().unwrap().len(), 1);
    let missing = verify_evidence(&db, home.path(), &json!({"task":id,"run":"r1","step":1}));
    assert!(missing.is_err());
    Ok(())
}

#[test]
fn approvals_only_include_unsettled_requests() -> Result<()> {
    let (home, _repo, core, id) = fixture();
    let other = core.create_with_engine(
        &core.task(&id)?.repo,
        "另一个",
        false,
        Some(crate::kernel::ENGINE_ID),
    )?;
    for task in [id.as_str(), other.as_str()] {
        core.event(
            task,
            "permission.request",
            json!({"reqId":"same","ruleName":"check","reason":"原因","target":"test"}),
        )?;
    }
    let db = open_read_only(home.path()).unwrap();
    assert_eq!(
        approvals_list(&db, &json!({}))?["approvals"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    core.event(
        &other,
        "permission.decision",
        json!({"reqId":"same","decision":"deny","decidedBy":"timeout"}),
    )?;
    let pending = approvals_list(&db, &json!({}))?;
    assert_eq!(pending["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(pending["approvals"][0]["task"], id);
    Ok(())
}

#[test]
fn audit_success_and_failure_gate_results() -> Result<()> {
    let (home, _repo, _core, _id) = fixture();
    let result = invoke(home.path(), Some("check"), "tasks_list", json!({}), false);
    assert!(result.is_ok());
    let db = open_read_only(home.path()).unwrap();
    let (actions, caller): (i64, String) = db.query_row(
        "SELECT COUNT(*), json_extract(command_or_target,'$.caller') FROM audit_logs WHERE task_id='mcp-server'",
        [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    assert_eq!(actions, 1);
    assert_eq!(caller, "check");
    drop(db);
    let writer = Connection::open(home.path().join("native.db"))?;
    writer.execute_batch("CREATE TRIGGER fail_audit BEFORE INSERT ON audit_logs BEGIN SELECT RAISE(ABORT,'审计失败'); END")?;
    drop(writer);
    let failed = invoke(home.path(), None, "tasks_list", json!({}), false);
    assert!(failed.is_err(), "审计失败必须阻止返回数据");
    Ok(())
}

#[test]
fn unknown_tools_and_bad_arguments_confuse_nothing() {
    let (home, _repo, _core, _id) = fixture();
    assert!(invoke(home.path(), None, "prompt_send", json!({}), false).is_err());
    assert!(invoke(
        home.path(),
        None,
        "tasks_list",
        json!({"unsafe":true}),
        false
    )
    .is_err());
    let db = open_read_only(home.path()).unwrap();
    let count: i64 = db
        .query_row("SELECT COUNT(*) FROM audit_logs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2, "拒绝调用也要留审计");
}

#[test]
fn skill_sync_protects_modified_files_and_external_dirs() -> Result<()> {
    let (home, _repo, _core, _id) = fixture();
    let file = generate_skill(home.path())?;
    assert_eq!(file, home.path().join("skills/vela/SKILL.md"));
    let content = fs::read_to_string(&file)?;
    assert!(content.contains("source: generated\n"));
    assert!(content.contains("version:"));
    assert!(content.contains("trust: product-builtin"));
    for tool in tools(true) {
        assert!(content.contains(tool.name));
    }
    assert!(content.contains("6 个只读工具"));
    assert!(content.contains("vela-mcp.exe serve --allow-write"));
    assert!(content.contains("pending_approval"));
    assert!(!content.contains("approval_decide"));
    assert!(!content.contains("commit_create"));
    assert_eq!(generate_skill(home.path())?, file, "重复生成应幂等");
    assert!(!home.path().join(".agents/skills/vela/SKILL.md").exists());
    assert!(!home.path().join(".claude/skills/vela/SKILL.md").exists());
    fs::write(&file, "custom")?;
    assert!(generate_skill(home.path()).is_err());
    // Edited generated body also refuses until restored.
    fs::write(&file, content.trim_end_matches('\n'))?;
    assert!(generate_skill(home.path()).is_err());
    Ok(())
}

#[test]
fn skill_edit_is_detected_by_body_hash() -> Result<()> {
    let (home, _repo, _core, _id) = fixture();
    let file = generate_skill(home.path())?;
    let content = fs::read_to_string(&file)?;
    fs::write(&file, content.replace("tasks_list", "changed"))?;
    assert!(generate_skill(home.path()).is_err());
    Ok(())
}

#[test]
fn prompt_send_uses_current_endpoint_and_audits_before_return() -> Result<()> {
    use crate::{bridge::Endpoint, mcp_pipe::Server};
    let (home, _repo, core, task) = fixture();
    let endpoint = Arc::new(Endpoint::Local(core.clone()));
    let server = Server::start(home.path(), endpoint.clone())?;
    assert!(Server::start(home.path(), endpoint.clone()).is_err());
    let text = "敏感指令\n第二行";
    let send = |text: &str| {
        invoke(
            home.path(),
            Some("test"),
            "prompt_send",
            json!({"task":task,"text":text}),
            true,
        )
    };
    let pending = send(text)?.structured_content.unwrap();
    assert_eq!(pending["status"], "pending_approval");
    assert_eq!(pending["ruleName"], "MCP_PROMPT_APPROVAL");
    let request = pending["reqId"].as_str().unwrap();
    let db = open_read_only(home.path())?;
    assert_eq!(
        approvals_list(&db, &json!({}))?["approvals"][0]["reqId"],
        request
    );
    assert_eq!(send(text)?.is_error, Some(true));
    core.decide(request, "deny")?;
    let policy = core.set_policy("mcp:*", "Deny", "外部禁令")?;
    let denied = send(text)?.structured_content.unwrap();
    assert_eq!(denied["status"], "denied");
    assert_eq!(denied["ruleName"], policy);
    assert_eq!(denied["reason"], "外部禁令");
    core.remove_policy(&policy)?;
    core.set_policy("mcp:*", "Allow", "测试")?;
    let dispatched = send("/status")?.structured_content.unwrap();
    assert_eq!(dispatched["status"], "dispatched");
    assert!(core.events(&task, 0)?.iter().any(|event| {
        event.data["turnId"] == dispatched["turn"] && event.data["role"] == "user"
    }));
    let other = tempfile::tempdir()?;
    server.switch(Arc::new(Endpoint::Local(Core::open(other.path().into())?)));
    let missing = send(text)?;
    assert!(serde_json::to_string(&missing)?.contains("任务不存在"));
    server.switch(endpoint);
    let records = db.prepare("SELECT policy_decision,command_or_target FROM audit_logs WHERE action_type='prompt_send' ORDER BY id")?
        .query_map([], |row| Ok((row.get::<_, String>(0)?,row.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(
        records.iter().map(|row| row.0.as_str()).collect::<Vec<_>>(),
        ["pending_approval", "error", "denied", "allowed", "error"]
    );
    assert!(records.iter().all(|row| !row.1.contains("敏感指令")));
    let target: Value = serde_json::from_str(&records[2].1)?;
    assert_eq!(target["rule"], policy);
    assert_eq!(target["reason"], "外部禁令");
    assert_eq!(target["textLength"], text.chars().count());
    core.set_policy("mcp:*", "Deny", "不可返回")?;
    core.db()?.execute_batch("CREATE TRIGGER fail_audit BEFORE INSERT ON audit_logs BEGIN SELECT RAISE(ABORT,'审计失败'); END")?;
    let failure = send(text).unwrap_err();
    assert!(failure.message.contains("审计写入失败"));
    assert!(!failure.message.contains("不可返回"));
    Ok(())
}

#[test]
fn desktop_offline_rejects_writes_but_keeps_read_only_tools() -> Result<()> {
    let (home, _repo, core, task) = fixture();
    let server = crate::mcp_pipe::Server::start(
        home.path(),
        Arc::new(crate::bridge::Endpoint::Local(core)),
    )?;
    drop(server);
    let result = invoke(
        home.path(),
        None,
        "prompt_send",
        json!({"task":task,"text":"指令"}),
        true,
    )?;
    assert_eq!(result.is_error, Some(true));
    assert!(serde_json::to_string(&result)?.contains("请先启动 Vela 桌面端"));
    let list = invoke(home.path(), None, "tasks_list", json!({}), true)?;
    assert_eq!(list.structured_content.unwrap()["tasks"][0]["id"], task);
    let db = open_read_only(home.path())?;
    let audit: String = db.query_row("SELECT group_concat(policy_decision) FROM (SELECT policy_decision FROM audit_logs ORDER BY id)", [], |row| row.get(0))?;
    assert_eq!(audit, "error,read_only");
    Ok(())
}

#[test]
fn prompt_send_intent_audit_gates_dispatch_and_key_dedupes_retry() -> Result<()> {
    use crate::{bridge::Endpoint, mcp_pipe::Server};
    let (home, _repo, core, task) = fixture();
    let _server = Server::start(home.path(), Arc::new(Endpoint::Local(core.clone())))?;
    core.set_policy("mcp:*", "Allow", "测试")?;
    let send = |text: &str, key: &str| {
        invoke(
            home.path(),
            Some("test"),
            "prompt_send",
            json!({"task":task,"text":text,"idempotencyKey":key}),
            true,
        )
    };
    let user_messages = |core: &Core| {
        core.events(&task, 0)
            .unwrap()
            .iter()
            .filter(|event| event.data["role"] == "user")
            .count()
    };
    // intent 审计写失败：不派发（issue #100，此前先执行后审计）。
    core.db()?.execute_batch(
        "CREATE TRIGGER fail_audit BEFORE INSERT ON audit_logs BEGIN SELECT RAISE(ABORT,'审计失败'); END",
    )?;
    let failure = send("/status", "key-intent").unwrap_err();
    assert!(
        failure.message.contains("审计写入失败"),
        "{}",
        failure.message
    );
    assert_eq!(user_messages(&core), 0, "审计失败不得已派发");
    core.db()?.execute_batch("DROP TRIGGER fail_audit")?;
    // 收口更新失败：intent 行保留、结果未知，同键重试回放首次结果不重复派发。
    core.db()?.execute_batch(
        "CREATE TRIGGER fail_finalize BEFORE UPDATE ON audit_logs BEGIN SELECT RAISE(ABORT,'收口失败'); END",
    )?;
    let failure = send("/status", "key-retry").unwrap_err();
    assert!(failure.message.contains("结果未知"), "{}", failure.message);
    assert!(failure.message.contains("key-retry"), "{}", failure.message);
    assert_eq!(user_messages(&core), 1);
    let db = open_read_only(home.path())?;
    let intent: i64 = db.query_row(
        "SELECT COUNT(*) FROM audit_logs WHERE policy_decision='intent'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(intent, 1, "收口失败应保留 intent 审计行");
    drop(db);
    core.db()?.execute_batch("DROP TRIGGER fail_finalize")?;
    let replay = send("/status", "key-retry")?.structured_content.unwrap();
    assert_eq!(replay["status"], "dispatched");
    assert_eq!(replay["idempotencyKey"], "key-retry");
    assert_eq!(user_messages(&core), 1, "同键重试不得重复派发");
    // 同键不同内容拒绝复用；换键是新指令。
    let conflict = send("另一条", "key-retry")?;
    assert_eq!(conflict.is_error, Some(true));
    assert!(serde_json::to_string(&conflict)?.contains("拒绝复用"));
    assert_eq!(user_messages(&core), 1);
    Ok(())
}

#[test]
fn schema_violations_are_rejected_before_execution() {
    let (home, _repo, _core, id) = fixture();
    let cases: Vec<(&str, Value, bool)> = vec![
        // 必填缺失 / 空字符串（minLength）/ 类型错误
        ("task_get", json!({}), false),
        ("task_get", json!({"task":""}), false),
        ("task_get", json!({"task":42}), false),
        ("tasks_list", json!({"includePaths":"yes"}), false),
        // 数值范围：超限报错，不再静默 clamp；0 与负数同样拒绝
        ("events_query", json!({"task":id,"limit":501}), false),
        ("events_query", json!({"task":id,"limit":0}), false),
        ("events_query", json!({"task":id,"cursor":-1}), false),
        ("events_query", json!({"task":id,"limit":1.5}), false),
        (
            "verify_evidence",
            json!({"task":id,"run":"r1","step":-1}),
            false,
        ),
        // prompt_send 空 text / 超长幂等键不得穿透到派发
        ("prompt_send", json!({"task":id,"text":""}), true),
        ("prompt_send", json!({"task":id}), true),
        (
            "prompt_send",
            json!({"task":id,"text":"指令","idempotencyKey":"k".repeat(129)}),
            true,
        ),
        // 参数本身不是对象
        ("tasks_list", json!([]), false),
    ];
    for (name, args, allow_write) in &cases {
        let error = invoke(home.path(), None, name, args.clone(), *allow_write)
            .expect_err("违反 schema 的调用必须被拒绝");
        assert!(
            error.message.contains("工具参数无效"),
            "{name} {args}: {}",
            error.message
        );
    }
    // 边界值仍可正常执行。
    let ok = invoke(
        home.path(),
        None,
        "events_query",
        json!({"task":id,"cursor":0,"limit":500}),
        false,
    )
    .unwrap();
    assert_ne!(ok.is_error, Some(true));
    // 拒绝调用留审计，但 prompt_send 不得留下 intent（即未进入派发路径）。
    let db = open_read_only(home.path()).unwrap();
    let (total, intents): (i64, i64) = db
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(policy_decision='intent'),0) FROM audit_logs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(total as usize, cases.len() + 1);
    assert_eq!(intents, 0);
}
