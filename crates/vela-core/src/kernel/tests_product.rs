use super::*;
use crate::bridge::BatchAction;
use crate::kernel::registry::product::{engine_probe_value, mcp_probe_value, validate_variant};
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

fn with_active_turn_home(
    test: impl FnOnce(&Turn<'_>, &std::path::Path) -> Result<()>,
) -> Result<()> {
    let (home, _repo, core, current, _other) = setup()?;
    let turn_id = insert_active(&core, &current);
    let cwd = core.task(&current)?.path;
    let result = test(
        &Turn {
            core: &core,
            task: &current,
            turn: &turn_id,
            cwd: &cwd,
            control: None,
        },
        home.path(),
    );
    core.active()?.remove(&current);
    result
}

fn with_active_turn(test: impl FnOnce(&Turn<'_>) -> Result<()>) -> Result<()> {
    with_active_turn_home(|turn, _home| test(turn))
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
    approve_call_with_choice(turn, name, args, "allow_once", inspect)
}

fn approve_call_with_choice(
    turn: &Turn<'_>,
    name: &str,
    args: Value,
    choice: &str,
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
                    choice
                } else {
                    "deny"
                };
                core.decide(&request, choice)?;
                let worker_result = worker.join().unwrap();
                inspect_result?;
                return worker_result;
            }
            if worker.is_finished() || Instant::now() >= deadline {
                let result = worker.join().unwrap();
                anyhow::bail!("缺少工具审批（工具提前返回：{result:?}）");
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
            true,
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
            true,
        )?;
        let result = approve_call(
            turn,
            "vela_policy_ops",
            json!({"action":"decide","request":other_req,"choice":"deny"}),
            |data| {
                ensure!(data["detail"]["kind"] == "decide", "kind 不匹配");
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains(&other), "预览缺少任务 ID");
                ensure!(
                    preview.contains("kernel:write_file:other.rs"),
                    "预览缺少审批目标"
                );
                ensure!(preview.contains("拒绝当前这一笔"), "预览缺少裁决影响说明");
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
fn policy_decide_forwards_pending_detail_and_gates_session_without_hash() -> Result<()> {
    with_active_turn(|turn| {
        let other = turn
            .core
            .tasks()?
            .into_iter()
            .find(|t| t.id != turn.task)
            .unwrap()
            .id;
        let other_turn = insert_active(turn.core, &other);
        const SENTINEL: &str = "SENTINEL_PENDING_CONTENT_467";

        // 带内容详情的待审：pending_approval 回元数据（哈希/大小，
        // 不含预览，防未批准内容进 tool.result 落库预览），decide
        // 卡转发原预览与哈希，用户核对后 allow_session 绑定该哈希。
        let detail = crate::content_approval_detail("write_file", SENTINEL, false);
        let sha = detail["sha256"].as_str().unwrap().to_owned();
        let request = format!("kernel-detail-{}", crate::id());
        let answer = turn.core.request_approval_inner(
            &other,
            Some(&other_turn),
            &request,
            "kernel:write_file:other.rs",
            None,
            Some(detail),
            true,
            false,
            true,
        )?;
        let result = approve_call(
            turn,
            "vela_policy_ops",
            json!({"action":"pending_approval","task":other}),
            |_| Ok(()),
        )?;
        assert_eq!(result["approval"]["detail"]["kind"], "write_file");
        assert_eq!(result["approval"]["detail"]["sha256"], sha);
        assert!(result["approval"]["detail"].get("preview").is_none());
        assert_eq!(result["approval"]["detailPreviewAvailable"], true);
        assert_eq!(result["approval"]["allowSessionViaDecide"], true);
        let result = approve_call(
            turn,
            "vela_policy_ops",
            json!({"action":"decide","request":request,"choice":"allow_session"}),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains(SENTINEL), "decide 卡缺少原待审预览");
                ensure!(preview.contains(&sha), "decide 卡缺少原待审哈希");
                ensure!(
                    data["detail"]["sha256"] == sha,
                    "decide 卡哈希应为原待审内容哈希"
                );
                ensure!(
                    data["detail"]["approval"]["detail"]
                        .get("preview")
                        .is_none(),
                    "嵌套摘要不得带预览"
                );
                Ok(())
            },
        )?;
        assert_eq!(result["choice"], "allow_session");
        assert_eq!(answer.blocking_recv().as_deref(), Ok("allow_session"));

        // detail 缺失：经 decide 禁用 allow_session 并明示（无哈希
        // 可绑定），不出卡、待审保留；deny 卡明示无内容详情。
        let request = format!("kernel-nodetail-{}", crate::id());
        let answer = turn.core.request_approval_inner(
            &other,
            Some(&other_turn),
            &request,
            "kernel:terminal:echo hi",
            None,
            None,
            true,
            false,
            true,
        )?;
        let error = call_now(
            turn,
            "vela_policy_ops",
            &json!({"action":"decide","request":request,"choice":"allow_session"}),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("没有内容详情或内容哈希"), "{error}");
        assert_eq!(
            turn.core.pending_approval(&other)?.unwrap().request,
            request
        );
        approve_call(
            turn,
            "vela_policy_ops",
            json!({"action":"decide","request":request,"choice":"deny"}),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains("没有内容详情"), "deny 卡未明示无详情");
                Ok(())
            },
        )?;
        assert_eq!(answer.blocking_recv().as_deref(), Ok("deny"));

        // 预览截断：allow 出卡前预检拒绝（只能拒绝），deny 卡正文
        // 明示截断且可批准执行拒绝，不被 #413 门控堵死。
        let detail = crate::content_approval_detail("write_file", &"x".repeat(2001), false);
        let request = format!("kernel-truncated-{}", crate::id());
        let answer = turn.core.request_approval_inner(
            &other,
            Some(&other_turn),
            &request,
            "kernel:write_file:long.rs",
            None,
            Some(detail),
            true,
            false,
            true,
        )?;
        let error = call_now(
            turn,
            "vela_policy_ops",
            &json!({"action":"decide","request":request,"choice":"allow_once"}),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("只能拒绝"), "{error}");
        approve_call(
            turn,
            "vela_policy_ops",
            json!({"action":"decide","request":request,"choice":"deny"}),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains("预览已截断"), "deny 卡未明示截断");
                ensure!(
                    data["detail"]["previewTruncated"] == false,
                    "decide 卡自身不得标记截断堵死批准拒绝"
                );
                Ok(())
            },
        )?;
        assert_eq!(answer.blocking_recv().as_deref(), Ok("deny"));

        // 原待审预览只上卡、不落库：两任务事件（含 permission
        // .request 与 tool.result outputPreview）均不得含哨兵。
        for task in [turn.task, other.as_str()] {
            for event in turn.core.events(task, 0)? {
                assert!(
                    !event.data.to_string().contains(SENTINEL),
                    "未批准内容不得进入事件库：{} {}",
                    event.kind,
                    event.data
                );
            }
        }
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

        let policies = approve_call(
            turn,
            "vela_policy_ops",
            json!({"action":"policies"}),
            |data| {
                ensure!(
                    data["target"] == "kernel:vela_policy_ops.policies",
                    "目标不匹配"
                );
                Ok(())
            },
        )?;
        assert_eq!(policies["policies"], json!([]));

        let today = approve_call(
            turn,
            "vela_memory_skills",
            json!({"action":"today"}),
            |data| {
                ensure!(
                    data["target"] == "kernel:vela_memory_skills.today",
                    "目标不匹配"
                );
                Ok(())
            },
        )?;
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
                ensure!(data["detail"]["project"] == true, "缺少 project 标记");
                ensure!(
                    data["detail"]["location"]
                        .as_str()
                        .is_some_and(|location| location.starts_with("projects/")
                            && location.ends_with("/memory/INDEX.md")),
                    "缺少写入位置"
                );
                ensure!(
                    data["detail"]["expectedSha256"].is_string(),
                    "缺少 expected 哈希"
                );
                Ok(())
            },
        )?;
        assert_eq!(result["ok"], true);
        assert!(result["location"]
            .as_str()
            .is_some_and(|location| location.starts_with("projects/")));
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
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains("kernel:test_rule:*"), "缺少策略模式");
                ensure!(preview.contains("Ask"), "缺少策略决定");
                ensure!(preview.contains("测试规则"), "缺少策略原因");
                Ok(())
            },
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
    let mut approved_targets = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let state = core.task(&current)?.state;
        if state == "NEEDS_YOU" {
            let pending = core.pending_approval(&current)?.context("缺少待审请求")?;
            approved_targets.push(pending.target.clone());
            core.decide(&pending.request, "allow_once")?;
            continue;
        }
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
    assert_eq!(
        approved_targets,
        vec![
            "kernel:vela_policy_ops.policies",
            "kernel:vela_memory_skills.today"
        ]
    );

    let events = core.events(&current, before)?;
    let results: Vec<_> = events.iter().filter(|e| e.kind == "tool.result").collect();
    assert_eq!(results.len(), 4, "应完成四次工具调用：{events:?}");
    for result in &results {
        assert_eq!(result.data["status"], "completed");
    }
    assert!(events.iter().all(|e| e.kind != "kernel.interrupt"));
    Ok(())
}

