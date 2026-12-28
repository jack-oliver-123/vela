use super::*;
use std::collections::HashSet;

const PRODUCT_TOOLS: &[&str] = &[
    "vela_task_control",
    "vela_workspace_ops",
    "vela_catalog",
    "vela_policy_ops",
    "vela_memory_skills",
    "vela_terminal_ops",
    "vela_ops_status",
];

type Fixture = (
    tempfile::TempDir,
    tempfile::TempDir,
    Arc<Core>,
    String,
    String,
);

fn setup() -> Result<Fixture> {
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().to_owned())?;
    let repo = crate::tests::repo();
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let current = core.create_with_engine(&repo_id, "当前会话", false, Some(ENGINE_ID))?;
    let other = core.create_with_engine(&repo_id, "目标任务", false, Some(ENGINE_ID))?;
    Ok((home, repo, core, current, other))
}

fn insert_active(core: &Core, task: &str) -> String {
    let turn = crate::id();
    core.active().unwrap().insert(
        task.into(),
        crate::Active {
            turn: turn.clone(),
            ..Default::default()
        },
    );
    turn
}

fn with_active_turn(test: impl FnOnce(&Turn<'_>) -> Result<()>) -> Result<()> {
    let (_home, _repo, core, current, _other) = setup()?;
    let turn_id = insert_active(&core, &current);
    let cwd = core.task(&current)?.path;
    let result = test(&Turn {
        core: &core,
        task: &current,
        turn: &turn_id,
        cwd: &cwd,
        control: None,
    });
    core.active()?.remove(&current);
    result
}

fn call_now(turn: &Turn<'_>, name: &str, args: &Value) -> Result<Value> {
    turn.tool_with_timeout(name, args, Duration::from_millis(200))
}

fn approve_call(
    turn: &Turn<'_>,
    name: &str,
    args: Value,
    inspect: impl FnOnce(&Value) -> Result<()> + Send,
) -> Result<Value> {
    let core = turn.core;
    thread::scope(|scope| -> Result<Value> {
        let worker = scope.spawn(|| turn.tool_with_timeout(name, &args, Duration::from_secs(5)));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(pending) = core.pending_approval(turn.task)? {
                let request = pending.request.clone();
                let inspect_result = inspect(&json!({
                    "target": pending.target,
                    "ruleName": pending.rule,
                    "reason": pending.reason,
                    "session": pending.session,
                    "detail": pending.detail,
                }));
                let choice = if inspect_result.is_ok() {
                    "allow_once"
                } else {
                    "deny"
                };
                core.decide(&request, choice)?;
                let worker_result = worker.join().unwrap();
                inspect_result?;
                return worker_result;
            }
            if worker.is_finished() || Instant::now() >= deadline {
                let _ = worker.join();
                anyhow::bail!("缺少工具审批");
            }
            thread::sleep(Duration::from_millis(5));
        }
    })
}

#[test]
fn product_tools_are_registered_and_sorted_in_stable_prefix() -> Result<()> {
    let specs = tools();
    assert_eq!(specs.len(), 19);
    let names: HashSet<&str> = specs.iter().map(|spec| spec.name.as_str()).collect();
    assert_eq!(names.len(), 19);
    for name in PRODUCT_TOOLS {
        assert!(names.contains(name), "缺少工具 {name}");
        let entry = registry::lookup(name).unwrap();
        assert_eq!(entry.risk, ToolRisk::Write);
        assert_eq!(entry.scope, ToolScope::Vela);
        assert_eq!(entry.handler, ToolHandler::Product);
        assert!(entry.counts_toward_call_limit);
        let schema = &entry.spec(None).schema;
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], false);
        assert!(schema["properties"]["action"]["enum"].is_array());
        assert!(
            schema["properties"]["action"]["enum"]
                .as_array()
                .unwrap()
                .len()
                >= 3
        );
    }
    assert!(!registry::counts_toward_call_limit("vela_create"));
    assert!(!specs.iter().any(|spec| spec.name == "mcp_call"));

    let cwd = tempfile::tempdir()?;
    let first = context_prefix(cwd.path(), &specs)?;
    let mut reversed = specs.clone();
    reversed.reverse();
    let second = context_prefix(cwd.path(), &reversed)?;
    assert_eq!(
        serde_json::to_vec(&first)?,
        serde_json::to_vec(&second)?,
        "稳定前缀字节必须一致"
    );
    Ok(())
}

