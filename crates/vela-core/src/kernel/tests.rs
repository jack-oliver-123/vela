use super::*;

fn with_turn(test: impl FnOnce(&Turn<'_>) -> Result<()>) -> Result<()> {
    let home = tempfile::tempdir()?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let id = core.register(repo.path())?;
    core.trust(&id, &core.preview(&id)?.0)?;
    let task = core.create_with_engine(&id, "对话", false, Some(ENGINE_ID))?;
    let cwd = core.task(&task)?.path;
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
        cwd: &cwd,
        control: None,
    })
}

fn one<'a>(events: &'a [crate::Event], kind: &str) -> &'a Value {
    let mut matching = events.iter().filter(|event| event.kind == kind);
    let event = matching
        .next()
        .unwrap_or_else(|| panic!("缺少 {kind}：{events:?}"));
    assert!(matching.next().is_none(), "重复 {kind}：{events:?}");
    &event.data
}

fn assert_pairs(events: &[crate::Event], turn: &str, statuses: &[&str]) {
    let calls = events.iter().filter(|event| event.kind == "tool.call");
    let results = events.iter().filter(|event| event.kind == "tool.result");
    assert_eq!(calls.clone().count(), statuses.len());
    assert_eq!(results.clone().count(), statuses.len());
    for (call, status) in calls.zip(statuses) {
        assert_eq!(call.data["turnId"], turn);
        let id = call.data["callId"].as_str().unwrap();
        let mut matching = results.clone().filter(|event| event.data["callId"] == id);
        let result = matching.next().unwrap();
        assert!(matching.next().is_none());
        assert!(result.seq > call.seq);
        assert_eq!(result.data["turnId"], turn);
        assert_eq!(result.data["status"], *status);
        assert!(result.data["durationMs"].is_u64());
    }
}

// Wait for the committed request, never for an arbitrary scheduling delay.
fn pending_call(
    turn: &Turn<'_>,
    name: &str,
    args: &Value,
    answer: impl FnOnce(&str, &Value) -> Result<()>,
) -> Result<Value> {
    let core = turn.core;
    let cursor = core
        .events(turn.task, 0)?
        .last()
        .map_or(0, |event| event.seq);
    thread::scope(|scope| {
        let worker = scope.spawn(|| turn.tool_with_timeout(name, args, Duration::from_secs(10)));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(event) = core
                .events(turn.task, cursor)?
                .iter()
                .find(|e| e.kind == "permission.request")
            {
                let data = &event.data;
                let request = data["reqId"].as_str().unwrap();
                assert_eq!(data["turnId"], turn.turn);
                assert_eq!(
                    request,
                    format!("kernel-{}", data["callId"].as_str().unwrap())
                );
                assert_eq!(core.task(turn.task)?.state, "NEEDS_YOU");
                assert!(core.workspace_lock.try_lock().is_ok());
                answer(request, data)?;
                return worker.join().unwrap();
            }
            assert!(
                !worker.is_finished() && Instant::now() < deadline,
                "缺少 {name} 审批"
            );
            thread::sleep(Duration::from_millis(5));
        }
    })
}

fn assert_settled(turn: &Turn<'_>) -> Result<()> {
    assert!(crate::approvals::pending_requests(&*turn.core.db()?, Some(turn.task))?.is_empty());
    assert!(turn
        .core
        .active()?
        .get(turn.task)
        .is_none_or(|entry| entry.pending.is_none()));
    Ok(())
}

#[derive(Debug, PartialEq)]
struct CreationState {
    tasks: Vec<String>,
    branches: Vec<String>,
    worktrees: String,
}

fn creation_state(turn: &Turn<'_>) -> Result<CreationState> {
    let mut tasks: Vec<_> = turn.core.tasks()?.into_iter().map(|task| task.id).collect();
    tasks.sort();
    Ok(CreationState {
        tasks,
        branches: turn
            .core
            .local_branch_refs(&turn.core.task(turn.task)?.repo)?,
        worktrees: crate::workspace::git(turn.cwd, &["worktree", "list", "--porcelain"])?,
    })
}

fn grants(core: &Core) -> Result<i64> {
    Ok(core
        .db()?
        .query_row("SELECT COUNT(*) FROM session_grants", [], |row| row.get(0))?)
}

#[test]
fn managed_tasks_have_optional_paths_and_no_automatic_prompt() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        for pattern in [
            "kernel:vela_create:*",
            "kernel:vela_task:task:*",
            "kernel:vela_tasks:*",
        ] {
            core.set_policy(pattern, "Allow", "受管任务测试")?;
        }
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
        let repo = core.task(turn.task)?.repo;
        // Emulate a stop winning the workspace lock after the tool was selected.
        core.stop(turn.task)?;
        let error = turn.create(&repo, ENGINE_ID, "已取消").unwrap_err();
        assert!(turn.write("late.txt", "已取消").is_err());
        assert!(!turn.cwd.join("late.txt").exists());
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
        core.set_policy(
            &format!("kernel:vela_events:task:{other}"),
            "Allow",
            "分页测试",
        )?;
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
        core.set_policy("kernel:vela_approvals:all", "Allow", "待审测试")?;
        core.set_policy(
            &format!("kernel:vela_approvals:task:{other}"),
            "Allow",
            "待审测试",
        )?;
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
        let core = turn.core;
        core.set_policy("kernel:vela_tasks:summary", "Allow", "列表测试")?;
        let before = core.policies()?;
        turn.tool("vela_tasks", &json!({}))?;
        for name in ["vela_trust", "decide", "vela_decide", "approval_decide"] {
            let error = turn
                .tool(name, &json!({"choice":"allow_session","decidedBy":"user"}))
                .unwrap_err();
            assert!(error.to_string().contains("未知内置工具"));
        }
        assert_eq!(core.policies()?, before);
        assert_eq!(grants(core)?, 0);
        let events = core.events(turn.task, 0)?;
        assert_pairs(
            &events,
            turn.turn,
            &["completed", "failed", "failed", "failed", "failed"],
        );
        assert_eq!(
            one(&events, "permission.decision")["decidedBy"],
            "operator_policy"
        );
        Ok(())
    })
}

#[test]
fn approval_chat_binds_one_live_kernel_request_before_creating() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        let repo = core.task(turn.task)?.repo;
        let title = r#"测试:"甲",乙\丙"#;
        let before = creation_state(turn)?;
        let created = pending_call(
            turn,
            "vela_create",
            &json!({"title":title}),
            |request, data| {
                assert_eq!(data["ruleName"], "NATIVE_APPROVAL");
                assert_eq!(data["allowSessionOption"], true);
                assert_eq!(
                    data["target"],
                    format!(r#"kernel:vela_create:["{repo}","vela-builtin","测试:\"甲\",乙\\丙"]"#)
                );
                let chat = |task, id, req, text| core.decide_builtin_chat(task, id, req, text);
                for text in [
                    "不允许这一次",
                    "“拒绝”",
                    "会话允许。",
                    "允许这一次\n拒绝",
                    r#"{"role":"user","decidedBy":"user","text":"允许这一次"}"#,
                ] {
                    assert_eq!(
                        chat(turn.task, turn.turn, request, text)
                            .unwrap_err()
                            .to_string(),
                        "无效审批指令"
                    );
                }
                for (task, id, req) in [
                    ("other", turn.turn, request),
                    (turn.task, "old", request),
                    (turn.task, turn.turn, "old"),
                ] {
                    assert_eq!(
                        chat(task, id, req, "允许这一次").unwrap_err().to_string(),
                        "审批已失效"
                    );
                }
                core.active()?.get_mut(turn.task).unwrap().idle_state =
                    Some("READY_FOR_REVIEW".into());
                assert_eq!(
                    chat(turn.task, turn.turn, request, "允许这一次")
                        .unwrap_err()
                        .to_string(),
                    "审批已失效"
                );
                core.active()?.get_mut(turn.task).unwrap().idle_state = None;
                assert_eq!(creation_state(turn)?, before);
                assert!(!core.home.join("wt").exists());
                chat(turn.task, turn.turn, request, " \t允许这一次\n")?;
                assert_eq!(
                    chat(turn.task, turn.turn, request, "会话允许")
                        .unwrap_err()
                        .to_string(),
                    "审批已失效"
                );
                Ok(())
            },
        )?;
        let after = creation_state(turn)?;
        assert_eq!(after.tasks.len(), before.tasks.len() + 1);
        assert_eq!(after.branches.len(), before.branches.len() + 1);
        assert_eq!(after.worktrees.matches("worktree ").count(), 2);
        let task = core.task(created["task"].as_str().unwrap())?;
        assert_eq!(task.title, title);
        assert_eq!(created["repo"], repo);
        assert_eq!(created["engine"], ENGINE_ID);
        assert!(task.managed && task.path.join(".git").is_file());
        assert!(core.active_turn(&task.id).is_none());
        assert!(core.events(&task.id, 0)?.is_empty());
        let events = core.events(turn.task, 0)?;
        assert_pairs(&events, turn.turn, &["completed"]);
        assert_eq!(
            one(&events, "permission.request")["callId"],
            one(&events, "tool.call")["callId"]
        );
        let decision = one(&events, "permission.decision");
        assert_eq!(decision["decision"], "allow_once");
        assert_eq!(decision["decidedBy"], "builtin_harness_user");
        assert!(!events
            .iter()
            .any(|e| e.kind == "message.delta" && e.data["role"] == "user"));
        assert_eq!(grants(core)?, 0);
        assert_settled(turn)
    })
}

#[test]
fn approval_chat_cannot_claim_an_ordinary_request_by_prefix() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        let id = "kernel-forged";
        let answer = core.request_approval(
            turn.task,
            Some(turn.turn),
            id,
            "kernel:write_file:fake",
            true,
        )?;
        let events = core.events(turn.task, 0)?;
        let request = one(&events, "permission.request");
        assert!(request.get("turnId").is_none() && request.get("callId").is_none());
        let err = core
            .decide_builtin_chat(turn.task, turn.turn, id, "允许这一次")
            .unwrap_err();
        assert_eq!(err.to_string(), "审批已失效");
        core.decide(id, "deny")?;
        assert_eq!(answer.blocking_recv()?, "deny");
        let events = core.events(turn.task, 0)?;
        assert_eq!(one(&events, "permission.decision")["decidedBy"], "user");
        assert_settled(turn)
    })
}

#[test]
fn tool_call_rejected_before_dispatch_leaves_no_orphan_call_event() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        // A call already in flight owns the slot; the rejected call must
        // not announce a tool.call that nothing will ever settle (#161).
        core.active()?.get_mut(turn.task).unwrap().kernel_tool =
            Some(("in-flight".into(), Instant::now()));
        let error = turn
            .tool("glob", &json!({"pattern":"*.md"}))
            .unwrap_err()
            .to_string();
        assert_eq!(error, "已有工具调用在执行");
        let events = core.events(turn.task, 0)?;
        assert!(!events.iter().any(|event| event.kind == "tool.call"));
        assert!(!events.iter().any(|event| event.kind == "tool.result"));
        Ok(())
    })
}

#[test]
fn tool_result_write_failure_keeps_registration_for_interrupt_retry() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        core.db()?.execute_batch(
            "CREATE TEMP TRIGGER reject_result BEFORE INSERT ON events
             WHEN NEW.kind = 'tool.result'
             BEGIN SELECT RAISE(ABORT, 'result failed'); END;",
        )?;
        let error = turn
            .tool("glob", &json!({"pattern":"*.md"}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("tool.result 写入失败"), "{error}");
        let events = core.events(turn.task, 0)?;
        let call_id = one(&events, "tool.call")["callId"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(!events.iter().any(|event| event.kind == "tool.result"));
        // The call stays registered, so the cancellation transaction can
        // still settle it once writes work again (#161).
        assert_eq!(
            core.active()?
                .get(turn.task)
                .and_then(|entry| entry.kernel_tool.as_ref().map(|(id, _)| id.clone())),
            Some(call_id)
        );
        core.db()?.execute_batch("DROP TRIGGER reject_result")?;
        core.stop(turn.task)?;
        let events = core.events(turn.task, 0)?;
        assert_pairs(&events, turn.turn, &["failed"]);
        assert_eq!(one(&events, "tool.result")["outputPreview"], "已停止");
        Ok(())
    })
}