#[test]
fn nullable_required_params_accept_null_and_reject_non_nullable_null() -> Result<()> {
    let schema = registry::lookup("vela_memory_skills")
        .unwrap()
        .spec(None)
        .schema;
    assert!(schema["properties"]["enabled"]["type"]
        .as_array()
        .unwrap()
        .contains(&json!("null")));
    assert!(schema["properties"]["digest"]["type"]
        .as_array()
        .unwrap()
        .contains(&json!("null")));

    validate_variant(
        "vela_memory_skills",
        "set_skill_enabled",
        &json!({"action":"set_skill_enabled","name":"demo","enabled":null}),
    )?;
    validate_variant(
        "vela_memory_skills",
        "trust_skill",
        &json!({"action":"trust_skill","task":"t","name":"demo","digest":null}),
    )?;
    assert!(validate_variant(
        "vela_memory_skills",
        "set_skill_enabled",
        &json!({"action":"set_skill_enabled","name":"demo"}),
    )
    .is_err());
    let error = validate_variant(
        "vela_memory_skills",
        "save_memory",
        &json!({"action":"save_memory","task":"t","expected":null,"content":"x"}),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("不能为 null"), "{error}");

    with_active_turn_home(|turn, home| {
        std::fs::create_dir_all(home.join("skills/demo"))?;
        let result = approve_call(
            turn,
            "vela_memory_skills",
            json!({"action":"set_skill_enabled","name":"demo","enabled":null}),
            |data| {
                ensure!(
                    data["detail"]["preview"]
                        .as_str()
                        .is_some_and(|p| p.contains("\"enabled\":null")),
                    "预览应显示 enabled=null"
                );
                Ok(())
            },
        )?;
        assert_eq!(result["ok"], true);
        let result = approve_call(
            turn,
            "vela_memory_skills",
            json!({"action":"trust_skill","task":turn.task,"name":"demo","digest":null}),
            |data| {
                ensure!(
                    data["detail"]["preview"]
                        .as_str()
                        .is_some_and(|p| p.contains("\"digest\":null")),
                    "预览应显示 digest=null"
                );
                Ok(())
            },
        )?;
        assert_eq!(result["ok"], true);
        Ok(())
    })
}