#[test]
fn product_tools_reject_malformed_arguments_without_requesting_approval() -> Result<()> {
    with_active_turn(|turn| {
        let bad_cases = [
            ("vela_task_control", Value::Null),
            ("vela_task_control", json!({})),
            ("vela_task_control", json!({"action":"unknown","task":"x"})),
            ("vela_task_control", json!({"action":"prompt","task":"x"})),
            (
                "vela_task_control",
                json!({"action":"prompt","task":"x","text":"hi","extra":1}),
            ),
            ("vela_workspace_ops", json!({"action":"verify"})),
            ("vela_catalog", json!({"action":"trust","repo":"r"})),
            (
                "vela_policy_ops",
                json!({"action":"set_policy","pattern":"a"}),
            ),
            ("vela_terminal_ops", json!({"action":"write","task":"t"})),
            ("vela_ops_status", json!({"action":"status","extra":1})),
        ];
        for (name, args) in bad_cases {
            let error = call_now(turn, name, &args).unwrap_err().to_string();
            assert!(
                !error.contains("审批已中断") && !error.contains("审批超时"),
                "{name} 参数无效却进入了审批：{error}"
            );
        }
        assert!(crate::approvals::pending_requests(&*turn.core.db()?, Some(turn.task))?.is_empty());
        Ok(())
    })
}

#[test]
fn self_targeting_is_rejected_without_prompting_the_user() -> Result<()> {
    with_active_turn(|turn| {
        for (name, args) in [
            (
                "vela_task_control",
                json!({"action":"stop","task":turn.task}),
            ),
            (
                "vela_task_control",
                json!({"action":"prompt","task":turn.task,"text":"loop"}),
            ),
            (
                "vela_workspace_ops",
                json!({"action":"verify","task":turn.task,"tier":"fast"}),
            ),
            (
                "vela_workspace_ops",
                json!({"action":"commit","task":turn.task,"message":"x"}),
            ),
            (
                "vela_workspace_ops",
                json!({"action":"checkpoint","task":turn.task,"restore":true}),
            ),
            (
                "vela_workspace_ops",
                json!({"action":"preview_commit","task":turn.task}),
            ),
        ] {
            let error = call_now(turn, name, &args).unwrap_err().to_string();
            assert!(error.contains("当前正在执行的任务"), "{name}: {error}");
        }
        assert!(crate::approvals::pending_requests(&*turn.core.db()?, Some(turn.task))?.is_empty());
        Ok(())
    })
}

#[test]
fn high_risk_actions_force_prompt_despite_allow_policy_and_propagate_deny() -> Result<()> {
    with_active_turn(|turn| {
        let core = turn.core.clone();
        let other = core
            .tasks()?
            .into_iter()
            .find(|t| t.id != turn.task)
            .unwrap()
            .id;
        core.set_policy("kernel:*", "Allow", "全局放开普通内核操作")?;

        let result = approve_call(
            turn,
            "vela_task_control",
            json!({"action":"prompt","task":other,"text":"去执行别的任务"}),
            |data| {
                assert_eq!(
                    data["target"],
                    format!("kernel:vela_task_control.prompt:{other}")
                );
                assert_eq!(data["detail"]["preview"], "去执行别的任务");
                Ok(())
            },
        )?;
        assert_eq!(result["ok"], true);
        assert_eq!(result["action"], "prompt");
        assert_eq!(result["target"], other);
        assert!(core.active()?.contains_key(&other));
        core.stop(&other)?;

        let grants: i64 = core
            .db()?
            .query_row("SELECT COUNT(*) FROM session_grants", [], |r| r.get(0))?;
        assert_eq!(grants, 0);

        let deny = core.set_policy(
            &format!("kernel:vela_task_control.stop:{other}"),
            "Deny",
            "禁止停止目标任务",
        )?;
        let error = turn
            .tool_with_timeout(
                "vela_task_control",
                &json!({"action":"stop","task":other}),
                Duration::from_millis(100),
            )
            .unwrap_err()
            .to_string();
        assert_eq!(error, format!("审批拒绝：{deny} · 禁止停止目标任务"));
        Ok(())
    })
}

