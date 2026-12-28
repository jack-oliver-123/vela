use super::*;
// issue #105：重启恢复不得把已结算的 NEEDS_YOU（验收失败等
// 等用户处理的停点）翻为 READY_FOR_REVIEW，否则 evidence
// repair 入口失效；等待批准的 NEEDS_YOU 与 WORKING 仍按中断恢复。
#[test]
fn reopen_keeps_settled_needs_you_but_recovers_pending_approval() {
    let home = tempfile::tempdir().unwrap();
    let core = Core::open(home.path().to_path_buf()).unwrap();
    {
        let db = core.db().unwrap();
        db.execute(
            "INSERT INTO repositories(id,name,root_path,env_kind,created_at) VALUES('r1','repo','C:/repo','windows',0)",
            [],
        )
        .unwrap();
        for (task, state) in [
            ("verify-failed", "NEEDS_YOU"),
            ("awaiting-approval", "NEEDS_YOU"),
            ("working", "WORKING"),
        ] {
            db.execute(
                "INSERT INTO tasks(id,repo_id,mode,exec_mode,sandbox_tier,engine_id,title,branch_name,base_ref,worktree_path,state,unread_attention,created_at,updated_at) VALUES(?1,'r1','vela','worktree','workspaceWrite','mock',?1,'vela/task','origin/main','wt',?2,1,0,0)",
                params![task, state],
            )
            .unwrap();
            db.execute(
                "INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES('session-'||?1,?1,'mock',0)",
                [task],
            )
            .unwrap();
        }
    }
    // 验收失败停点：有失败结果与一条未派出排队追问，无待审审批。
    core.event(
        "verify-failed",
        "verify.result",
        json!({"runId":"run-1","status":"failed"}),
    )
    .unwrap();
    core.event(
        "verify-failed",
        "prompt.queued",
        json!({"queueId":"q1","text":"稍后处理"}),
    )
    .unwrap();
    // 等待批准停点：有未裁决的审批请求。
    core.event(
        "awaiting-approval",
        "permission.request",
        json!({"reqId":"req-1","target":"demo.txt"}),
    )
    .unwrap();
    drop(core);

    let reopened = Core::open(home.path().to_path_buf()).unwrap();
    let failed = reopened.task("verify-failed").unwrap();
    assert_eq!(failed.state, "NEEDS_YOU", "验收失败停点重启后必须保留");
    let events = reopened.events("verify-failed", 0).unwrap();
    assert!(
        !events
            .iter()
            .any(|event| event.kind == "message.delta"
                || event.data["nextState"] == "READY_FOR_REVIEW"),
        "已结算 NEEDS_YOU 不得发中断消息或翻状态：{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|event| event.kind == "prompt.cancelled" && event.data["queueId"] == "q1"),
        "未派出排队追问仍须结算：{events:?}"
    );

    assert_eq!(
        reopened.task("awaiting-approval").unwrap().state,
        "READY_FOR_REVIEW",
        "等待批准的 NEEDS_YOU 等待方已退出，仍按中断恢复"
    );
    let events = reopened.events("awaiting-approval", 0).unwrap();
    assert!(events.iter().any(|event| {
        event.kind == "permission.decision"
            && event.data["reqId"] == "req-1"
            && event.data["decision"] == "deny"
    }));
    assert_eq!(reopened.task("working").unwrap().state, "READY_FOR_REVIEW");
}