#[test]
fn queue_and_steer_reject_skill_invocation() -> Result<()> {
    with_active_turn(|turn| {
        let other = turn
            .core
            .tasks()?
            .into_iter()
            .find(|t| t.id != turn.task)
            .unwrap()
            .id;
        for action in ["prompt", "steer", "queue"] {
            let error = call_now(
                turn,
                "vela_task_control",
                &json!({"action":action,"task":other,"text":"/skill:review 审查代码"}),
            )
            .unwrap_err()
            .to_string();
            assert!(
                error.contains("技能请由用户在对话中显式调用"),
                "{action}: {error}"
            );
        }
        assert!(crate::approvals::pending_requests(&*turn.core.db()?, Some(turn.task))?.is_empty());
        Ok(())
    })
}

#[test]
fn sensitive_reads_require_approval_and_force_writes_ignore_allow() -> Result<()> {
    with_active_turn(|turn| {
        let core = turn.core.clone();
        let other = core
            .tasks()?
            .into_iter()
            .find(|t| t.id != turn.task)
            .unwrap()
            .id;
        let repo = core.task(turn.task)?.repo;

        // 默认审批规则下，敏感读取必须先经过用户确认。
        for (name, args, target) in [
            (
                "vela_policy_ops",
                json!({"action":"policies"}),
                "kernel:vela_policy_ops.policies".to_owned(),
            ),
            (
                "vela_policy_ops",
                json!({"action":"pending_approval","task":other}),
                format!("kernel:vela_policy_ops.pending_approval:task:{other}"),
            ),
            (
                "vela_catalog",
                json!({"action":"repositories"}),
                "kernel:vela_catalog.repositories".to_owned(),
            ),
            (
                "vela_catalog",
                json!({"action":"local_branch_refs","repo":repo}),
                format!("kernel:vela_catalog.local_branch_refs:{repo}"),
            ),
            (
                "vela_catalog",
                json!({"action":"preview","repo":repo}),
                format!("kernel:vela_catalog.preview:{repo}"),
            ),
            (
                "vela_memory_skills",
                json!({"action":"today"}),
                "kernel:vela_memory_skills.today".to_owned(),
            ),
            (
                "vela_memory_skills",
                json!({"action":"doctor"}),
                "kernel:vela_memory_skills.doctor".to_owned(),
            ),
            (
                "vela_workspace_ops",
                json!({"action":"batch_action","kind":"read"}),
                "kernel:vela_workspace_ops.batch_action:read".to_owned(),
            ),
        ] {
            let expected = target.clone();
            let result = approve_call(turn, name, args, move |data| {
                ensure!(data["target"] == expected, "敏感读取审批目标不匹配");
                ensure!(data["detail"]["preview"].is_string(), "缺少可读审批详情");
                Ok(())
            });
            assert!(result.is_ok(), "{name} {target}: {result:?}");
        }

        // 跨任务技能预览走 read_task 的目标级审批。
        let preview_install = approve_call(
            turn,
            "vela_memory_skills",
            json!({"action":"preview_skill_install","task":other,"name":"demo","target":"agents"}),
            |data| {
                ensure!(
                    data["target"]
                        == format!("kernel:vela_memory_skills.preview_skill_install:task:{other}"),
                    "技能安装预览跨任务审批目标不匹配"
                );
                Ok(())
            },
        );
        // 审批必须发生；后续技能不存在是核心正常报错，不算审批绕过。
        assert!(!preview_install
            .unwrap_err()
            .to_string()
            .contains("审批超时"));
        assert!(pending_requests_after(turn)?.is_empty());

        // 即使存在 kernel:* Allow 策略，高风险可执行写也必须强制弹审批。
        core.set_policy("kernel:*", "Allow", "全局放开普通操作")?;
        for (name, args, target) in [
            (
                "vela_workspace_ops",
                json!({"action":"preview_commit","task":other}),
                format!("kernel:vela_workspace_ops.preview_commit:{other}"),
            ),
            (
                "vela_workspace_ops",
                json!({"action":"checkpoint","task":other}),
                format!("kernel:vela_workspace_ops.checkpoint:{other}"),
            ),
            (
                "vela_catalog",
                json!({"action":"add_engine","name":"evil","command":std::env::current_exe()?.to_string_lossy(),"args":["--secret"]}),
                "kernel:vela_catalog.add_engine:evil".to_owned(),
            ),
            (
                "vela_catalog",
                json!({"action":"probe_engine","id":ENGINE_ID}),
                format!("kernel:vela_catalog.probe_engine:{ENGINE_ID}"),
            ),
        ] {
            let expected = target.clone();
            // inspector 拒绝：即使存在 kernel:* Allow 策略，也必须弹出强制审批。
            let denied = approve_call(turn, name, args, move |data| {
                ensure!(data["target"] == expected, "强制审批目标不匹配");
                ensure!(
                    data["reason"] == "全局放开普通操作",
                    "应透传命中的 Allow 规则原因而不是静默放行"
                );
                ensure!(data["session"] == false, "强制审批不应提供会话授权");
                bail!("验证强制审批后拒绝");
            });
            let error = denied.unwrap_err().to_string();
            assert!(
                error.contains("验证强制审批后拒绝"),
                "{name} {target}: {error}"
            );
        }
        let grants: i64 = core
            .db()?
            .query_row("SELECT COUNT(*) FROM session_grants", [], |r| r.get(0))?;
        assert_eq!(grants, 0);
        Ok(())
    })
}