#[test]
fn approval_failed_commit_keeps_the_same_request_and_rolls_back_grant() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        pending_call(turn, "vela_tasks", &json!({}), |id, _| {
            core.db()?.execute_batch(
                "CREATE TEMP TRIGGER reject_decision BEFORE INSERT ON events
                 WHEN NEW.kind = 'permission.decision'
                 BEGIN SELECT RAISE(ABORT, 'decision failed'); END;",
            )?;
            let error = core.decide(id, "allow_session").unwrap_err();
            assert!(error.to_string().contains("decision failed"));
            core.db()?.execute_batch("DROP TRIGGER reject_decision")?;
            assert_eq!(grants(core)?, 0);
            assert_eq!(core.task(turn.task)?.state, "NEEDS_YOU");
            core.decide(id, "allow_once")
        })?;
        let events = core.events(turn.task, 0)?;
        assert_eq!(
            one(&events, "permission.decision")["decision"],
            "allow_once"
        );
        assert!(!events
            .iter()
            .any(|event| event.kind == "session_grant.created"));
        assert_settled(turn)
    })
}

#[test]
fn approval_denial_timeout_and_stop_leave_no_creation_or_late_reply() -> Result<()> {
    for source in ["builtin_harness_user", "user", "timeout", "stop"] {
        with_turn(|turn| {
            let core = turn.core;
            let before = creation_state(turn)?;
            let args = json!({"title":"不得创建"});
            let result = if source == "timeout" {
                turn.tool_with_timeout("vela_create", &args, Duration::from_millis(5))
            } else {
                pending_call(turn, "vela_create", &args, |id, _| match source {
                    "stop" => core.stop(turn.task),
                    "user" => core.decide(id, "deny"),
                    _ => core.decide_builtin_chat(turn.task, turn.turn, id, " 拒绝 "),
                })
            };
            let error = result.unwrap_err().to_string();
            let events = core.events(turn.task, 0)?;
            assert_pairs(&events, turn.turn, &["failed"]);
            let request = one(&events, "permission.request")["reqId"]
                .as_str()
                .unwrap();
            let decision = one(&events, "permission.decision");
            assert_eq!(decision["reqId"], request);
            assert_eq!(decision["decision"], "deny");
            if source == "stop" {
                assert_eq!(core.task(turn.task)?.state, "READY_FOR_REVIEW");
                assert!(core.active_turn(turn.task).is_none());
                assert_eq!(one(&events, "kernel.interrupt")["kind"], "user_stop");
            } else {
                let reason = if source == "timeout" {
                    "审批超时"
                } else {
                    "用户拒绝"
                };
                assert_eq!(decision["decidedBy"], source);
                assert_eq!(decision["rule"], "NATIVE_APPROVAL");
                assert_eq!(decision["reason"], reason);
                assert_eq!(error, format!("审批拒绝：NATIVE_APPROVAL · {reason}"));
                assert_eq!(one(&events, "tool.result")["outputPreview"], error);
            }
            assert!(core.decide(request, "allow_once").is_err());
            assert!(core
                .decide_builtin_chat(turn.task, turn.turn, request, "会话允许")
                .is_err());
            assert_eq!(creation_state(turn)?, before);
            assert_eq!(grants(core)?, 0);
            assert_settled(turn)
        })?;
    }
    Ok(())
}

#[test]
fn approval_timeout_and_gui_race_commit_one_winner() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        let result = pending_call(
            turn,
            "write_file",
            &json!({"path":"race.txt","content":"ok"}),
            |id, _| {
                let barrier = std::sync::Barrier::new(2);
                thread::scope(|scope| {
                    let click = scope.spawn(|| {
                        barrier.wait();
                        core.decide(id, "allow_once")
                    });
                    barrier.wait();
                    core.decide_from(
                        id,
                        "deny",
                        crate::DecisionSource::Timeout {
                            task: turn.task,
                            turn: turn.turn,
                        },
                    )?;
                    let clicked = click.join().unwrap();
                    if let Err(error) = clicked {
                        assert_eq!(error.to_string(), "审批已失效");
                    }
                    Ok(())
                })
            },
        );
        let events = core.events(turn.task, 0)?;
        let decision = one(&events, "permission.decision");
        let file = turn.cwd.join("race.txt");
        match decision["decidedBy"].as_str().unwrap() {
            "user" => {
                result?;
                assert_eq!(fs::read_to_string(file)?, "ok");
                assert_pairs(&events, turn.turn, &["completed"]);
            }
            "timeout" => {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "审批拒绝：NATIVE_APPROVAL · 审批超时"
                );
                assert!(!file.exists());
                assert_pairs(&events, turn.turn, &["failed"]);
            }
            other => panic!("意外来源：{other}"),
        }
        assert_settled(turn)
    })
}

#[test]
fn approval_broken_channel_or_unrecorded_denial_fails_closed() -> Result<()> {
    with_turn(|turn| {
        for (send, expected) in [(false, "审批已中断"), (true, "审批裁决记录缺失")] {
            let error = pending_call(
                turn,
                "vela_create",
                &json!({"title":"不可创建"}),
                |_, _| {
                    let pending = turn
                        .core
                        .active()?
                        .get_mut(turn.task)
                        .unwrap()
                        .pending
                        .take()
                        .unwrap();
                    if send {
                        pending.reply.send("deny".into()).unwrap();
                    }
                    Ok(())
                },
            )
            .unwrap_err();
            assert_eq!(error.to_string(), expected);
        }
        assert_pairs(
            &turn.core.events(turn.task, 0)?,
            turn.turn,
            &["failed", "failed"],
        );
        assert_eq!(turn.core.tasks()?.len(), 1);
        assert!(!turn.core.home.join("wt").exists());
        Ok(())
    })
}

#[test]
fn approval_session_is_exact_and_policy_wins_even_after_grant() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        let repo = core.task(turn.task)?.repo;
        let args = json!({"title":"相同"});
        let pattern = "kernel:vela_create:*";
        let prefix = || -> Result<Vec<u8>> {
            let tools = tools_for(core, &core.repo(&repo)?)?;
            Ok(serde_json::to_vec(&context_prefix(turn.cwd, &tools)?)?)
        };
        let original = prefix()?;
        let policies = core.policies()?;
        pending_call(turn, "vela_create", &args, |id, _| {
            core.decide_builtin_chat(turn.task, turn.turn, id, "会话允许")
        })?;
        assert_eq!(core.policies()?, policies);
        assert_eq!(grants(core)?, 1);
        let cursor = core.events(turn.task, 0)?.last().unwrap().seq;
        turn.tool_with_timeout(
            "vela_create",
            &json!({"repo":repo,"engine":ENGINE_ID,"title":"相同"}),
            Duration::ZERO,
        )?;
        let events = core.events(turn.task, cursor)?;
        assert_eq!(
            one(&events, "permission.decision")["decidedBy"],
            "session_grant"
        );
        assert!(!events.iter().any(|e| e.kind == "permission.request"));
        for changed in [
            json!({"title":"不同"}),
            json!({"title":"相同","engine":"other"}),
            json!({"title":"相同","repo":"other"}),
        ] {
            let error = turn
                .tool_with_timeout("vela_create", &changed, Duration::ZERO)
                .unwrap_err();
            assert_eq!(error.to_string(), "审批拒绝：NATIVE_APPROVAL · 审批超时");
        }
        let other = fixture_task(core, &repo, "另一个会话")?;
        core.active()?.insert(
            other.clone(),
            crate::Active {
                turn: "second".into(),
                ..Default::default()
            },
        );
        let second = Turn {
            core,
            cwd: turn.cwd,
            turn: "second",
            task: &other,
            control: None,
        };
        let error = second
            .tool_with_timeout("vela_create", &args, Duration::ZERO)
            .unwrap_err();
        assert_eq!(error.to_string(), "审批拒绝：NATIVE_APPROVAL · 审批超时");
        assert_settled(&second)?;

        let before = creation_state(turn)?;
        let ask = core.set_policy(pattern, "Ask", "每次确认")?;
        core.set_policy(pattern, "Allow", "低优先级")?;
        let policies = core.policies()?;
        let error = pending_call(turn, "vela_create", &args, |id, request| {
            assert_eq!(request["ruleName"], ask);
            assert_eq!(request["reason"], "每次确认");
            assert_eq!(request["allowSessionOption"], false);
            let err = core
                .decide_builtin_chat(turn.task, turn.turn, id, "会话允许")
                .unwrap_err();
            assert_eq!(err.to_string(), "此操作不允许会话授权");
            core.decide(id, "deny")
        })
        .unwrap_err();
        assert_eq!(error.to_string(), format!("审批拒绝：{ask} · 用户拒绝"));
        assert_eq!(core.policies()?, policies);
        let deny = core.set_policy(pattern, "Deny", "禁止建任务")?;
        let policies = core.policies()?;
        let cursor = core.events(turn.task, 0)?.last().unwrap().seq;
        let error = turn
            .tool_with_timeout("vela_create", &args, Duration::ZERO)
            .unwrap_err();
        assert_eq!(error.to_string(), format!("审批拒绝：{deny} · 禁止建任务"));
        let events = core.events(turn.task, cursor)?;
        assert!(!events.iter().any(|e| e.kind == "permission.request"));
        let decision = one(&events, "permission.decision");
        assert_eq!(decision["decidedBy"], "operator_policy");
        assert_eq!(decision["rule"], deny);
        assert_eq!(decision["reason"], "禁止建任务");
        assert_eq!(core.policies()?, policies);
        assert_eq!(grants(core)?, 1);
        assert_eq!(creation_state(turn)?, before);
        assert_eq!(prefix()?, original);
        assert_settled(turn)
    })
}

#[test]
fn approval_new_deny_overrides_pending_allow_before_commit() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        let before = creation_state(turn)?;
        let mut deny = String::new();
        let mut policies = Vec::new();
        let error = pending_call(
            turn,
            "vela_create",
            &json!({"title":"不可创建"}),
            |request, _| {
                deny = core.set_policy("kernel:vela_create:*", "Deny", "禁止建任务")?;
                policies = core.policies()?;
                core.decide(request, "allow_session")
            },
        )
        .unwrap_err();
        assert_eq!(error.to_string(), format!("审批拒绝：{deny} · 禁止建任务"));
        let events = core.events(turn.task, 0)?;
        assert_pairs(&events, turn.turn, &["failed"]);
        assert_eq!(
            one(&events, "tool.result")["outputPreview"],
            error.to_string()
        );
        let decision = one(&events, "permission.decision");
        assert_eq!(decision["decision"], "deny");
        assert_eq!(decision["rule"], deny);
        assert_eq!(decision["reason"], "禁止建任务");
        assert_eq!(decision["decidedBy"], "operator_policy");
        assert_eq!(core.policies()?, policies);
        assert_eq!(grants(core)?, 0);
        assert_eq!(creation_state(turn)?, before);
        assert_settled(turn)
    })
}