#[test]
fn policy_decide_cannot_decide_current_task_and_audits_agent_decisions() -> Result<()> {
    with_active_turn(|turn| {
        let other = turn
            .core
            .tasks()?
            .into_iter()
            .find(|t| t.id != turn.task)
            .unwrap()
            .id;
        let other_turn = insert_active(turn.core, &other);

        let request_id = format!("kernel-self-{}", crate::id());
        let _rx = turn.core.request_approval_inner(
            turn.task,
            Some(turn.turn),
            &request_id,
            "kernel:write_file:self.rs",
            None,
            None,
            true,
            false,
        )?;
        let error = call_now(
            turn,
            "vela_policy_ops",
            &json!({"action":"decide","request":request_id,"choice":"allow_once"}),
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("不能通过工具裁决当前任务自身的审批"),
            "{error}"
        );
        turn.core.decide(&request_id, "deny")?;

        let other_req = format!("kernel-other-{}", crate::id());
        let core = turn.core.clone();
        let other_task = other.clone();
        let req_clone = other_req.clone();
        let answer = core.request_approval_inner(
            &other_task,
            Some(&other_turn),
            &req_clone,
            "kernel:write_file:other.rs",
            None,
            None,
            true,
            false,
        )?;
        let result = approve_call(
            turn,
            "vela_policy_ops",
            json!({"action":"decide","request":other_req,"choice":"deny"}),
            |data| {
                ensure!(data["detail"]["kind"] == "decide", "kind 不匹配");
                ensure!(
                    data["detail"]["preview"]
                        .as_str()
                        .is_some_and(|p| p.contains(&other)),
                    "预览缺少任务 ID"
                );
                Ok(())
            },
        )?;
        assert_eq!(result["choice"], "deny");
        assert_eq!(answer.blocking_recv().as_deref(), Ok("deny"));

        let events = turn.core.events(&other, 0)?;
        let decision = events
            .iter()
            .rfind(|e| e.kind == "permission.decision")
            .unwrap();
        assert_eq!(decision.data["decidedBy"], "agent_tool");
        assert_eq!(decision.data["decision"], "deny");
        turn.core.active()?.remove(&other);
        Ok(())
    })
}