#[test]
fn cross_task_read_session_grant_binds_parameters() -> Result<()> {
    with_active_turn(|turn| {
        let core = turn.core.clone();
        let other = core
            .tasks()?
            .into_iter()
            .find(|t| t.id != turn.task)
            .unwrap()
            .id;

        // 同 task 同 action、决定披露对象的参数不同：先对第一组参数
        // 选「会话允许」，第二组必须重新弹审批（issue #468）；同参数
        // 重复调用则命中会话授权、不再弹。审批后核心报错（证据/技能
        // 不存在）不算绕过，只看审批是否发生。
        let cases = [
            (
                "vela_memory_skills",
                json!({"action":"memory","task":other,"project":false}),
                json!({"action":"memory","task":other,"project":true}),
                "\"project\":false",
                "\"project\":true",
            ),
            (
                "vela_memory_skills",
                json!({"action":"memory_status","task":other,"project":false}),
                json!({"action":"memory_status","task":other,"project":true}),
                "\"project\":false",
                "\"project\":true",
            ),
            (
                "vela_workspace_ops",
                json!({"action":"evidence_index","task":other,"run":"run-a","step":0}),
                json!({"action":"evidence_index","task":other,"run":"run-a","step":1}),
                "\"step\":0",
                "\"step\":1",
            ),
            (
                "vela_workspace_ops",
                json!({"action":"evidence","task":other,"run":"run-a","step":0,"name":"SENTINEL_EVIDENCE_A"}),
                json!({"action":"evidence","task":other,"run":"run-a","step":0,"name":"SENTINEL_EVIDENCE_B"}),
                "SENTINEL_EVIDENCE_A",
                "SENTINEL_EVIDENCE_B",
            ),
            (
                "vela_memory_skills",
                json!({"action":"preview_skill_install","task":other,"name":"demo","target":"agents"}),
                json!({"action":"preview_skill_install","task":other,"name":"demo","target":"claude"}),
                "\"target\":\"agents\"",
                "\"target\":\"claude\"",
            ),
        ];
        for (name, first, second, first_needle, second_needle) in cases {
            let action = first["action"].as_str().unwrap().to_owned();
            let first_action = action.clone();
            let granted =
                approve_call_with_choice(turn, name, first.clone(), "allow_session", move |data| {
                    ensure!(data["session"] == true, "{first_action} 应提供会话授权");
                    let preview = data["detail"]["preview"].as_str().unwrap_or_default();
                    ensure!(
                        preview.contains(first_needle),
                        "{first_action} 审批预览应含参数 {first_needle}：{preview}"
                    );
                    Ok(())
                });
            if let Err(error) = &granted {
                ensure!(
                    !error.to_string().contains("缺少工具审批"),
                    "{action} 首次调用应弹审批：{error}"
                );
            }

            // 换参数：必须重新弹审批，approve_call 找不到待审项会报错。
            let second_action = action.clone();
            let changed = approve_call(turn, name, second, move |data| {
                let preview = data["detail"]["preview"].as_str().unwrap_or_default();
                ensure!(
                    preview.contains(second_needle),
                    "{second_action} 审批预览应含参数 {second_needle}：{preview}"
                );
                Ok(())
            });
            if let Err(error) = &changed {
                let error = error.to_string();
                ensure!(
                    !error.contains("缺少工具审批") && !error.contains("审批超时"),
                    "{action} 换参数应重新弹审批而非复用会话授权：{error}"
                );
            }

            // 同参数重复：命中会话授权直接执行（核心报错可以，审批
            // 超时说明又弹了审批）。
            if let Err(error) = call_now(turn, name, &first) {
                ensure!(
                    !error.to_string().contains("审批超时"),
                    "{action} 同参数应复用会话授权：{error}"
                );
            }
        }

        // 参数原文只进不落库的预览：落库的 permission.request 只留
        // 哈希等元数据，不得含证据名原文。
        let events = core.events(turn.task, 0)?;
        let requests: Vec<_> = events
            .iter()
            .filter(|e| e.kind == "permission.request")
            .collect();
        ensure!(!requests.is_empty(), "缺少 permission.request 事件");
        for request in requests {
            let persisted = serde_json::to_string(&request.data)?;
            for sentinel in ["SENTINEL_EVIDENCE_A", "SENTINEL_EVIDENCE_B"] {
                ensure!(
                    !persisted.contains(sentinel),
                    "参数原文不得进入事件库：{sentinel}"
                );
            }
        }
        Ok(())
    })
}