#[test]
fn approval_policy_denial_returns_to_model_without_blocking_gui_creation() -> Result<()> {
    let _model = fixture_model_env();
    let repo = crate::tests::repo();
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let deny = core.set_policy("kernel:vela_create:*", "Deny", "禁止建任务")?;
    let task = fixture_task(&core, &repo_id, "拒绝")?;
    core.prompt(&task, "批量创建十个")?;
    wait_task(&core, &task);
    let events = core.events(&task, 0)?;
    let call = one(&events, "tool.call");
    assert_pairs(&events, call["turnId"].as_str().unwrap(), &["failed"]);
    let message = format!("审批拒绝：{deny} · 禁止建任务");
    assert_eq!(one(&events, "tool.result")["outputPreview"], message);
    assert_eq!(
        one(&events, "tool.result")["denial"],
        json!({"rule":deny,"reason":"禁止建任务"})
    );
    assert!(!events.iter().any(|event| event.kind == "kernel.interrupt"));
    assert!(events
        .iter()
        .any(|event| event.data["role"] == "agent"
            && event.data["chunk"] == "改用其他方式：禁止建任务"));
    assert_eq!(
        one(&events, "permission.decision")["decidedBy"],
        "operator_policy"
    );
    assert!(!events
        .iter()
        .any(|event| event.kind == "permission.request"));
    assert!(core.active_turn(&task).is_none());
    assert_eq!(core.tasks()?.len(), 1);
    assert!(!core.home.join("wt").exists());
    let gui = core.create_with_engine(&repo_id, "手动创建", true, Some(ENGINE_ID))?;
    assert!(core.task(&gui)?.managed);
    assert!(core.events(&gui, 0)?.is_empty());
    Ok(())
}

#[test]
fn approval_workspace_and_current_task_reads_are_direct() -> Result<()> {
    with_turn(|turn| {
        turn.core.set_policy("kernel:*", "Deny", "禁止跨任务")?;
        let read = |name, args| turn.tool_with_timeout(name, &args, Duration::ZERO);
        assert_eq!(
            read("read_file", json!({"path":"README.md"}))?["text"],
            "base\n"
        );
        assert_eq!(
            read("glob", json!({"pattern":"*.md"}))?["files"],
            json!(["README.md"])
        );
        assert_eq!(
            read("grep", json!({"query":"base"}))?["matches"][0]["path"],
            "README.md"
        );
        for name in ["vela_task", "vela_events", "vela_diff", "vela_approvals"] {
            read(name, json!({"task":turn.task}))?;
        }
        assert!(read("read_file", json!({"path":"../outside"})).is_err());
        assert!(!turn
            .core
            .events(turn.task, 0)?
            .iter()
            .any(|event| event.kind.starts_with("permission.")));
        Ok(())
    })
}

#[test]
fn approval_cross_task_reads_and_list_paths_require_distinct_grants() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        let repo = core.task(turn.task)?.repo;
        let other = fixture_task(core, &repo, "私有")?;
        pending_call(turn, "vela_tasks", &json!({}), |id, data| {
            assert_eq!(data["target"], "kernel:vela_tasks:summary");
            core.decide(id, "allow_session")
        })?;
        turn.tool_with_timeout("vela_tasks", &json!({"includePaths":false}), Duration::ZERO)?;
        pending_call(turn, "vela_task", &json!({"task":other}), |id, data| {
            assert_eq!(data["target"], format!("kernel:vela_task:task:{other}"));
            core.decide(id, "allow_session")
        })?;
        let mut cases = vec![
            (
                "vela_tasks",
                json!({"includePaths":true}),
                "kernel:vela_tasks:paths".into(),
            ),
            (
                "vela_approvals",
                json!({}),
                "kernel:vela_approvals:all".into(),
            ),
            (
                "vela_task",
                json!({"task":"missing"}),
                "kernel:vela_task:task:missing".into(),
            ),
        ];
        for name in ["vela_events", "vela_diff", "vela_approvals"] {
            cases.push((
                name,
                json!({"task":other}),
                format!("kernel:{name}:task:{other}"),
            ));
        }
        for (name, args, target) in cases {
            let error = pending_call(turn, name, &args, |id, data| {
                assert_eq!(data["target"], target);
                core.decide(id, "deny")
            })
            .unwrap_err();
            assert_eq!(error.to_string(), "审批拒绝：NATIVE_APPROVAL · 用户拒绝");
        }
        assert_eq!(grants(core)?, 2);
        assert_settled(turn)
    })
}

#[test]
fn approval_invalid_arguments_fail_before_request_and_pair_results() -> Result<()> {
    with_turn(|turn| {
        let mut cases = vec![
            ("vela_tasks", json!({"includePaths":1})),
            ("vela_events", json!({"task":"other","cursor":-1})),
            ("vela_events", json!({"task":"other","limit":1.5})),
            ("vela_create", json!({"title":"标题","managed":false})),
            ("vela_create", json!({"title":2})),
            ("vela_create", json!({})),
            ("write_file", json!({"path":"../escape","content":"bad"})),
            ("write_file", json!({"path":"a","content":false})),
            ("mcp_call", json!({})),
        ];
        for name in ["vela_task", "vela_events", "vela_diff", "vela_approvals"] {
            if name != "vela_approvals" {
                cases.push((name, json!({})));
            }
            for task in [json!(""), json!(false), Value::Null] {
                cases.push((name, json!({"task":task})));
            }
        }
        for (name, args) in &cases {
            assert!(
                turn.tool_with_timeout(name, args, Duration::ZERO).is_err(),
                "{name} {args}"
            );
        }
        let events = turn.core.events(turn.task, 0)?;
        assert!(!events
            .iter()
            .any(|event| event.kind.starts_with("permission.")));
        assert_pairs(&events, turn.turn, &vec!["failed"; cases.len()]);
        Ok(())
    })
}

#[test]
fn approval_write_rechecks_path_after_wait_and_normalizes_target() -> Result<()> {
    with_turn(|turn| {
        let outside = tempfile::tempdir()?;
        let dir = turn.cwd.join("nested");
        let args = json!({"path":"nested\\file.txt","content":"确认"});
        let error = pending_call(turn, "write_file", &args, |id, data| {
            assert_eq!(data["target"], "kernel:write_file:nested/file.txt");
            junction::create(outside.path(), &dir)?;
            turn.core.decide(id, "allow_once")
        })
        .unwrap_err();
        junction::delete(&dir)?;
        assert!(error.to_string().contains("拒绝链接路径"));
        assert!(!outside.path().join("file.txt").exists());
        fs::create_dir_all(&dir)?;
        let cursor = turn.core.events(turn.task, 0)?.last().unwrap().seq;
        pending_call(turn, "write_file", &args, |id, _| {
            assert!(!dir.join("file.txt").exists());
            turn.core.decide(id, "allow_once")
        })?;
        assert_eq!(fs::read_to_string(dir.join("file.txt"))?, "确认");
        let events = turn.core.events(turn.task, cursor)?;
        assert_pairs(&events, turn.turn, &["completed"]);
        assert_eq!(
            one(&events, "permission.request")["reqId"],
            one(&events, "permission.decision")["reqId"]
        );
        assert_settled(turn)
    })
}

#[test]
fn approval_write_rejects_changed_task_directory() -> Result<()> {
    with_turn(|turn| {
        let outside = tempfile::tempdir()?;
        let args = json!({"path":"changed.txt","content":"不可写入"});
        let error = pending_call(turn, "write_file", &args, |id, _| {
            turn.core.db()?.execute(
                "UPDATE tasks SET worktree_path=?1 WHERE id=?2",
                rusqlite::params![outside.path().to_string_lossy(), turn.task],
            )?;
            turn.core.decide(id, "allow_once")
        })
        .unwrap_err();
        assert!(error.to_string().contains("审批后任务目录已变化"));
        assert!(!outside.path().join("changed.txt").exists());
        assert!(!turn.cwd.join("changed.txt").exists());
        assert_settled(turn)
    })
}

#[test]
fn approval_mcp_uses_only_its_existing_policy_chain() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        let repo = core.task(turn.task)?.repo;
        let server = core.add_mcp(
            "fixture",
            &crate::workspace::desktop()?,
            &["--mcp-fixture".into()],
            "test",
        )?;
        core.probe_mcp(&server)?;
        let args = json!({"server":server,"tool":"echo","arguments":{"text":"你好"}});
        core.set_policy("kernel:*", "Deny", "不应叠加内核审批")?;
        let policy = core.set_policy(&format!("mcp:{server}:echo:*"), "Allow", "仅外部审批")?;
        assert!(turn.tool("mcp_call", &args).is_err());
        fs::write(
            turn.cwd.join(".vela.yaml"),
            format!("mcpServers: [{server}]\n"),
        )?;
        core.trust(&repo, &core.preview(&repo)?.0)?;
        let result = turn.tool("mcp_call", &args)?;
        assert_eq!(result["content"][0]["text"], "echo:你好");
        let events = core.events(turn.task, 0)?;
        assert_eq!(one(&events, "permission.decision")["rule"], policy);
        assert!(!events
            .iter()
            .any(|event| event.kind == "permission.request"));
        assert_pairs(&events, turn.turn, &["failed", "completed"]);
        Ok(())
    })
}

#[test]
fn approval_create_surfaces_port_exhaustion_after_allow() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        let repo = core.task(turn.task)?.repo;
        // Slot zero belongs to the calling task; 65535 + slot cannot fit in a port.
        fs::write(
            turn.cwd.join(".vela.yaml"),
            "isolation:\n  ports:\n    app:\n      base: 65535\n",
        )?;
        core.trust(&repo, &core.preview(&repo)?.0)?;
        core.set_policy("kernel:vela_create:*", "Allow", "端口分配测试")?;
        let before = creation_state(turn)?;
        let error = turn
            .tool("vela_create", &json!({"title":"端口不足"}))
            .unwrap_err();
        assert!(error.to_string().contains("没有可用端口"));
        assert_eq!(creation_state(turn)?, before);
        assert_eq!(
            one(&core.events(turn.task, 0)?, "permission.decision")["decision"],
            "allow_once"
        );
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
    let desktop = crate::workspace::desktop().unwrap();
    let fixture = desktop
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join(format!("vela-test-model{}", std::env::consts::EXE_SUFFIX));
    let command = if fixture.is_file() {
        fixture.to_string_lossy().into_owned()
    } else {
        desktop.to_string_lossy().into_owned()
    };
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
        .all(|chunk| !chunk.contains("[Dynamic context]")));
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
    let decision = format!("Keep the blue button {}", "x".repeat(1200));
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
        .contains("Keep the blue button"));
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
    let rule = core.set_policy("kernel:vela_create:*", "Allow", "批量创建测试")?;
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
        .filter(|event| event.kind == "tool.call" && event.data["name"] == "vela_create");
    let turn = calls.clone().next().unwrap().data["turnId"]
        .as_str()
        .unwrap();
    assert_pairs(&events, turn, &["completed"; 10]);
    let decisions = events
        .iter()
        .filter(|event| event.kind == "permission.decision");
    assert_eq!(decisions.clone().count(), 10);
    let mut ids = std::collections::HashSet::new();
    for call in calls {
        let id = call.data["callId"].as_str().unwrap();
        assert!(ids.insert(id));
        let req = format!("kernel-{id}");
        let event = decisions.clone().find(|e| e.data["reqId"] == req).unwrap();
        assert_eq!(event.data["decidedBy"], "operator_policy");
        assert_eq!(event.data["decision"], "allow_once");
        assert_eq!(event.data["rule"], rule);
        let result = events
            .iter()
            .find(|e| e.kind == "tool.result" && e.data["callId"] == id)
            .unwrap();
        assert!(call.seq < event.seq && event.seq < result.seq);
    }
    assert_eq!(ids.len(), 10);
    Ok(())
}

fn v1011_requests(path: &Path) -> Result<Vec<Vec<Message>>> {
    let text = fs::read_to_string(path)?;
    text.lines()
        .map(|line| serde_json::from_str(line).map_err(anyhow::Error::from))
        .collect()
}

fn v1011_capture(env: &mut EnvGuard, path: &Path) -> Result<()> {
    env.set(
        "VELA_KERNEL_FIXTURE_CAPTURE",
        Some(path.to_str().context("捕获路径不是 UTF-8")?),
    );
    Ok(())
}