#[test]
fn workspace_policy_and_memory_tools_work_end_to_end() -> Result<()> {
    with_active_turn(|turn| {
        let core = turn.core.clone();
        let rev = call_now(turn, "vela_ops_status", &json!({"action":"revision"}))?;
        assert!(rev["revision"].is_u64());

        let status = call_now(turn, "vela_ops_status", &json!({"action":"status"}))?;
        assert_eq!(status["engine"], ENGINE_ID);

        let policies = call_now(turn, "vela_policy_ops", &json!({"action":"policies"}))?;
        assert_eq!(policies["policies"], json!([]));

        let today = call_now(turn, "vela_memory_skills", &json!({"action":"today"}))?;
        assert!(today["text"].is_string());

        let engines = call_now(turn, "vela_catalog", &json!({"action":"engines"}))?;
        assert!(engines["engines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"] == ENGINE_ID));

        turn.core.set_memory(turn.task, true)?;
        let memory_base = call_now(
            turn,
            "vela_memory_skills",
            &json!({"action":"memory","task":turn.task,"project":true}),
        )?;
        let expected = memory_base["text"].as_str().unwrap().to_owned();
        let content = format!("{expected}编译用 cargo test\n");
        let result = approve_call(
            turn,
            "vela_memory_skills",
            json!({"action":"save_memory","task":turn.task,"project":true,"expected":expected,"content":content}),
            |data| {
                ensure!(data["detail"]["preview"] == content, "记忆预览不匹配");
                Ok(())
            },
        )?;
        assert_eq!(result["ok"], true);
        assert_eq!(core.memory(turn.task, true)?, "编译用 cargo test\n");

        let created = approve_call(
            turn,
            "vela_policy_ops",
            json!({"action":"set_policy","pattern":"kernel:test_rule:*","decision":"Ask","reason":"测试规则"}),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                assert!(preview.contains("kernel:test_rule:*"));
                Ok(())
            },
        )?;
        let policy_id = created["target"].as_str().unwrap().to_owned();
        approve_call(
            turn,
            "vela_policy_ops",
            json!({"action":"remove_policy","id":policy_id}),
            |_| Ok(()),
        )?;
        assert!(core.policies()?.is_empty());

        let compacted = approve_call(turn, "vela_ops_status", json!({"action":"compact"}), |_| {
            Ok(())
        })?;
        assert_eq!(compacted["ok"], true);
        Ok(())
    })
}

#[test]
fn terminal_ops_fail_explicitly_outside_windows_or_without_terminal() -> Result<()> {
    with_active_turn(|turn| {
        let error = call_now(
            turn,
            "vela_terminal_ops",
            &json!({"action":"snapshot","task":turn.task}),
        )
        .unwrap_err()
        .to_string();
        #[cfg(not(windows))]
        assert!(error.contains("WSL 不支持 Windows ConPTY"), "{error}");
        #[cfg(windows)]
        assert!(error.contains("终端未打开"), "{error}");
        Ok(())
    })
}

#[cfg(windows)]
#[test]
fn model_turn_uses_product_tools_end_to_end() -> Result<()> {
    crate::workspace::helper()?;
    let fixture =
        crate::workspace::binary(&format!("vela-test-model{}", std::env::consts::EXE_SUFFIX))?;
    ensure!(fixture.is_file(), "缺少模型夹具：{}", fixture.display());
    std::env::set_var(MODEL_COMMAND_ENV, fixture.to_string_lossy().as_ref());
    std::env::set_var(MODEL_ARGS_ENV, r#"["--model-fixture","中文 参数"]"#);
    struct ResetEnv;
    impl Drop for ResetEnv {
        fn drop(&mut self) {
            std::env::remove_var(crate::kernel::MODEL_COMMAND_ENV);
            std::env::remove_var(crate::kernel::MODEL_ARGS_ENV);
        }
    }
    let _reset = ResetEnv;

    let (_home, _repo, core, current, _other) = setup()?;
    let before = core.events(&current, 0)?.last().map_or(0, |e| e.seq);
    core.prompt(&current, "产品工具巡检")?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let state = core.task(&current)?.state;
        if state == "READY_FOR_REVIEW" {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "任务未完成：{state}，事件：{:?}",
            core.events(&current, before)?
                .iter()
                .map(|e| (&e.kind, &e.data))
                .collect::<Vec<_>>()
        );
        thread::sleep(Duration::from_millis(20));
    }
    core.active()?.remove(&current);

    let events = core.events(&current, before)?;
    let results: Vec<_> = events.iter().filter(|e| e.kind == "tool.result").collect();
    assert_eq!(results.len(), 4, "应完成四次工具调用：{events:?}");
    for result in &results {
        assert_eq!(result.data["status"], "completed");
    }
    assert!(events.iter().all(|e| e.kind != "kernel.interrupt"));
    Ok(())
}