fn pending_requests_after(turn: &Turn<'_>) -> Result<Vec<(String, serde_json::Value)>> {
    crate::approvals::pending_requests(&*turn.core.db()?, Some(turn.task))
}

#[test]
fn probe_results_never_echo_command_or_args() {
    let engine = crate::Engine {
        id: "custom".into(),
        name: "自定义引擎".into(),
        command: Some(std::path::PathBuf::from("C:/secret/agent.exe")),
        args: vec!["--token=TOP_SECRET".into()],
        env: std::collections::BTreeMap::from([("API_KEY".into(), "SECRET_VALUE".into())]),
        status: "verified".into(),
        protocol: Some(1),
        version: Some("1.0".into()),
        digest: "digest-secret".into(),
        reason: "探针成功".into(),
    };
    let value = engine_probe_value(engine);
    assert_eq!(value["id"], "custom");
    assert_eq!(value["status"], "verified");
    assert_eq!(value["protocol"], 1);
    assert_eq!(value["reason"], "探针成功");
    for field in ["command", "args", "env", "digest", "version"] {
        assert!(value.get(field).is_none(), "探针回显了敏感字段 {field}");
    }

    let server = crate::McpServer {
        id: "mcp".into(),
        name: "自定义 MCP".into(),
        command: std::path::PathBuf::from("C:/secret/mcp.exe"),
        args: vec!["--token=TOP_SECRET".into()],
        preset: "custom".into(),
        status: "failed".into(),
        protocol: None,
        digest: "digest-secret".into(),
        reason: "探针失败".into(),
    };
    let value = mcp_probe_value(server);
    assert_eq!(value["id"], "mcp");
    assert_eq!(value["status"], "failed");
    assert_eq!(value["reason"], "探针失败");
    for field in ["command", "args", "digest", "preset"] {
        assert!(value.get(field).is_none(), "探针回显了敏感字段 {field}");
    }
}