#[test]
fn model_loop_returns_tool_failures_as_observations() -> Result<()> {
    let home = tempfile::tempdir()?;
    let capture = home.path().join("requests.jsonl");
    let mut env = fixture_model_env();
    v1011_capture(&mut env, &capture)?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    for (prompt, kind) in [
        ("读错文件", "tool_failed"),
        ("未知工具", "unknown_tool"),
        ("无效工具参数", "invalid_arguments"),
        ("审批写入拒绝", "approval_denied"),
        ("重复被拒写入", "approval_denied"),
    ] {
        let task = fixture_task(&core, &repo_id, prompt)?;
        core.prompt(&task, prompt)?;
        if kind == "approval_denied" {
            let card = v1011_permission(&core, &task, 0)?;
            core.decide(card["reqId"].as_str().unwrap(), "deny")?;
        }
        wait_task(&core, &task);
        let events = core.events(&task, 0)?;
        assert!(
            !events.iter().any(|event| event.kind == "kernel.interrupt"),
            "{prompt}"
        );
        assert!(events.iter().any(|event| event.data["role"] == "agent"));
        let requests = v1011_requests(&capture)?;
        let last = requests.last().unwrap();
        let observation = last.last().unwrap();
        assert_eq!(observation.role, "tool");
        assert_eq!(last[last.len() - 2].role, "assistant");
        let result: Value = serde_json::from_str(&observation.content)?;
        assert_eq!(result["error"]["kind"], kind);
        if kind == "approval_denied" {
            assert_eq!(result["error"]["rule"], "NATIVE_APPROVAL");
            assert_eq!(result["error"]["reason"], "用户拒绝");
            assert_eq!(one(&events, "tool.result")["status"], "failed");
            assert_eq!(
                one(&events, "permission.request")["ruleName"],
                "NATIVE_APPROVAL"
            );
            if prompt == "重复被拒写入" {
                assert_eq!(
                    one(&events, "kernel.tool_skipped")["error"]["kind"],
                    "approval_denied"
                );
            }
        }
    }
    assert!(!repo.path().join("approval-denied.txt").exists());
    Ok(())
}

#[test]
fn model_loop_steers_final_text_and_rejects_unconsumed_input_on_stop() -> Result<()> {
    let home = tempfile::tempdir()?;
    let capture = home.path().join("requests.jsonl");
    let mut env = fixture_model_env();
    v1011_capture(&mut env, &capture)?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let task = fixture_task(&core, &core.register(repo.path())?, "流式插话")?;
    core.prompt(&task, "流中插话")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !core
        .events(&task, 0)?
        .iter()
        .any(|event| event.data["chunk"] == "第一段")
    {
        ensure!(Instant::now() < deadline, "模型等待期间没有刷出第一段");
        thread::sleep(Duration::from_millis(10));
    }
    core.steer(&task, "继续检查")?;
    fs::write(repo.path().join("continue.fixture"), "")?;
    wait_task(&core, &task);
    let requests = v1011_requests(&capture)?;
    assert_eq!(requests.len(), 2);
    let tail = &requests[1][requests[0].len()..];
    assert_eq!(tail[0].content, "第一段");
    assert_eq!(without_dynamic(&tail[1].content), "继续检查");
    let cursor = core.events(&task, 0)?.last().unwrap().seq;
    core.prompt(&task, "写入")?;
    v1011_permission(&core, &task, cursor)?;
    core.steer(&task, "不要带入下一轮")?;
    core.stop(&task)?;
    let events = core.events(&task, cursor)?;
    assert_eq!(
        one(&events, "prompt.steer_rejected")["steerId"],
        one(&events, "prompt.steer_requested")["steerId"]
    );
    core.prompt(&task, "新消息")?;
    wait_task(&core, &task);
    assert!(v1011_requests(&capture)?
        .last()
        .unwrap()
        .iter()
        .all(|message| !message.content.contains("不要带入下一轮")));
    Ok(())
}

#[test]
fn model_loop_folds_steers_in_order_before_queued_follow_up() -> Result<()> {
    let home = tempfile::tempdir()?;
    let capture = home.path().join("requests.jsonl");
    let mut env = fixture_model_env();
    v1011_capture(&mut env, &capture)?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let task = fixture_task(&core, &core.register(repo.path())?, "插话")?;
    core.prompt(&task, "写入")?;
    let card = v1011_permission(&core, &task, 0)?;
    assert!(core.task(&task)?.accepting_steers);
    assert!(core.events(&task, 0)?.iter().any(|event| {
        event.kind == "task.state_changed" && event.data["reasonCode"] == "awaiting-approval"
    }));
    core.queue(&task, "另起一轮")?;
    core.steer(&task, "先检查")?;
    core.steer(&task, "保留原文")?;
    assert!(core.steer(&task, "/skill:review 不可插话").is_err());
    core.decide(card["reqId"].as_str().unwrap(), "allow_once")?;
    wait_task(&core, &task);
    let events = core.events(&task, 0)?;
    let steers: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "prompt.steered")
        .collect();
    assert_eq!(steers.len(), 2);
    assert_eq!(steers[0].data["turnId"], card["turnId"]);
    assert_eq!(steers[1].data["turnId"], card["turnId"]);
    assert!(
        steers[1].seq
            < events
                .iter()
                .find(|event| event.data["queued"] == true)
                .unwrap()
                .seq
    );
    let requests = v1011_requests(&capture)?;
    assert_eq!(requests.len(), 3);
    assert!(!core.task(&task)?.accepting_steers);
    assert_eq!(
        serde_json::to_vec(&requests[0][..3])?,
        serde_json::to_vec(&requests[1][..3])?
    );
    let tail = &requests[1][requests[0].len()..];
    assert_eq!(tail[0].role, "assistant");
    assert_eq!(tail[1].role, "tool");
    assert_eq!(tail[2].role, "user");
    assert_eq!(without_dynamic(&tail[2].content), "先检查");
    assert_eq!(without_dynamic(&tail[3].content), "保留原文");
    for text in ["先检查", "保留原文"] {
        assert_eq!(
            requests[2]
                .iter()
                .filter(|item| item.role == "user" && without_dynamic(&item.content) == text)
                .count(),
            1
        );
    }
    Ok(())
}

#[test]
fn model_loop_confirms_persisted_steer_when_loop_guard_interrupts() -> Result<()> {
    let home = tempfile::tempdir()?;
    let capture = home.path().join("requests.jsonl");
    let mut env = fixture_model_env();
    v1011_capture(&mut env, &capture)?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let task = fixture_task(&core, &repo_id, "落库插话")?;
    v1011_skill_fixture(home.path(), &core, &task, "")?;
    // 每次 skill_read 都停在审批；第三次审批期间插话，放行后插话随
    // 工具批落库，紧接着 check_progress 以 loop_guard 中断本轮
    // （issue #472：已落库插话不得被报未确认）。
    core.set_policy("kernel:skill_read:*", "Ask", "先确认技能读取")?;
    core.prompt(&task, "重复读技能")?;
    let mut cursor = 0;
    for round in 0..3 {
        let card = v1011_permission(&core, &task, cursor)?;
        cursor = core.events(&task, 0)?.last().unwrap().seq;
        if round == 2 {
            core.steer(&task, "落库后确认")?;
        }
        core.decide(card["reqId"].as_str().unwrap(), "allow_once")?;
    }
    wait_task(&core, &task);
    let events = core.events(&task, 0)?;
    assert_eq!(one(&events, "kernel.interrupt")["kind"], "loop_guard");
    assert_eq!(one(&events, "prompt.steered")["text"], "落库后确认");
    assert_eq!(
        one(&events, "prompt.steered")["steerId"],
        one(&events, "prompt.steer_requested")["steerId"]
    );
    assert!(
        !events
            .iter()
            .any(|event| event.kind == "prompt.steer_rejected"),
        "已落库插话不得被报未确认：{events:?}"
    );
    // 下一轮请求中插话恰出现一次，与 steered 事件一致。
    core.prompt(&task, "新消息")?;
    wait_task(&core, &task);
    let requests = v1011_requests(&capture)?;
    assert_eq!(
        requests
            .last()
            .unwrap()
            .iter()
            .filter(|item| {
                item.role == "user" && without_dynamic(&item.content) == "落库后确认"
            })
            .count(),
        1
    );
    Ok(())
}

#[test]
fn append_and_confirm_steers_skips_teardown_settled_steer() -> Result<()> {
    with_turn(|turn| {
        let core = turn.core;
        let task = turn.task;
        let assistant = |text: &str| history::KernelItem::Assistant {
            text: text.into(),
            reasoning: None,
            thought_signatures: Vec::new(),
            custom_thought_blocks: Vec::new(),
            tool_calls: Vec::new(),
        };
        let user = |text: &str| history::KernelItem::User { text: text.into() };
        let persisted_user = |text: &str| -> Result<bool> {
            Ok(history::load_items(core, task)?.iter().any(
                |item| matches!(item, history::KernelItem::User { text: saved } if saved == text),
            ))
        };
        // teardown 已抢先结算：插话已发 steer_rejected 且仍留在
        // 待结算列表（issue #472 审核 P2）。此时落库+确认不得
        // 再发 prompt.steered，插话也不得进历史；非插话前缀照常
        // 落库，并以 false 通知调用方结束本轮。
        {
            let mut active = core.active()?;
            let entry = active.get_mut(task).unwrap();
            entry.cancelled = true;
            entry.teardown = true;
            entry.steering.push(("steer-1".into(), "已拒绝插话".into()));
        }
        core.event(
            task,
            "prompt.steer_rejected",
            json!({"turnId":turn.turn,"steerId":"steer-1","reason":"已停止"}),
        )?;
        let settled = core.append_and_confirm_steers(
            task,
            turn.turn,
            &[assistant("助手回复"), user("已拒绝插话")],
            &[("steer-1".into(), "已拒绝插话".into())],
        )?;
        assert!(!settled, "teardown 已结算时应返回 false");
        assert!(
            !core
                .events(task, 0)?
                .iter()
                .any(|event| event.kind == "prompt.steered"),
            "teardown 已结算的插话不得再确认"
        );
        assert!(!persisted_user("已拒绝插话")?, "已拒绝插话不得进历史");
        assert!(
            history::load_items(core, task)?.iter().any(|item| matches!(
                item,
                history::KernelItem::Assistant { text, .. } if text == "助手回复"
            )),
            "非插话前缀仍应落库"
        );
        // 预取消（cancelled && !teardown）时 teardown 尚未结算，
        // 仍应落库并确认。
        {
            let mut active = core.active()?;
            let entry = active.get_mut(task).unwrap();
            entry.teardown = false;
            entry.steering.clear();
            entry.steering.push(("steer-2".into(), "预取消插话".into()));
        }
        let settled = core.append_and_confirm_steers(
            task,
            turn.turn,
            &[assistant("后续回复"), user("预取消插话")],
            &[("steer-2".into(), "预取消插话".into())],
        )?;
        assert!(settled, "预取消未 teardown 时应落库并确认");
        let events = core.events(task, 0)?;
        assert_eq!(one(&events, "prompt.steered")["steerId"], "steer-2");
        assert!(persisted_user("预取消插话")?, "已确认插话应进历史");
        Ok(())
    })
}

fn without_dynamic(content: &str) -> &str {
    content
        .rsplit_once("\n\n[Dynamic context]\nTimestamp:")
        .map_or(content, |(before, _)| before)
}

fn v1011_memory_fixture(core: &Core, task: &str) -> Result<()> {
    core.set_memory(task, true)?;
    core.save_memory(task, false, "", "编译调优\n邮件偏好\n")?;
    core.save_memory(task, true, "", "编译用 cargo\n发布用 xtask\n")?;
    Ok(())
}

fn v1011_skill_fixture(home: &Path, core: &Core, task: &str, extra: &str) -> Result<String> {
    let root = home.join("skills/review");
    fs::create_dir_all(root.join("references"))?;
    fs::write(
        root.join("SKILL.md"),
        format!(
            "---\nname: review\ndescription: 审查改动\nversion: \"1.0\"\nsource: team\n{extra}---\nBODY_ONLY\n"
        ),
    )?;
    fs::write(root.join("references/check.md"), "REF_ONLY\n")?;
    core.refresh_skills()?;
    let preview = core.preview_skill("review")?;
    core.trust_skill(task, "review", Some(&preview.digest))?;
    Ok(preview.digest)
}