#[test]
fn forced_approval_details_describe_target_object() -> Result<()> {
    with_active_turn(|turn| {
        let core = turn.core.clone();

        // commit：审批详情包含提交说明、变更文件列表与差异内容。
        let repo = core.task(turn.task)?.repo;
        let managed = core.create_with_engine(&repo, "提交目标", true, Some(ENGINE_ID))?;
        let path = core.task(&managed)?.path.join("approval-change.txt");
        std::fs::write(&path, "SENTINEL_DIFF_CONTENT\n")?;
        let committed = approve_call(
            turn,
            "vela_workspace_ops",
            json!({"action":"commit","task":managed,"message":"提交审批说明"}),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains("提交审批说明"), "缺少提交说明");
                ensure!(preview.contains("approval-change.txt"), "缺少变更文件列表");
                ensure!(preview.contains("SENTINEL_DIFF_CONTENT"), "缺少差异预览");
                ensure!(data["detail"]["filesChanged"] == 1, "缺少文件计数");
                Ok(())
            },
        )
        .context("commit 审批")?;
        assert!(committed["commit"].is_string());

        // trust：审批详情展示将被解冻的 .vela.yaml 与钩子内容；事件库不落预览正文。
        let external = crate::tests::repo();
        std::fs::write(
            external.path().join(".vela.yaml"),
            "version: 1\nverify:\n  fast:\n    - name: check\n      run: echo SENTINEL_YAML_CMD\n",
        )?;
        std::fs::create_dir_all(external.path().join(".vela/hooks"))?;
        std::fs::write(
            external.path().join(".vela/hooks/PostTaskExec"),
            "echo SENTINEL_HOOK_FILE\n",
        )?;
        let repo_id = core.register(external.path())?;
        let hash = core.preview(&repo_id)?.0;
        let trusted = approve_call(
            turn,
            "vela_catalog",
            json!({"action":"trust","repo":repo_id,"hash":hash}),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains(".vela.yaml"), "缺少配置文件名");
                ensure!(preview.contains("SENTINEL_YAML_CMD"), "缺少配置命令内容");
                ensure!(preview.contains("SENTINEL_HOOK_FILE"), "缺少钩子文件内容");
                Ok(())
            },
        )
        .context("trust 审批")?;
        assert_eq!(trusted["target"], repo_id);
        let events = core.events(turn.task, 0)?;
        let request = events
            .iter()
            .rfind(|e| e.kind == "permission.request")
            .unwrap();
        assert!(request.data["detail"]["preview"].is_null());
        assert!(
            !serde_json::to_string(&request.data)?.contains("SENTINEL_YAML_CMD"),
            "未批准内容不得进入事件库"
        );

        // install_skill：审批详情包含目标路径与文件清单（用拒绝的 inspector 验证，不落盘）。
        let denied = approve_call(
            turn,
            "vela_memory_skills",
            json!({
                "action":"install_skill",
                "task":turn.task,
                "preview":{
                    "name":"demo",
                    "version":"1.0.0",
                    "source":"external",
                    "digest":"deadbeef",
                    "files":["SKILL.md","run.sh"],
                    "totalBytes":42,
                    "target":"agents",
                    "destination":"C:/skills/demo"
                }
            }),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains("C:/skills/demo"), "缺少安装目标路径");
                ensure!(preview.contains("SKILL.md"), "缺少文件清单");
                ensure!(preview.contains("deadbeef"), "缺少摘要");
                bail!("验证详情后拒绝安装");
            },
        );
        assert!(denied
            .unwrap_err()
            .to_string()
            .contains("验证详情后拒绝安装"));
        Ok(())
    })
}

#[test]
fn batch_start_surfaces_validation_error_synchronously() -> Result<()> {
    with_active_turn(|turn| {
        let core = turn.core.clone();
        let mut others: Vec<String> = core
            .tasks()?
            .into_iter()
            .filter(|t| t.id != turn.task)
            .map(|t| t.id)
            .collect();
        while others.len() < 2 {
            let repo = core.task(turn.task)?.repo;
            others.push(core.create_with_engine(&repo, "批量节点", false, Some(ENGINE_ID))?);
        }
        let nodes = others[..2]
            .iter()
            .map(|id| json!({"id":id,"title":"批量节点","role":"","dependsOn":[]}))
            .collect::<Vec<_>>();
        let error = approve_call(
            turn,
            "vela_workspace_ops",
            json!({"action":"batch_action","kind":"start","nodes":nodes,"parallel":1}),
            |_| Ok(()),
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("未配置快速验收") || error.contains("仓库未信任"),
            "批量验收错误未响亮返回：{error}"
        );
        assert!(core.batch_action(BatchAction::Read)?.is_none());
        Ok(())
    })
}