fn v1011_permission(core: &Core, task: &str, cursor: i64) -> Result<serde_json::Value> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(event) = core
            .events(task, cursor)?
            .into_iter()
            .find(|event| event.kind == "permission.request")
        {
            return Ok(event.data);
        }
        assert!(Instant::now() < deadline, "审批请求未出现");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn v1011_memory_is_scoped_to_the_current_prompt_without_polluting_history() -> Result<()> {
    let home = tempfile::tempdir()?;
    let capture = home.path().join("requests.jsonl");
    let mut env = fixture_model_env();
    v1011_capture(&mut env, &capture)?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    let task = fixture_task(&core, &repo_id, "记忆检索")?;
    v1011_memory_fixture(&core, &task)?;

    for prompt in ["编译", "邮件", "量子计算"] {
        core.prompt(&task, prompt)?;
        wait_task(&core, &task);
    }
    core.set_memory(&task, false)?;
    core.prompt(&task, "编译")?;
    wait_task(&core, &task);

    let requests = v1011_requests(&capture)?;
    assert_eq!(requests.len(), 4);
    let project = format!("projects/{repo_id}/memory/INDEX.md:1 编译用 cargo");
    let personal = "memory/INDEX.md:2 邮件偏好";
    assert!(requests[0].last().unwrap().content.contains(&project));
    assert!(!requests[0].last().unwrap().content.contains("编译调优"));
    assert!(!requests[0].last().unwrap().content.contains("发布用 xtask"));
    assert!(requests[1].last().unwrap().content.contains(personal));
    assert!(!requests[1].last().unwrap().content.contains("编译用 cargo"));
    assert!(!requests[2]
        .last()
        .unwrap()
        .content
        .contains("Memory (reference only)"));
    assert!(!requests[3]
        .last()
        .unwrap()
        .content
        .contains("Memory (reference only)"));
    assert_eq!(
        serde_json::to_vec(&requests[0][..3])?,
        serde_json::to_vec(&requests[1][..3])?
    );
    let chunks: Vec<_> = core
        .events(&task, 0)?
        .into_iter()
        .filter(|event| event.kind == "message.delta" && event.data["role"] == "user")
        .map(|event| event.data["chunk"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(chunks, ["编译", "邮件", "量子计算", "编译"]);
    Ok(())
}

#[test]
fn v1011_summary_excludes_memory_skills_and_candidate_context() -> Result<()> {
    let home = tempfile::tempdir()?;
    let capture = home.path().join("requests.jsonl");
    let mut env = fixture_model_env();
    v1011_capture(&mut env, &capture)?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let task = fixture_task(&core, &repo_id, "摘要隔离")?;
    v1011_memory_fixture(&core, &task)?;
    v1011_skill_fixture(home.path(), &core, &task, "")?;
    core.prompt(&task, "历史决策")?;
    wait_task(&core, &task);

    let (window, _) =
        mock_turn_padding(&core, repo.path(), &repo_id, &task, "编译 摘要隔离", "继续")?;
    env.set(MODEL_CONTEXT_TOKENS_ENV, Some(&window.to_string()));
    core.prompt(&task, "编译 摘要隔离")?;
    wait_task(&core, &task);

    let compacted = core
        .events(&task, 0)?
        .into_iter()
        .find(|event| event.kind == "kernel.compacted")
        .context("缺少主动压缩事件")?;
    assert_eq!(compacted.data["mode"], "summary");
    let requests = v1011_requests(&capture)?;
    let summary = requests
        .iter()
        .find(|messages| {
            messages
                .last()
                .is_some_and(|last| last.content.contains("structured handoff"))
        })
        .context("缺少摘要请求")?;
    let payload = serde_json::to_string(summary)?;
    for marker in [
        "编译用 cargo",
        "BODY_ONLY",
        "[Available skills]",
        "[Memory suggestions]",
    ] {
        assert!(!payload.contains(marker), "摘要泄漏 {marker}");
    }
    assert!(summary
        .iter()
        .any(|message| { message.role == "user" && message.content == "编译 摘要隔离" }));
    Ok(())
}

#[test]
fn v1011_skill_explicit_body_and_implicit_tool_disclosure_are_separate() -> Result<()> {
    let home = tempfile::tempdir()?;
    let capture = home.path().join("requests.jsonl");
    let mut env = fixture_model_env();
    v1011_capture(&mut env, &capture)?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let task = fixture_task(&core, &repo_id, "技能披露")?;
    v1011_skill_fixture(home.path(), &core, &task, "")?;

    core.prompt(&task, "/skill:review 审查改动")?;
    wait_task(&core, &task);
    let explicit = core
        .events(&task, 0)?
        .into_iter()
        .find(|event| event.kind == "skill.activated")
        .context("缺少显式激活事件")?;
    assert_eq!(explicit.data["trigger"], "explicit");
    let requests = v1011_requests(&capture)?;
    assert!(requests[0].last().unwrap().content.contains("BODY_ONLY"));

    let cursor = core.events(&task, 0)?.last().unwrap().seq;
    core.prompt(&task, "v1011_隐式技能")?;
    wait_task(&core, &task);
    let requests = v1011_requests(&capture)?;
    assert!(requests[1]
        .last()
        .unwrap()
        .content
        .contains("[Available skills]"));
    assert!(!requests[1].last().unwrap().content.contains("BODY_ONLY"));
    assert!(requests[2].last().unwrap().content.contains("BODY_ONLY"));
    let events = core.events(&task, cursor)?;
    let implicit = events
        .iter()
        .find(|event| event.kind == "skill.activated")
        .context("缺少隐式激活事件")?;
    assert_eq!(implicit.data["trigger"], "implicit");
    let call = events
        .iter()
        .find(|event| event.kind == "tool.call" && event.data["name"] == "skill_read")
        .context("缺少技能工具调用")?;
    assert_eq!(call.data["argsPreview"], "review");
    let result = events
        .iter()
        .find(|event| event.kind == "tool.result" && event.data["callId"] == call.data["callId"])
        .context("缺少技能工具结果")?;
    assert!(!result.data["outputPreview"]
        .to_string()
        .contains("BODY_ONLY"));
    assert!(!serde_json::to_string(&events)?.contains("BODY_ONLY"));
    Ok(())
}

#[test]
fn v1011_skill_resource_is_loaded_only_after_explicit_path_request() -> Result<()> {
    let home = tempfile::tempdir()?;
    let capture = home.path().join("requests.jsonl");
    let mut env = fixture_model_env();
    v1011_capture(&mut env, &capture)?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let task = fixture_task(&core, &repo_id, "技能资源")?;
    v1011_skill_fixture(home.path(), &core, &task, "")?;
    core.prompt(&task, "v1011_隐式资源")?;
    wait_task(&core, &task);

    let requests = v1011_requests(&capture)?;
    assert_eq!(requests.len(), 3);
    assert!(!requests[0].last().unwrap().content.contains("REF_ONLY"));
    assert!(!requests[1].last().unwrap().content.contains("REF_ONLY"));
    assert!(requests[2].last().unwrap().content.contains("REF_ONLY"));
    assert!(!serde_json::to_string(&core.events(&task, 0)?)?.contains("REF_ONLY"));
    Ok(())
}

#[test]
fn v1011_disable_model_invocation_blocks_implicit_but_not_explicit() -> Result<()> {
    let home = tempfile::tempdir()?;
    let capture = home.path().join("requests.jsonl");
    let mut env = fixture_model_env();
    v1011_capture(&mut env, &capture)?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let task = fixture_task(&core, &repo_id, "仅显式技能")?;
    v1011_skill_fixture(
        home.path(),
        &core,
        &task,
        "disable-model-invocation: true\n",
    )?;

    core.prompt(&task, "v1011_隐式技能")?;
    wait_task(&core, &task);
    let events = core.events(&task, 0)?;
    assert!(events.iter().any(|event| event.kind == "tool.result"
        && event.data["outputPreview"]
            .as_str()
            .is_some_and(|text| text.contains("仅支持显式调用"))));
    assert!(!events.iter().any(|event| event.kind == "skill.activated"));

    core.prompt(&task, "/skill:review 显式仍可用")?;
    wait_task(&core, &task);
    assert!(core
        .events(&task, 0)?
        .iter()
        .any(|event| event.kind == "skill.activated" && event.data["trigger"] == "explicit"));
    Ok(())
}

#[test]
fn v1011_skill_denial_and_thirty_two_call_limit_are_enforced() -> Result<()> {
    let home = tempfile::tempdir()?;
    let capture = home.path().join("requests.jsonl");
    let mut env = fixture_model_env();
    v1011_capture(&mut env, &capture)?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let task = fixture_task(&core, &repo_id, "技能门禁")?;
    v1011_skill_fixture(home.path(), &core, &task, "")?;
    let policy = core.set_policy("kernel:skill_read:*", "Deny", "禁止技能正文")?;

    core.prompt(&task, "v1011_隐式技能")?;
    wait_task(&core, &task);
    let denied = core.events(&task, 0)?;
    assert!(denied.iter().any(|event| {
        event.kind == "tool.result"
            && event.data["outputPreview"]
                .as_str()
                .is_some_and(|text| text.contains("审批拒绝"))
    }));
    assert!(!denied.iter().any(|event| event.kind == "skill.activated"));
    core.remove_policy(&policy)?;

    let cursor = core.events(&task, 0)?.last().unwrap().seq;
    core.prompt(&task, "v1011_八次技能")?;
    wait_task(&core, &task);
    let events = core.events(&task, cursor)?;
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == "tool.call" && event.data["name"] == "skill_read")
            .count(),
        32
    );
    assert_eq!(
        one(&events, "kernel.tool_skipped")["error"]["kind"],
        "tool_limit"
    );
    assert!(!events.iter().any(|event| event.kind == "kernel.interrupt"));
    assert!(events.iter().any(|event| {
        event.data["role"] == "agent"
            && event.data["chunk"]
                .as_str()
                .is_some_and(|text| text.contains("达到单轮工具调用上限"))
    }));
    let cursor = events.last().unwrap().seq;
    core.prompt(&task, "重复读技能")?;
    wait_task(&core, &task);
    let repeated = core.events(&task, cursor)?;
    assert_eq!(one(&repeated, "kernel.interrupt")["kind"], "loop_guard");
    assert_eq!(
        repeated
            .iter()
            .filter(|event| event.kind == "tool.result")
            .count(),
        3
    );
    Ok(())
}

#[test]
fn v1011_skill_revocation_interrupts_a_pending_approval_once() -> Result<()> {
    let home = tempfile::tempdir()?;
    let _env = fixture_model_env();
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let task = fixture_task(&core, &repo_id, "审批撤信")?;
    v1011_skill_fixture(home.path(), &core, &task, "")?;
    core.set_policy("kernel:skill_read:*", "Ask", "先确认技能读取")?;
    core.prompt(&task, "v1011_隐式技能")?;
    let permission = v1011_permission(&core, &task, 0)?;
    let request = permission["reqId"].as_str().unwrap().to_owned();

    core.trust_skill(&task, "review", None)?;
    wait_task(&core, &task);
    assert!(core.decide(&request, "allow_once").is_err());
    let events = core.events(&task, 0)?;
    assert!(events.iter().any(|event| {
        event.kind == "kernel.interrupt" && event.data["kind"] == "skill_invalidated"
    }));
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == "tool.result")
            .count(),
        1
    );
    assert!(!events.iter().any(|event| event.kind == "skill.activated"));
    assert!(!serde_json::to_string(&events)?.contains("BODY_ONLY"));
    Ok(())
}

#[test]
fn v1011_memory_suggestion_stays_pending_until_the_user_confirms() -> Result<()> {
    let home = tempfile::tempdir()?;
    let capture = home.path().join("requests.jsonl");
    let mut env = fixture_model_env();
    v1011_capture(&mut env, &capture)?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    let task = fixture_task(&core, &repo_id, "记忆建议")?;
    v1011_memory_fixture(&core, &task)?;

    core.prompt(&task, "v1011_建议记忆")?;
    wait_task(&core, &task);
    let first_turn = core.events(&task, 0)?.last().unwrap().seq;
    assert_eq!(core.memory_candidate(&task, "missing")?, None);
    let turn = core
        .events(&task, 0)?
        .into_iter()
        .find(|event| event.kind == "memory.suggested")
        .context("缺少候选事件")?
        .data["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        core.memory_candidate(&task, &turn)?,
        Some("建议条目".into())
    );
    let first_events = core.events(&task, 0)?;
    assert!(!serde_json::to_string(&first_events)?.contains("建议条目"));
    core.resolve_memory_candidate(
        &task,
        &turn,
        Some(crate::MemorySave {
            project: true,
            expected: "编译用 cargo\n发布用 xtask\n".into(),
            text: "用户确认的条目\n".into(),
        }),
    )?;
    let saved = fs::read_to_string(
        home.path()
            .join(format!("projects/{repo_id}/memory/INDEX.md")),
    )?;
    assert_eq!(saved, "编译用 cargo\n发布用 xtask\n用户确认的条目\n");
    assert!(core.resolve_memory_candidate(&task, &turn, None).is_err());
    assert!(core
        .events(&task, first_turn)?
        .iter()
        .any(|event| event.kind == "memory.resolved" && event.data["saved"] == true));

    core.prompt(&task, "v1011_建议记忆")?;
    wait_task(&core, &task);
    let second = core
        .events(&task, first_turn)?
        .into_iter()
        .find(|event| event.kind == "memory.suggested")
        .context("第二条候选未出现")?
        .data["turnId"]
        .as_str()
        .unwrap()
        .to_owned();
    core.resolve_memory_candidate(&task, &second, None)?;
    assert_eq!(core.memory_candidate(&task, &second)?, None);
    Ok(())
}

#[test]
fn v1011_disabling_memory_rebuilds_the_next_model_request() -> Result<()> {
    let home = tempfile::tempdir()?;
    let capture = home.path().join("requests.jsonl");
    let mut env = fixture_model_env();
    v1011_capture(&mut env, &capture)?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let task = fixture_task(&core, &repo_id, "中途关闭")?;
    v1011_memory_fixture(&core, &task)?;
    v1011_skill_fixture(home.path(), &core, &task, "")?;
    core.set_policy("kernel:skill_read:*", "Ask", "先确认技能读取")?;
    core.prompt(&task, "编译 v1011_隐式技能")?;
    let permission = v1011_permission(&core, &task, 0)?;
    core.set_memory(&task, false)?;
    core.decide(permission["reqId"].as_str().unwrap(), "allow_once")?;
    wait_task(&core, &task);

    let requests = v1011_requests(&capture)?;
    assert_eq!(requests.len(), 2);
    assert!(requests[0].last().unwrap().content.contains("编译用 cargo"));
    assert!(requests[0]
        .last()
        .unwrap()
        .content
        .contains("[Memory suggestions]"));
    assert!(!requests[1].last().unwrap().content.contains("编译用 cargo"));
    assert!(!requests[1]
        .last()
        .unwrap()
        .content
        .contains("[Memory suggestions]"));
    Ok(())
}

#[test]
fn memory_suggestion_tail_skips_discuss_bot() -> Result<()> {
    // issue #477：ask Bot 仍提示 memory_suggest（候选落 Bot
    // 作用域）；「仅讨论」Bot 的该工具必被拒绝，不再提示。
    let home = tempfile::tempdir()?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let bot = core.bot_create("Matcha", "编排", None, "ask")?;
    let task = core.bot_chat(&bot.id, &repo_id)?;
    core.set_memory(&task, true)?;
    assert!(model_dynamic(&core, &task, "turn-1", "hello", None)?.contains("[Memory suggestions]"));
    core.bot_update(&bot.id, &bot.name, &bot.role, None, "discuss", true)?;
    assert!(!model_dynamic(&core, &task, "turn-1", "hello", None)?.contains("[Memory suggestions]"));
    Ok(())
}

#[test]
fn v1011_explicit_skill_errors_are_specific_without_local_fallback() -> Result<()> {
    let home = tempfile::tempdir()?;
    let repo = crate::tests::repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    let task = fixture_task(&core, &repo_id, "技能错误")?;
    {
        let _env = fixture_model_env();
        for (prompt, expected) in [
            ("/skill:bad--name 审查", "技能名称无效"),
            ("/skill:missing 审查", "技能不存在"),
        ] {
            core.prompt(&task, prompt)?;
            wait_task(&core, &task);
            let events = core.events(&task, 0)?;
            assert!(
                events.iter().any(|event| {
                    event.kind == "message.delta"
                        && event.data["role"] == "system"
                        && event.data["chunk"]
                            .as_str()
                            .is_some_and(|text| text.contains(expected))
                }),
                "{prompt}: {events:?}"
            );
        }
    }
    core.prompt(&task, "/skill:review 审查")?;
    wait_task(&core, &task);
    assert!(core.events(&task, 0)?.iter().any(|event| {
        event.kind == "message.delta"
            && event.data["role"] == "system"
            && event.data["chunk"]
                .as_str()
                .is_some_and(|text| text.contains("未配置模型"))
    }));
    Ok(())
}

#[test]
fn sensitive_write_paths_cover_instructions_hooks_and_ci() {
    for path in [
        "AGENTS.md",
        "docs/CLAUDE.md",
        ".vela.yaml",
        ".vela/hooks/pre.sh",
        "sub/.vela/hooks/pre.sh",
        ".github/workflows/ci.yml",
        ".GITHUB\\workflows\\ci.yml",
    ] {
        assert!(sensitive_write_path(path), "{path}");
    }
    for path in [
        "src/main.rs",
        "docs/agents.md.bak",
        "github/workflows/ci.yml",
        "vela/hooks.txt",
    ] {
        assert!(!sensitive_write_path(path), "{path}");
    }
}

#[test]
fn model_reads_hide_vela_config_and_hooks_but_writes_stay_approvable() -> Result<()> {
    let root = tempfile::tempdir()?;
    fs::write(root.path().join(".vela.yaml"), "hooks: secret-cmd\n")?;
    fs::create_dir_all(root.path().join(".vela/hooks"))?;
    fs::write(root.path().join(".vela/hooks/pre.sh"), "secret-cmd\n")?;
    fs::create_dir_all(root.path().join("sub"))?;
    fs::write(root.path().join("sub/.vela.yml"), "secret-cmd\n")?;
    fs::write(root.path().join("README.md"), "hello\n")?;
    for path in [
        ".vela.yaml",
        ".VELA.YAML",
        ".vela/hooks/pre.sh",
        "sub/.vela.yml",
        "sub\\.vela\\hooks\\pre.sh",
    ] {
        assert!(
            run_tool(root.path(), "read_file", &json!({"path": path})).is_err(),
            "{path}"
        );
    }
    let glob = run_tool(root.path(), "glob", &json!({"pattern": "*"}))?;
    let files = glob["files"].as_array().unwrap();
    assert!(files.iter().any(|file| file == "README.md"), "{glob}");
    assert!(
        files
            .iter()
            .all(|file| !file.as_str().unwrap().contains(".vela")),
        "{glob}"
    );
    let grep = run_tool(root.path(), "grep", &json!({"query": "secret-cmd"}))?;
    assert_eq!(grep["matches"].as_array().unwrap().len(), 0, "{grep}");
    // 写入不被硬禁：仍由敏感路径逐次审批把关（issue #95）。
    assert!(safe_path(root.path(), ".vela.yaml").is_ok());
    assert!(sensitive_write_path(".vela.yaml"));
    Ok(())
}