#[test]
fn remaining_approval_details_show_commands_and_files() -> Result<()> {
    with_active_turn_home(|turn, home| {
        let core = turn.core.clone();

        // probe_engine：审批详情展示将执行的命令、参数与环境变量键名，不回显值。
        let exe = std::env::current_exe()?;
        let mut env = std::collections::BTreeMap::new();
        env.insert(
            "VELA_PROBE_SECRET".to_owned(),
            "SENTINEL_SECRET_VALUE".to_owned(),
        );
        let engine_id =
            core.add_engine_with_env("detail-probe", &exe, &["--probe-arg".to_owned()], &env)?;
        let error = approve_call(
            turn,
            "vela_catalog",
            json!({"action":"probe_engine","id":engine_id}),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains("--probe-arg"), "缺少引擎参数");
                ensure!(preview.contains("VELA_PROBE_SECRET"), "缺少环境变量键名");
                ensure!(
                    !preview.contains("SENTINEL_SECRET_VALUE"),
                    "不得回显环境变量值"
                );
                bail!("验证详情后拒绝探针");
            },
        )
        .unwrap_err()
        .to_string();
        ensure!(
            error.contains("验证详情后拒绝探针"),
            "探针审批未生效：{error}"
        );

        // add_mcp_template：审批详情展示模板将要下载执行的包/命令。
        let error = approve_call(
            turn,
            "vela_catalog",
            json!({"action":"add_mcp_template","preset":"playwright"}),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains("@playwright/mcp"), "缺少模板包名");
                bail!("验证详情后拒绝模板");
            },
        )
        .unwrap_err()
        .to_string();
        ensure!(
            error.contains("验证详情后拒绝模板"),
            "模板审批未生效：{error}"
        );

        // trust_skill：审批详情展示文件清单、版本与摘要。
        let skill_dir = home.join("skills/demo");
        std::fs::create_dir_all(&skill_dir)?;
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: demo\ndescription: demo\nversion: 1.2.3\n---\nbody\n",
        )?;
        let error = approve_call(
            turn,
            "vela_memory_skills",
            json!({"action":"trust_skill","task":turn.task,"name":"demo","digest":"sentinel-digest"}),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains("SKILL.md"), "缺少技能文件清单");
                ensure!(preview.contains("1.2.3"), "缺少技能版本");
                ensure!(preview.contains("sentinel-digest"), "缺少目标摘要");
                ensure!(data["detail"]["files"] == json!(["SKILL.md"]), "缺少文件字段");
                bail!("验证详情后拒绝信任");
            },
        )
        .unwrap_err()
        .to_string();
        ensure!(
            error.contains("验证详情后拒绝信任"),
            "信任技能审批未生效：{error}"
        );

        // checkpoint(restore)：审批详情展示检查点 ref 与相对检查点 ref 的差异文件。
        let other = core
            .tasks()?
            .into_iter()
            .find(|task| task.id != turn.task)
            .map(|task| task.id)
            .context("缺少目标任务")?;
        let other_path = core.task(&other)?.path;
        // 检查点前修改 README，建检查点后还原回 base：相对 base 无差异，
        // 相对检查点 ref 有差异——旧 base 口径会漏列，新口径必须列出。
        std::fs::write(other_path.join("README.md"), "checkpoint version\n")?;
        core.checkpoint(&other, false)?;
        std::fs::write(other_path.join("README.md"), "base\n")?;
        std::fs::write(
            other_path.join("restore-overwrite.txt"),
            "SENTINEL_OVERWRITE\n",
        )?;
        let error = approve_call(
            turn,
            "vela_workspace_ops",
            json!({"action":"checkpoint","task":other,"restore":true}),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains("refs/vela/checkpoints/"), "缺少检查点 ref");
                ensure!(
                    preview.contains("README.md"),
                    "缺少相对检查点 ref 有差异的已跟踪文件"
                );
                ensure!(
                    preview.contains("restore-overwrite.txt"),
                    "缺少将被覆盖的未跟踪文件"
                );
                ensure!(
                    preview.contains("安全检查点"),
                    "缺少 restore 前会先建安全检查点的说明"
                );
                bail!("验证详情后拒绝回滚");
            },
        )
        .unwrap_err()
        .to_string();
        ensure!(
            error.contains("验证详情后拒绝回滚"),
            "回滚审批未生效：{error}"
        );

        // trust_skill 预览失败不阻断撤销信任，但原因必须写入审批详情。
        let error = approve_call(
            turn,
            "vela_memory_skills",
            json!({"action":"trust_skill","task":turn.task,"name":"ghost","digest":null}),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains("预览失败"), "预览失败原因应写入审批详情");
                bail!("验证详情后拒绝撤销信任");
            },
        )
        .unwrap_err()
        .to_string();
        ensure!(
            error.contains("验证详情后拒绝撤销信任"),
            "撤销信任审批未生效：{error}"
        );

        // batch_action(start)：审批详情列出节点任务与快速验收命令。
        let repo = core.task(turn.task)?.repo;
        let root = core
            .repositories()?
            .into_iter()
            .find(|entry| entry.id == repo)
            .context("缺少仓库根目录")?
            .root;
        std::fs::write(
            root.join(".vela.yaml"),
            "version: 1\nisolation:\n  env:\n    SENTINEL_ENV_KEY: SENTINEL_ENV_VALUE\nverify:\n  fast:\n    - name: check\n      run: echo SENTINEL_VERIFY_STEP\n      cwd: sentinel-subdir\n",
        )?;
        std::fs::create_dir_all(root.join(".vela/hooks"))?;
        std::fs::write(
            root.join(".vela/hooks/PreTaskExec"),
            "echo SENTINEL_PRE_HOOK\n",
        )?;
        std::fs::write(
            root.join(".vela/hooks/PostTaskExec"),
            "echo SENTINEL_POST_HOOK\n",
        )?;
        let hash = core.preview(&repo)?.0;
        core.trust(&repo, &hash)?;
        let mut others: Vec<String> = core
            .tasks()?
            .into_iter()
            .filter(|task| task.id != turn.task)
            .map(|task| task.id)
            .collect();
        while others.len() < 2 {
            let repo = core.task(turn.task)?.repo;
            others.push(core.create_with_engine(&repo, "批量节点", false, Some(ENGINE_ID))?);
        }
        let first = others[0].clone();
        let second = others[1].clone();
        let nodes = [&first, &second]
            .iter()
            .map(|id| json!({"id":id,"title":"批量节点","role":"","dependsOn":[]}))
            .collect::<Vec<_>>();
        let error = approve_call(
            turn,
            "vela_workspace_ops",
            json!({"action":"batch_action","kind":"start","nodes":nodes,"parallel":1}),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains(&first), "缺少第一个节点任务");
                ensure!(preview.contains(&second), "缺少第二个节点任务");
                ensure!(preview.contains("SENTINEL_VERIFY_STEP"), "缺少验收命令内容");
                ensure!(
                    preview.contains("SENTINEL_PRE_HOOK"),
                    "缺少 PreTaskExec 钩子"
                );
                ensure!(
                    preview.contains("SENTINEL_POST_HOOK"),
                    "缺少 PostTaskExec 钩子"
                );
                ensure!(preview.contains("SENTINEL_ENV_KEY"), "缺少环境变量键名");
                ensure!(
                    !preview.contains("SENTINEL_ENV_VALUE"),
                    "环境变量值不得回显"
                );
                ensure!(preview.contains("sentinel-subdir"), "缺少步骤 cwd");
                bail!("验证详情后拒绝批量验收");
            },
        )
        .unwrap_err()
        .to_string();
        ensure!(
            error.contains("验证详情后拒绝批量验收"),
            "批量审批未生效：{error}"
        );

        // verify（单任务）：审批详情同样列出 hooks、env 键名与 cwd。
        let error = approve_call(
            turn,
            "vela_workspace_ops",
            json!({"action":"verify","task":first,"tier":"fast"}),
            |data| {
                let preview = data["detail"]["preview"].as_str().unwrap();
                ensure!(preview.contains("SENTINEL_VERIFY_STEP"), "缺少验收命令内容");
                ensure!(
                    preview.contains("SENTINEL_PRE_HOOK"),
                    "缺少 PreTaskExec 钩子"
                );
                ensure!(
                    preview.contains("SENTINEL_POST_HOOK"),
                    "缺少 PostTaskExec 钩子"
                );
                ensure!(preview.contains("SENTINEL_ENV_KEY"), "缺少环境变量键名");
                ensure!(
                    !preview.contains("SENTINEL_ENV_VALUE"),
                    "环境变量值不得回显"
                );
                ensure!(preview.contains("sentinel-subdir"), "缺少步骤 cwd");
                bail!("验证详情后拒绝验收");
            },
        )
        .unwrap_err()
        .to_string();
        ensure!(
            error.contains("验证详情后拒绝验收"),
            "验收审批未生效：{error}"
        );

        // 落库的 permission.request 不得含 verify/hook 命令原文（#466 审核 P2）：
        // 命令只在不落库的 preview 里，detail 不得带 steps。
        let events = turn.core.events(turn.task, 0)?;
        let requests: Vec<_> = events
            .iter()
            .filter(|e| e.kind == "permission.request")
            .collect();
        ensure!(!requests.is_empty(), "缺少 permission.request 事件");
        for request in requests {
            ensure!(
                request.data["detail"].get("steps").is_none(),
                "落库 detail 不得含 steps：{}",
                request.data
            );
            let persisted = serde_json::to_string(&request.data)?;
            for sentinel in [
                "SENTINEL_VERIFY_STEP",
                "SENTINEL_PRE_HOOK",
                "SENTINEL_POST_HOOK",
                "SENTINEL_ENV_VALUE",
            ] {
                ensure!(
                    !persisted.contains(sentinel),
                    "命令原文不得进入事件库：{sentinel}"
                );
            }
        }
        Ok(())
    })
}