#[test]
fn protected_covers_credential_dirs_files_and_backup_variants() {
    for name in [
        // issue #123 补齐的目录与文件
        ".kube",
        ".gnupg",
        ".docker",
        ".azure",
        ".claude",
        ".netrc",
        ".git-credentials",
        ".pypirc",
        ".pgpass",
        "credentials",
        "id_ecdsa",
        "id_dsa",
        "cert.pfx",
        "cert.p12",
        "release.keystore",
        // 词干变体
        "credentials.yaml",
        "credentials-prod.json",
        "credential.txt",
        "id_rsa.pub",
        "id_ed25519-old",
        "id_ecdsa2",
        // 备份后缀变体
        "credentials.json.bak",
        "id_rsa.txt",
        "auth.json~",
        "auth.json.1",
        ".npmrc.old",
        "server.pem.bak",
        ".netrc.bak.txt",
        // 大小写与 Windows 尾随点/备用数据流
        ".KUBE",
        "Credentials.JSON.BAK",
        "credentials.json.",
        "credentials.json:stream",
        // issue #291 变体：Vim swap 前导点、Emacs 自动保存/锁文件、
        // 空格副本、编号备份词、.rej 与日期后缀
        ".credentials.json.swp",
        ".auth.json.swp",
        ".id_rsa.swp",
        "#auth.json#",
        ".#auth.json",
        "auth.json.bak1",
        "auth.json (1)",
        "id_rsa (1)",
        "credentials (1).json",
        "auth (1).json",
        "copy of credentials.json",
        "Copy of AUTH.JSON",
        "auth.json-2024",
        "auth.json.rej",
        "server.pem.rej",
        "auth - copy.json",
        "auth copy 2.json",
        // issue #445：中文 Windows 资源管理器副本命名
        "auth - 副本.json",
        "auth - 副本 (2).json",
        "auth 副本.json",
        "auth 副本 2.json",
        "auth.json - 副本",
        "secrets - 副本.yaml",
        "credentials - 副本.json",
        "id_rsa - 副本",
        "kubeconfig - 副本",
        ".npmrc - 副本",
        "auth.json.~1~",
        // PR #432 审核：Emacs 组合形态、副本前缀组合、GNOME
        // `(copy)` 形态与前导点形态
        "#auth.json.bak#",
        "#kubeconfig.bak#",
        "#auth.json-2024#",
        "#.env.local#",
        "copy of auth (1).json",
        "Copy (2) of auth.json",
        "auth (copy).json",
        "auth.json (copy)",
        "auth (another copy).json",
        "auth (copy 2).json",
        "..npmrc",
        ".service-account.json",
        // issue #291 标准凭据名与扩展名
        "application_default_credentials.json",
        "service-account.json",
        "service_account_key.json",
        "prod.env",
        "production.env",
        "prod.env.bak",
        "kubeconfig",
        ".kubeconfig",
        "kubeconfig.bak",
        "cert.ppk",
        "keystore.jks",
        "krb5.keytab",
        "vault.kdbx",
        "terraform.tfstate",
        "terraform.tfstate.backup",
        "prod.tfvars",
        "prod.tfvars.json",
        "secrets.yaml",
        "secrets.yml",
        ".secrets",
    ] {
        assert!(protected(name), "{name}");
    }
    for name in [
        "README.md",
        "auth.ts",
        "dockerfile",
        "claude.md",
        "notes.txt",
        "version.1",
        // issue #291 变体变换不误伤普通文件
        "copy of notes.md",
        "#notes.md#",
        ".notes.md.swp",
        "notes (1).md",
        "notes (copy).md",
        // issue #445：普通文件的中文副本名不误伤
        "notes - 副本.md",
        "notes 副本.md",
        "copy (2) of notes.md",
        "my.environment",
        "secrets-guide.md",
    ] {
        assert!(!protected(name), "{name}");
    }
    // 词干规则的已知取舍：credentials-guide.md、id_rsa_notes.md 这类
    // 文档名也按凭据变体拦截（宁可误拦，不漏放真实凭据变体）。
    assert!(protected("credentials-guide.md"));
    assert!(protected("id_rsa_notes.md"));
    // 配置与钩子的备份变体同样不对模型暴露，但写入不被硬禁（issue #107）。
    assert!(hidden_from_model(".vela.yaml.bak"));
    assert!(hidden_from_model(".vela"));
    assert!(!protected(".vela.yaml"));
    // issue #291：配置的 swap/Emacs/副本变体同样隐藏。
    for name in [
        "..vela.yaml.swp",
        "#.vela.yaml#",
        ".#.vela.yaml",
        "copy of .vela.yaml",
        ".vela - 副本.yaml",
        ".vela.yaml (1)",
        ".vela (1)",
    ] {
        assert!(hidden_from_model(name), "{name}");
    }
    // PR #432 审核：多层同类标记单步剥完，不被候选上限绕过；
    // 超长段不展开空格副本、不误判（只断言结果，不断言耗时）。
    assert!(protected(&format!("{}auth.json", ".".repeat(70))));
    assert!(protected(&format!("{}auth.json", ".#".repeat(35))));
    assert!(protected(&format!("{}auth.json", "copy of ".repeat(20))));
    // PR #432 审核第二轮：互异空格副本标记洪泛，逐个剥的子集
    // 组合会耗尽候选上限，一次剥完的候选不受影响。
    assert!(protected(" (1) (2) (3) (4) (5) (6) (7) (8)auth (99).json"));
    assert!(protected("auth (1) (2) (3) (4) (5) (6) (7) (8) copy.json"));
    assert!(protected("prod.env.local"));
    assert!(!protected("auth copycat.json"));
    assert!(!protected("auth 副本cat.json"));
    assert!(!protected(&"a (1)".repeat(40_000)));
    // PR #432 审核第三轮：交替标记洪泛，一次剥完空格副本后还差
    // 一层其他标记（副本前缀/Emacs/前导点 + 日期后缀）时，深度
    // 优先展开一次剥完的候选，逐个剥的子集组合不再耗尽上限。
    let brackets = |count: usize| {
        (1..=count)
            .map(|index| format!(" ({index})"))
            .collect::<String>()
    };
    assert!(protected(&format!(
        "copy of {}auth (99).json-2024",
        brackets(19)
    )));
    assert!(protected(&format!("#{}auth (99).json-2024#", brackets(20))));
    assert!(protected(&format!(".{}auth (99).json-2024", brackets(19))));
    // PR #432 审核第四轮：前导点一次剥完对以点开头的受保护名
    // 过剥时，死分支的空格副本子集子树不得饿死正确候选；候选
    // 按子集步数优先展开，一次剥完空格副本的候选先到达。
    assert!(protected(&format!("..npmrc{}", brackets(8))));
    assert!(hidden_from_model(&format!("..vela.yaml{}", brackets(8))));
    assert!(protected(&format!("copy of ..npmrc{}", brackets(20))));
    assert!(protected(&format!("#..npmrc{}#", brackets(20))));
    // PR #432 审核第五轮：前导点子集步数 >= 3 时，逐层剥的正
    // 确路径全程零子集步（线性链中间候选零步登记），空格副本
    // 子集组合的低步数死节点不再饿死它；Emacs/副本前缀/日期
    // 链的中间候选同理。
    assert!(protected(&format!("......npmrc{}", brackets(8))));
    assert!(protected(&format!(".....npmrc{}", brackets(11))));
    assert!(protected(&format!("....npmrc{}", brackets(21))));
    assert!(hidden_from_model(&format!(
        "......vela.yaml{}",
        brackets(8)
    )));
    assert!(protected(&format!("copy of ....npmrc{}", brackets(20))));
    assert!(protected(&format!("#....npmrc{}#", brackets(20))));
    // PR #432 审核第六轮：超过 1024 字节的段只做原名判定、不
    // 展开变体，线性链不再把超长段放大成平方级克隆（只断言
    // 结果，不断言耗时）；原名本身命中仍拦截，1024 字节边界
    // 内仍正常展开。超限段不可能是已存在文件，不会漏放。
    assert!(!protected(&format!("{}npmrc", ".".repeat(100_000))));
    assert!(!protected(&format!(
        "{}auth.json",
        "copy of ".repeat(12_500)
    )));
    assert!(!protected(&format!(
        "{}auth.json{}",
        "#".repeat(50_000),
        "#".repeat(50_000)
    )));
    assert!(!protected(&format!("auth.json{}", "-2024".repeat(20_000))));
    assert!(!hidden_from_model(&format!(
        "{}vela.yaml",
        ".".repeat(100_000)
    )));
    assert!(protected(&format!("{}.pem", "a".repeat(100_000))));
    assert!(protected(&format!("{}.env.local", "a".repeat(100_000))));
    assert!(protected(&format!("...auth.json{}", ".bak".repeat(253))));
    assert!(!protected(&format!("....auth.json{}", ".bak".repeat(253))));
    // 括号标记后接 copy 词的两层组合，kernel 与 Serena 同步命中
    // （Serena 样本见 mcp.rs）。
    for name in [
        "auth (1) copy.json",
        "auth (1) copy 2.json",
        "auth (1) - copy.json",
        "#auth (1) copy.json#",
        "secrets (1) copy.yaml",
        // issue #445：括号标记后接中文副本词的两层组合
        "auth (1) 副本.json",
        "auth (1) - 副本.json",
        "secrets (1) 副本.yaml",
    ] {
        assert!(protected(name), "{name}");
    }
    // 标记边界之外的普通文件 kernel 不拦截（Serena 同步不忽略，
    // 样本见 mcp.rs）。
    for name in [
        "oauth.json",
        "foo.git",
        "app.secrets",
        "x.npmrc",
        "my.vela.yaml",
        "company-credentials",
        "backup-auth.json",
    ] {
        assert!(!protected(name), "{name}");
        assert!(!hidden_from_model(name), "{name}");
    }
    // 已知取舍：括号标记粘连名/插进词中 kernel 仍命中，Serena
    // 模式无边界字符可锚定而不覆盖（见 protected_ignored_patterns
    // 注释），非真实副本命名形态。
    assert!(protected(" (1)auth.json"));
    assert!(protected("au (1)th.json"));
}

// --- PR #366 P2 回归测试：工具批次、kernel_items 重建、摘要禁工具与总超时 ---

#[derive(Clone)]
struct CapturedRequest {
    body: Value,
}

fn serve_sse(
    mut responder: impl FnMut(&CapturedRequest) -> String + Send + 'static,
) -> (String, Arc<std::sync::Mutex<Vec<CapturedRequest>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let captures = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = captures.clone();
    thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            let mut headers = Vec::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if request_line.is_empty() {
                    request_line = line.trim().to_owned();
                } else if line.trim().is_empty() {
                    break;
                } else {
                    headers.push(line.trim().to_owned());
                }
            }
            let len = headers
                .iter()
                .find(|header| header.to_ascii_lowercase().starts_with("content-length:"))
                .and_then(|header| {
                    header
                        .split_once(':')
                        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            let mut body = vec![0; len];
            if len > 0 {
                let _ = reader.read_exact(&mut body);
            }
            let captured = CapturedRequest {
                body: serde_json::from_slice(&body).unwrap_or(Value::Null),
            };
            let response = responder(&captured);
            sink.lock().unwrap().push(captured);
            let payload = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.len(),
                response
            );
            let _ = stream.write_all(payload.as_bytes());
            let _ = stream.flush();
        }
    });
    (format!("http://{addr}/v1/"), captures)
}

fn sse(lines: &[&str]) -> String {
    let mut response: String = lines
        .iter()
        .map(|line| format!("data: {line}\n\n"))
        .collect();
    response.push_str("data: [DONE]\n\n");
    response
}

fn tool_call_line(index: usize, name: &str, arguments: &str) -> String {
    json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": index,
                    "id": format!("call_{index}"),
                    "function": {"name": name, "arguments": arguments}
                }]
            }
        }]
    })
    .to_string()
}

fn provider_backend(base_url: String) -> backend::Backend {
    use crate::provider::{ModelInfo, Provider};
    backend::Backend::Provider {
        provider: Box::new(Provider {
            id: "testprov".into(),
            name: "Test".into(),
            base_url,
            wire_api: "openai_chat".into(),
            preset: None,
            api_key_configured: false,
            auth_header: None,
            extra_headers: Default::default(),
            extra_query: Default::default(),
            extra_body: Value::Null,
            send_reasoning: false,
            models: vec![ModelInfo {
                id: "test-model".into(),
                context_window: Some(32_000),
                max_output_tokens: Some(1024),
                price_input: None,
                price_output: None,
                price_cache_read: None,
            }],
            status: "verified".into(),
            reason: String::new(),
        }),
        model_id: "test-model".into(),
        api_key: None,
        control: Arc::default(),
    }
}

#[test]
fn summary_disables_tools_and_provider_timeout_is_enforced() -> Result<()> {
    let (base, captures) = serve_sse(|_| {
        sse(&[
            r#"{"choices":[{"delta":{"content":"Handoff summary"}}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":3}}"#,
        ])
    });
    let backend = provider_backend(base);
    with_turn(|turn| {
        let base = vec![
            Message {
                role: "system".into(),
                content: "sys".into(),
            },
            Message {
                role: "system".into(),
                content: "[]".into(),
            },
            Message {
                role: "system".into(),
                content: String::new(),
            },
            Message {
                role: "assistant".into(),
                content: "历史".into(),
            },
        ];
        let summary = turn.try_summary(&base, "摘要", &backend, &BudgetConfig::default())?;
        assert_eq!(summary, "Handoff summary");
        let captured = captures.lock().unwrap();
        assert!(
            captured[0].body.get("tools").is_none(),
            "摘要请求仍携带工具目录：{}",
            captured[0].body
        );
        assert!(captured[0].body["messages"]
            .as_array()
            .is_some_and(|messages| messages.iter().any(|message| message["content"]
                .as_str()
                .is_some_and(|text| text.contains("structured handoff")))));
        Ok(())
    })?;

    let (stall_base, _) = serve_sse(|_| {
        thread::sleep(Duration::from_secs(5));
        sse(&[])
    });
    let stall_backend = provider_backend(stall_base);
    let started = Instant::now();
    let error = stall_backend
        .generate(backend::GenerateOptions {
            cwd: Path::new("."),
            system: "sys",
            tools: "[]",
            agents: "",
            items: &[history::KernelItem::User { text: "hi".into() }],
            dynamic: None,
            chunk: &mut |_| Ok(()),
            reasoning: &mut |_| Ok(()),
            idle: &mut || Ok(()),
            timeout: Duration::from_millis(300),
            no_tools: true,
        })
        .unwrap_err();
    assert!(error.to_string().contains("模型响应超时"), "{error}");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "总超时未生效：{:?}",
        started.elapsed()
    );
    Ok(())
}

#[test]
fn tool_batch_prechecks_call_limit_before_dispatch() -> Result<()> {
    let mut lines: Vec<String> = (0..33)
        .map(|index| tool_call_line(index, "read_file", r#"{"path":"README.md"}"#))
        .collect();
    lines.push(r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#.into());
    lines.push(r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":3}}"#.into());
    let (base, _) = serve_sse({
        let lines = lines.clone();
        move |_| sse(&lines.iter().map(String::as_str).collect::<Vec<_>>())
    });
    let backend = provider_backend(base);
    with_turn(|turn| {
        let error = turn.run("批量超限", Some(&backend)).unwrap_err();
        assert!(
            error.to_string().contains("达到单轮工具调用上限"),
            "{error}"
        );
        assert!(
            turn.core
                .events(turn.task, 0)?
                .iter()
                .all(|event| event.kind != "tool.call"),
            "整批预检失败时不应执行任何工具"
        );
        Ok(())
    })
}

#[test]
fn tool_batch_mid_failure_persists_executed_items() -> Result<()> {
    let failed_lines = vec![
        tool_call_line(0, "read_file", r#"{"path":"README.md"}"#),
        tool_call_line(
            1,
            "write_file",
            r#"{"path":"../escape.txt","content":"bad"}"#,
        ),
        r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#.into(),
        r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":3}}"#.into(),
    ];
    let final_lines = vec![
        r#"{"choices":[{"delta":{"content":"完成"}}]}"#.into(),
        r#"{"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":2}}"#.into(),
    ];
    let (base, _) = serve_sse({
        let failed_lines = failed_lines.clone();
        let final_lines = final_lines.clone();
        move |request| {
            let has_tool_result = request.body["messages"]
                .as_array()
                .is_some_and(|messages| messages.iter().any(|message| message["role"] == "tool"));
            let lines = if has_tool_result {
                &final_lines
            } else {
                &failed_lines
            };
            sse(&lines.iter().map(String::as_str).collect::<Vec<_>>())
        }
    });
    let backend = provider_backend(base);
    with_turn(|turn| {
        turn.run("批次中途失败", Some(&backend))?;
        assert_pairs(
            &turn.core.events(turn.task, 0)?,
            turn.turn,
            &["completed", "failed"],
        );
        let items = history::load_items(turn.core, turn.task)?;
        assert_eq!(items.len(), 5, "{items:?}");
        assert!(matches!(&items[0], history::KernelItem::User { text } if text == "批次中途失败"));
        match &items[1] {
            history::KernelItem::Assistant { tool_calls, .. } => {
                assert_eq!(tool_calls.len(), 2);
                assert_eq!(tool_calls[0].fn_name, "read_file");
                assert_eq!(tool_calls[1].fn_name, "write_file");
            }
            other => panic!("缺少助手工具调用项：{other:?}"),
        }
        assert!(
            matches!(&items[2], history::KernelItem::Tool { content, .. } if content.contains("base")),
            "已执行工具结果未落库：{:?}",
            items[2]
        );
        assert!(
            matches!(&items[3], history::KernelItem::Tool { call_id, content, .. } if call_id == "call_1" && content.contains("error")),
            "失败工具未落库：{:?}",
            items[3]
        );
        assert!(matches!(&items[4], history::KernelItem::Assistant { text, .. } if text == "完成"));
        Ok(())
    })
}

#[test]
fn kernel_items_rebuilds_structured_round_trip_and_stays_balanced() -> Result<()> {
    let tool_lines = vec![
        tool_call_line(0, "read_file", r#"{"path":"README.md"}"#),
        r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#.into(),
        r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":3}}"#.into(),
    ];
    let final_lines = vec![
        r#"{"choices":[{"delta":{"content":"完成"}}]}"#.into(),
        r#"{"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":2}}"#.into(),
    ];
    let (base, captures) = serve_sse({
        let tool_lines = tool_lines.clone();
        let final_lines = final_lines.clone();
        move |request| {
            let has_tool_result = request.body["messages"]
                .as_array()
                .is_some_and(|messages| messages.iter().any(|message| message["role"] == "tool"));
            let lines = if has_tool_result {
                &final_lines
            } else {
                &tool_lines
            };
            sse(&lines.iter().map(String::as_str).collect::<Vec<_>>())
        }
    });
    let backend = provider_backend(base);
    with_turn(|turn| {
        turn.run("结构化", Some(&backend))?;
        let items = history::load_items(turn.core, turn.task)?;
        assert_eq!(items.len(), 4, "{items:?}");
        assert!(matches!(&items[0], history::KernelItem::User { text } if text == "结构化"));
        assert!(
            matches!(&items[1], history::KernelItem::Assistant { tool_calls, .. } if tool_calls.len() == 1)
        );
        assert!(
            matches!(&items[2], history::KernelItem::Tool { content, .. } if content.contains("base"))
        );
        assert!(matches!(&items[3], history::KernelItem::Assistant { text, .. } if text == "完成"));
        let captured = captures.lock().unwrap();
        assert_eq!(captured.len(), 2);
        assert!(
            captured[1].body["messages"]
                .as_array()
                .is_some_and(|messages| messages.iter().any(|message| message["role"] == "tool")),
            "第二轮未从 kernel_items 重建结构化工具往返：{}",
            captured[1].body
        );
        drop(captured);

        // 本地命令轮次写入配对的 User/Assistant，不做只增不减的半截记录。
        turn.run("/status", None)?;
        let items = history::load_items(turn.core, turn.task)?;
        assert_eq!(items.len(), 6, "{items:?}");
        assert!(matches!(&items[4], history::KernelItem::User { text } if text == "/status"));
        assert!(
            matches!(&items[5], history::KernelItem::Assistant { text, .. } if text.starts_with("status "))
        );
        assert_eq!(turn.items()?.len(), 6);

        // 手动压缩同样清空 kernel_items，仅保留本轮配对项。
        turn.run("/compact", None)?;
        let items = history::load_items(turn.core, turn.task)?;
        assert_eq!(items.len(), 2, "{items:?}");
        assert!(matches!(&items[0], history::KernelItem::User { text } if text == "/compact"));
        assert!(
            matches!(&items[1], history::KernelItem::Assistant { text, .. } if text.starts_with("compact "))
        );
        Ok(())
    })
}

// issue #475：Bot「仅讨论」权限此前只落库不消费，discuss 与 ask
// 行为一致。以下三测覆盖派发层、审批层与裁决层的强制拒绝。
fn with_bot_turn(
    permission: &str,
    test: impl FnOnce(&Turn<'_>, &crate::Bot) -> Result<()>,
) -> Result<()> {
    let home = tempfile::tempdir()?;
    let work = tempfile::tempdir()?;
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("DiscussBot", "讨论", None, permission)?;
    let task = core.bot_chat(&bot.id, &repo)?;
    let cwd = core.task(&task)?.path;
    let turn = crate::id();
    core.active()?.insert(
        task.clone(),
        crate::Active {
            turn: turn.clone(),
            ..Default::default()
        },
    );
    test(
        &Turn {
            core: &core,
            task: &task,
            turn: &turn,
            cwd: &cwd,
            control: None,
        },
        &bot,
    )
}

#[test]
fn discuss_bot_write_tools_denied_read_tools_allowed() -> Result<()> {
    with_bot_turn("discuss", |turn, _bot| {
        let core = turn.core;
        // 写类工具在派发层直接拒绝：写文件、产品工具、记忆建议、
        // 建任务、MCP 调用都不出审批卡，规则名与原因透传。
        for (name, args) in [
            ("write_file", json!({"path":"note.txt","content":"hello"})),
            ("vela_create", json!({"title":"新任务"})),
            ("memory_suggest", json!({"text":"记住这件事"})),
            ("mcp_call", json!({"server":"s","tool":"t","arguments":{}})),
            ("vela_policy_ops", json!({"action":"policies"})),
        ] {
            let error = turn.tool(name, &args).unwrap_err().to_string();
            assert!(error.contains("BOT_DISCUSS_READONLY"), "{name}: {error}");
            assert!(error.contains("仅讨论"), "{name}: {error}");
        }
        assert!(!turn.cwd.join("note.txt").exists());
        let events = core.events(turn.task, 0)?;
        assert!(
            events
                .iter()
                .all(|event| event.kind != "permission.request"),
            "discuss 写工具不应出审批卡"
        );
        assert!(events.iter().any(|event| {
            event.kind == "tool.result" && event.data["denial"]["rule"] == "BOT_DISCUSS_READONLY"
        }));

        // 只读工具正常：文件读取与跨任务只读披露（走普通审批）。
        std::fs::write(turn.cwd.join("note.txt"), "hello")?;
        assert_eq!(
            turn.tool("read_file", &json!({"path":"note.txt"}))?["text"],
            "hello"
        );
        let listed = pending_call(turn, "vela_tasks", &json!({}), |request, _data| {
            core.decide(request, "allow_once")
        })?;
        assert!(listed["tasks"].is_array());

        // 审批层兜底非内核入口（ACP edit / MCP）：即使有全局
        // Allow 策略也直接拒绝，规则名落 permission.decision。
        core.set_policy("acp:edit:*", "Allow", "允许编辑")?;
        let answer = core.request_approval(
            turn.task,
            Some(turn.turn),
            "discuss-edit",
            "acp:edit:note.txt",
            true,
        )?;
        assert_eq!(answer.blocking_recv().as_deref(), Ok("deny"));
        let decision = core
            .events(turn.task, 0)?
            .into_iter()
            .find(|event| {
                event.kind == "permission.decision" && event.data["reqId"] == "discuss-edit"
            })
            .expect("缺少 permission.decision");
        assert_eq!(decision.data["rule"], "BOT_DISCUSS_READONLY");
        assert!(decision.data["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("仅讨论")));

        // 只读审批（ACP read）不受影响，仍可批准。
        let answer = core.request_approval(
            turn.task,
            Some(turn.turn),
            "discuss-read",
            "acp:read:note.txt",
            false,
        )?;
        core.decide("discuss-read", "allow_once")?;
        assert_eq!(answer.blocking_recv().as_deref(), Ok("allow_once"));
        Ok(())
    })
}

#[test]
fn ask_bot_unaffected_and_session_grant_cannot_bypass_discuss() -> Result<()> {
    with_bot_turn("ask", |turn, bot| {
        let core = turn.core;
        // ask：写文件走普通审批，会话授权后同内容免审续写。
        let args = json!({"path":"note.txt","content":"hello"});
        pending_call(turn, "write_file", &args, |request, _data| {
            core.decide(request, "allow_session")
        })?;
        assert_eq!(std::fs::read_to_string(turn.cwd.join("note.txt"))?, "hello");
        turn.tool("write_file", &args)?;
        assert_eq!(grants(core)?, 1);

        // 改成仅讨论后，既有会话授权不能绕过：派发层与审批层
        // 都拒绝同一写操作。
        core.bot_update(&bot.id, &bot.name, &bot.role, None, "discuss", true)?;
        let error = turn.tool("write_file", &args).unwrap_err().to_string();
        assert!(error.contains("BOT_DISCUSS_READONLY"), "{error}");
        let answer = core.request_approval(
            turn.task,
            Some(turn.turn),
            "discuss-grant",
            "kernel:write_file:note.txt",
            true,
        )?;
        assert_eq!(answer.blocking_recv().as_deref(), Ok("deny"));

        // 改回 ask 后恢复普通审批/授权行为。
        core.bot_update(&bot.id, &bot.name, &bot.role, None, "ask", true)?;
        turn.tool("write_file", &args)?;
        Ok(())
    })
}

#[test]
fn pending_write_approval_denied_after_bot_switches_to_discuss() -> Result<()> {
    with_bot_turn("ask", |turn, bot| {
        let core = turn.core;
        let answer = core.request_approval(
            turn.task,
            Some(turn.turn),
            "pending-write",
            "kernel:write_file:note.txt",
            true,
        )?;
        // 审批卡已出时改成仅讨论：批准与会话授权都强制拒绝，
        // 不落会话授权。
        core.bot_update(&bot.id, &bot.name, &bot.role, None, "discuss", true)?;
        core.decide("pending-write", "allow_session")?;
        assert_eq!(answer.blocking_recv().as_deref(), Ok("deny"));
        assert_eq!(grants(core)?, 0);
        let decision = core
            .events(turn.task, 0)?
            .into_iter()
            .find(|event| {
                event.kind == "permission.decision" && event.data["reqId"] == "pending-write"
            })
            .expect("缺少 permission.decision");
        assert_eq!(decision.data["rule"], "BOT_DISCUSS_READONLY");

        // 只读待审不受影响。
        let answer = core.request_approval(
            turn.task,
            Some(turn.turn),
            "pending-read",
            "acp:read:note.txt",
            false,
        )?;
        core.decide("pending-read", "allow_once")?;
        assert_eq!(answer.blocking_recv().as_deref(), Ok("allow_once"));
        Ok(())
    })
}
