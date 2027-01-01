use super::{catalog::port_open, *};
use anyhow::{bail, ensure, Context};
use std::{
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};
use std::{
    process::Command,
    time::{Duration, Instant},
};
use workspace::git;

pub(super) fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        // Child stdout would split libtest's per-test status lines in CI.
        let output = Command::new("git")
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Vela"]);
    git(&["config", "user.email", "vela@localhost"]);
    fs::write(dir.path().join("README.md"), "base\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "base"]);
    dir
}

fn wait(core: &Core, task: &str) -> Task {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let current = core.task(task).unwrap();
        if current.state == "READY_FOR_REVIEW" {
            return current;
        }
        assert!(Instant::now() < deadline, "任务未完成：{}", current.state);
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_event(core: &Core, task: &str, kind: &str) -> Event {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut cursor = 0;
    loop {
        for event in core.events(task, cursor).unwrap() {
            cursor = event.seq;
            if event.kind == kind && (kind != "message.delta" || event.data["role"] == "agent") {
                return event;
            }
        }
        assert!(Instant::now() < deadline, "{task} 未出现 {kind}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_event_after(core: &Core, task: &str, cursor: i64, kind: &str) -> Event {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(event) = core
            .events(task, cursor)
            .unwrap()
            .into_iter()
            .find(|event| event.kind == kind)
        {
            return event;
        }
        assert!(Instant::now() < deadline, "{task} 未出现 {kind}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn mcp_request(core: &Arc<Core>, task: &str, text: &str) -> Result<String> {
    let started = Instant::now();
    let PromptDispatchResult::PendingApproval {
        req_id,
        rule,
        reason,
    } = core.prompt_from_mcp(task, text)?
    else {
        bail!("应返回待审")
    };
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(rule, "MCP_PROMPT_APPROVAL");
    assert!(!reason.is_empty());
    assert_eq!(core.task(task)?.state, "NEEDS_YOU");
    let event = core
        .events(task, 0)?
        .into_iter()
        .rev()
        .find(|event| event.kind == "permission.request")
        .context("缺少审批事件")?;
    assert_eq!(event.data["target"], format!("mcp:prompt_send:{task}"));
    assert!(event.data.get("text").is_none());
    // 指令文本只驻内存供审批卡展示，事件只带哈希/大小（issue #95）。
    assert_eq!(event.data["allowSessionOption"], false);
    assert_eq!(event.data["detail"]["kind"], "prompt");
    assert_eq!(event.data["detail"]["bytes"], text.len());
    assert!(event.data["detail"].get("preview").is_none());
    assert!(!event.data.to_string().contains(text));
    let pending = core.pending_approval(task)?.context("缺少待审项")?;
    assert_eq!(pending.request, req_id);
    assert!(!pending.session);
    assert_eq!(
        pending.detail.as_ref().unwrap()["preview"].as_str(),
        Some(text)
    );
    Ok(req_id)
}

#[test]
fn mcp_prompt_always_asks_and_respects_global_policies() -> Result<()> {
    let home = tempfile::tempdir()?;
    let repo = repo();
    let core = Core::open(home.path().into())?;
    let task = core.create(&core.register(repo.path())?, "首轮", false)?;
    assert_eq!(core.task(&task)?.state, "WORKING");
    assert!(!core.active()?.contains_key(&task));
    let policies = core.policies()?;
    // 旧版裸 target 会话授权不能让外部指令免审（issue #95）。
    let target = format!("mcp:prompt_send:{task}");
    core.db()?.execute(
        "INSERT INTO session_grants(id,session_id,action_pattern,granted_at) VALUES(?1,'session-'||?2,?3,?4)",
        params![id(), task, target, now()],
    )?;
    for text in ["第一条外部指令", "第二条外部指令"] {
        let request = mcp_request(&core, &task, text)?;
        let cursor = core.events(&task, 0)?.last().unwrap().seq;
        assert!(core.prompt_from_mcp(&task, "不可重复").is_err());
        assert!(core.events(&task, cursor)?.is_empty());
        {
            let _guard = core.workspace_lock()?;
            // 不提供会话授权，尝试会话允许被拒且待审项保留。
            assert!(core.decide(&request, "allow_session").is_err());
            core.decide(&request, "allow_once")?;
            assert!(core.active()?[&task].work.is_none());
            assert!(core.active_turn(&task).is_none());
            assert!(core
                .request_approval(&task, None, "other", "test", true)
                .is_err());
        }
        let event = wait_event_after(&core, &task, cursor, "message.delta");
        assert_eq!(event.data["chunk"], text);
        wait(&core, &task);
        assert_eq!(core.policies()?, policies);
    }
    core.set_policy(&target, "Allow", "允许")?;
    let deny = core.set_policy("mcp:*", "Deny", "禁止派发")?;
    let cursor = core.events(&task, 0)?.last().unwrap().seq;
    assert!(matches!(core.prompt_from_mcp(&task, "禁用")?,
        PromptDispatchResult::Denied {rule,reason} if rule == deny && reason == "禁止派发"));
    assert!(core.events(&task, cursor)?.is_empty());
    assert_eq!(core.task(&task)?.state, "READY_FOR_REVIEW");
    core.remove_policy(&deny)?;
    assert!(matches!(
        core.prompt_from_mcp(&task, "显式允许")?,
        PromptDispatchResult::Dispatched { .. }
    ));
    wait(&core, &task);
    Ok(())
}

#[test]
fn events_page_is_bounded_and_pages_by_cursor() -> Result<()> {
    // Issue #143: the desktop events operation must never return a
    // task's whole history in one reply, whatever limit is asked for.
    let home = tempfile::tempdir()?;
    let repo = repo();
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(repo.path())?;
    let task = core.create(&repo_id, "分页", false)?;
    for index in 0..3 {
        append(
            &*core.db()?,
            &task,
            "message.delta",
            json!({"role": "agent", "chunk": index}),
        )?;
    }
    let first = core.events_page(&task, 0, 2)?;
    assert_eq!(first.len(), 2);
    let rest = core.events_page(&task, first[1].seq, 2)?;
    assert_eq!(rest.len(), 1);
    assert!(rest[0].seq > first[1].seq);
    let tail = core.events_tail(&task, 0, 2)?;
    assert_eq!(tail.len(), 2);
    assert_eq!(tail[0].seq, first[1].seq);
    assert_eq!(tail[1].seq, rest[0].seq);
    assert_eq!(core.events_tail(&task, tail[0].seq, 2)?.len(), 1);
    assert!(core.events_tail(&task, tail[1].seq, 2)?.is_empty());
    assert_eq!(core.events_tail(&task, 0, -1)?.len(), 1);
    // Non-positive and oversized limits clamp instead of unbounding.
    assert_eq!(core.events_page(&task, 0, 0)?.len(), 1);
    assert_eq!(core.events_page(&task, 0, i64::MAX)?.len(), 3);
    Ok(())
}

#[test]
fn mcp_idle_state_after_denial_timeout_stop_and_restart() -> Result<()> {
    let home = tempfile::tempdir()?;
    let repo = repo();
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(repo.path())?;
    let task = core.create(&repo_id, "回退", false)?;
    let deny = core.set_policy("mcp:*", "Deny", "禁止")?;
    assert!(matches!(
        core.prompt_from_mcp(&task, "禁止")?,
        PromptDispatchResult::Denied { .. }
    ));
    assert_eq!(core.task(&task)?.state, "WORKING");
    assert!(core.events(&task, 0)?.is_empty());
    core.remove_policy(&deny)?;
    for initial in ["WORKING", "READY_FOR_REVIEW"] {
        for action in ["deny", "recheck", "timeout", "stop"] {
            core.state(&task, initial, "测试初始态")?;
            let cursor = core.events(&task, 0)?.last().unwrap().seq;
            if action == "timeout" {
                core.prompt_with_deadline(&task, "保密", Duration::from_millis(20))?;
                let _guard = core.workspace_lock()?;
                wait(&core, &task);
            } else {
                let request = mcp_request(&core, &task, "保密")?;
                match action {
                    "deny" => core.decide(&request, "deny")?,
                    "stop" => core.stop(&task)?,
                    _ => {
                        let policy = core.set_policy("mcp:*", "Deny", "重查")?;
                        core.decide(&request, "allow_once")?;
                        core.remove_policy(&policy)?;
                    }
                }
                assert!(core.decide(&request, "allow_once").is_err());
            }
            assert_eq!(core.task(&task)?.state, "READY_FOR_REVIEW");
            assert!(!core.active()?.contains_key(&task));
            let events = core.events(&task, cursor)?;
            assert!(!events
                .iter()
                .any(|event| event.data["nextState"] == "WORKING"
                    || event.data.to_string().contains("保密")));
            let decisions = events
                .iter()
                .filter(|event| event.kind == "permission.decision")
                .collect::<Vec<_>>();
            assert_eq!(decisions.len(), 1);
            assert_eq!(decisions[0].data["decision"], "deny");
            if action == "timeout" {
                assert_eq!(decisions[0].data["decidedBy"], "timeout");
            }
        }
    }
    let request = mcp_request(&core, &task, "禁止重放")?;
    drop(core);
    let reopened = Core::open(home.path().into())?;
    assert_eq!(reopened.task(&task)?.state, "READY_FOR_REVIEW");
    let events = reopened.events(&task, 0)?;
    assert!(events
        .iter()
        .any(|event| { event.data["reqId"] == request && event.data["decision"] == "deny" }));
    assert!(!events.iter().any(|event| event.data["role"] == "user"));
    Ok(())
}

#[test]
fn mcp_checks_slot_active_and_revalidates_after_approval() -> Result<()> {
    let home = tempfile::tempdir()?;
    let repo = repo();
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let task = core.create(&repo_id, "校验", true)?;
    assert!(core.prompt_from_mcp(&task, "   ").is_err());
    assert!(core.prompt_from_mcp("missing", "无任务").is_err());
    core.sleep(&task)?;
    let cursor = core.events(&task, 0)?.last().unwrap().seq;
    assert!(core.prompt_from_mcp(&task, "休眠").is_err());
    assert!(core.events(&task, cursor)?.is_empty());
    core.wake(&task)?;
    core.prompt(&task, &"持续输出".repeat(180))?;
    assert!(core.prompt_from_mcp(&task, "运行中").is_err());
    core.stop(&task)?;
    let request = mcp_request(&core, &task, "不应派发")?;
    core.db()?
        .execute("UPDATE tasks SET slot=NULL WHERE id=?", [&task])?;
    core.decide(&request, "allow_once")?;
    wait(&core, &task);
    let events = core.events(&task, 0)?;
    assert!(events.iter().any(|event| event.data["role"] == "system"
        && event.data["chunk"].to_string().contains("派发失败")));
    assert!(!events.iter().any(|event| event.data["chunk"] == "不应派发"));
    assert!(!core.active()?.contains_key(&task));
    Ok(())
}

#[test]
fn streaming_steer_stays_in_the_current_turn_and_waits_for_agent_ack() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let task = core.create(&repo_id, "插话", false).unwrap();
    core.prompt(&task, &"持续输出".repeat(180)).unwrap();
    let first = wait_event(&core, &task, "message.delta");
    core.queue(&task, "下一轮").unwrap();
    core.steer(&task, "只限本轮").unwrap();
    wait(&core, &task);
    let events = core.events(&task, first.seq).unwrap();
    let next = events
        .iter()
        .position(|event| event.data["queued"] == true)
        .unwrap();
    let reply = |events: &[Event]| {
        events
            .iter()
            .filter(|event| event.data["role"] == "agent")
            .filter_map(|event| event.data["chunk"].as_str())
            .collect::<String>()
    };
    assert!(reply(&events[..next]).contains("收到插话：只限本轮"));
    assert!(!reply(&events[next..]).contains("只限本轮"));
    let request = events
        .iter()
        .find(|event| event.kind == "prompt.steer_requested")
        .unwrap();
    let ack = events
        .iter()
        .find(|event| event.kind == "prompt.steered")
        .unwrap();
    assert!(request.seq < ack.seq && ack.seq < events[next].seq);
    assert!(request.data["steerId"].is_string());
    assert_eq!(ack.data["steerId"], request.data["steerId"]);
    assert_eq!(ack.data["turnId"], first.data["turnId"]);
}

#[test]
fn local_prompt_uses_normalized_events_and_managed_tasks_require_trust_and_a_clean_tree() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let local = core.create(&repo_id, "local", false).unwrap();
    core.prompt(&local, "你好，Vela").unwrap();
    wait(&core, &local);
    let events = core.events(&local, 0).unwrap();
    assert!(events
        .iter()
        .any(|event| event.kind == "message.delta" && event.data["role"] == "user"));
    assert!(events
        .iter()
        .any(|event| event.kind == "message.delta" && event.data["role"] == "agent"));
    core.prompt(&local, "写文件").unwrap();
    let request = wait_event(&core, &local, "permission.request");
    core.queue(&local, "第一条").unwrap();
    core.queue(&local, "第二条").unwrap();
    core.steer(&local, "保留原文").unwrap();
    core.decide(request.data["reqId"].as_str().unwrap(), "deny")
        .unwrap();
    wait(&core, &local);
    let events = core.events(&local, request.seq).unwrap();
    let sent = events
        .iter()
        .filter(|event| event.data["queued"] == true)
        .map(|event| event.data["chunk"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(sent, ["第一条", "第二条"]);
    let reply: String = events
        .iter()
        .filter(|event| event.data["role"] == "agent")
        .filter_map(|event| event.data["chunk"].as_str())
        .collect();
    assert!(reply.contains("收到插话：保留原文"));
    assert!(
        core.create(&repo_id, "managed", true).is_err(),
        "未信任配置不得创建受管任务"
    );
    let (hash, _) = core.preview(&repo_id).unwrap();
    core.trust(&repo_id, &hash).unwrap();
    let managed = core.create(&repo_id, "managed", true).unwrap();
    let task = core.task(&managed).unwrap();
    assert!(task.path.starts_with(home.path().join("wt")));
    fs::write(task.path.join("dirty.txt"), "uncommitted\n").unwrap();
    assert!(core.archive(&managed).is_err(), "脏工作树必须保留");
    assert_eq!(core.task(&managed).unwrap().slot, task.slot);
    assert_eq!(core.task(&managed).unwrap().state, task.state);
    fs::remove_file(task.path.join("dirty.txt")).unwrap();
    core.archive(&managed).unwrap();
    assert!(!task.path.exists());
}

#[test]
fn archive_refuses_to_delete_ignored_local_files() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    fs::write(repo.path().join(".gitignore"), "*.log\nbuild/\n").unwrap();
    for args in [&["add", ".gitignore"][..], &["commit", "-m", "ignore"][..]] {
        let output = Command::new("git")
            .current_dir(repo.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?} failed");
    }
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let managed = core.create(&repo_id, "ignored", true).unwrap();
    let task = core.task(&managed).unwrap();
    fs::write(task.path.join("output.log"), "local output\n").unwrap();
    fs::create_dir_all(task.path.join("build")).unwrap();
    fs::write(task.path.join("build/artifact.bin"), "bin").unwrap();
    let error = core.archive(&managed).unwrap_err().to_string();
    assert!(error.contains("output.log"), "{error}");
    assert!(error.contains("build/"), "{error}");
    assert!(task.path.join("output.log").exists());
    assert!(task.path.join("build/artifact.bin").exists());
    assert_eq!(core.task(&managed).unwrap().slot, task.slot);
    assert_eq!(core.task(&managed).unwrap().state, task.state);
    fs::remove_file(task.path.join("output.log")).unwrap();
    fs::remove_dir_all(task.path.join("build")).unwrap();
    core.archive(&managed).unwrap();
    assert!(!task.path.exists());
}

#[test]
fn archive_refuses_to_delete_hidden_tracked_modifications() {
    // Issue #206: skip-worktree / assume-unchanged 修改不出现在
    // status 里，归档不得静默删除；标记但未改、以及 sparse 式
    // 缺失的文件不拦截。
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    for name in ["config.txt", "local.txt", "sparse.txt"] {
        fs::write(repo.path().join(name), "base\n").unwrap();
    }
    let git_in = |dir: &Path, args: &[&str]| {
        let output = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git_in(repo.path(), &["add", "."]);
    git_in(repo.path(), &["commit", "-m", "tracked"]);
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let managed = core.create(&repo_id, "hidden", true).unwrap();
    let task = core.task(&managed).unwrap();
    git_in(
        &task.path,
        &["update-index", "--skip-worktree", "config.txt"],
    );
    git_in(
        &task.path,
        &["update-index", "--assume-unchanged", "local.txt"],
    );
    git_in(
        &task.path,
        &["update-index", "--skip-worktree", "sparse.txt"],
    );
    fs::write(task.path.join("config.txt"), "local config\n").unwrap();
    fs::write(task.path.join("local.txt"), "local edit\n").unwrap();
    fs::remove_file(task.path.join("sparse.txt")).unwrap();
    let error = core.archive(&managed).unwrap_err().to_string();
    assert!(error.contains("config.txt"), "{error}");
    assert!(error.contains("local.txt"), "{error}");
    assert!(!error.contains("sparse.txt"), "{error}");
    assert_eq!(
        fs::read_to_string(task.path.join("config.txt")).unwrap(),
        "local config\n"
    );
    assert_eq!(
        fs::read_to_string(task.path.join("local.txt")).unwrap(),
        "local edit\n"
    );
    assert_eq!(core.task(&managed).unwrap().slot, task.slot);
    assert_eq!(core.task(&managed).unwrap().state, task.state);
    // 标记仍在但内容恢复与 index 一致后，归档不再拦截。
    fs::write(task.path.join("config.txt"), "base\n").unwrap();
    fs::write(task.path.join("local.txt"), "base\n").unwrap();
    core.archive(&managed).unwrap();
    assert!(!task.path.exists());
}

#[test]
fn failed_create_cleans_worktree_and_branch_after_prepare_copies_files() {
    // Issue #169: prepare 先复制未跟踪的 .env.local 再因源是
    // 目录失败，旧代码普通 `worktree remove` 必被拒绝、掩盖
    // 原始错误且分支从不删除。失败后不得留工作树与孤儿分支。
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    fs::write(
        repo.path().join(".vela.yaml"),
        "worktree:\n  copyFiles: [.env.local, adir]\n",
    )
    .unwrap();
    fs::write(repo.path().join(".env.local"), "secret\n").unwrap();
    fs::create_dir(repo.path().join("adir")).unwrap();
    fs::write(repo.path().join("adir/inner.txt"), "inner\n").unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let error = core.create(&repo_id, "创建失败", true).unwrap_err();
    assert!(
        format!("{error:#}").contains("仅支持复制普通文件"),
        "{error:#}"
    );
    assert!(core.tasks().unwrap().is_empty());
    let leftovers = fs::read_dir(home.path().join("wt"))
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(leftovers, 0, "失败创建不得残留工作树目录");
    let branches = Command::new("git")
        .current_dir(repo.path())
        .args(["branch", "--list", "vela/task-*"])
        .output()
        .unwrap();
    assert!(branches.status.success());
    assert!(
        String::from_utf8_lossy(&branches.stdout).trim().is_empty(),
        "失败创建不得残留孤儿分支：{}",
        String::from_utf8_lossy(&branches.stdout)
    );
}

#[test]
fn failed_create_cleans_worktree_and_branch_after_database_failure() {
    // Issue #169: prepare 已复制 .env.local 后 DB 写入失败，
    // 同样强制清理工作树并删除新建分支，原始错误保留。
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    fs::write(
        repo.path().join(".vela.yaml"),
        "worktree:\n  copyFiles: [.env.local]\n",
    )
    .unwrap();
    fs::write(repo.path().join(".env.local"), "secret\n").unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    core.db()
        .unwrap()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_create BEFORE INSERT ON tasks
             BEGIN SELECT RAISE(ABORT, 'create interrupted'); END;",
        )
        .unwrap();
    let error = core.create(&repo_id, "创建失败", true).unwrap_err();
    assert!(
        format!("{error:#}").contains("create interrupted"),
        "{error:#}"
    );
    assert!(core.tasks().unwrap().is_empty());
    let leftovers = fs::read_dir(home.path().join("wt"))
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(leftovers, 0, "失败创建不得残留工作树目录");
    let branches = Command::new("git")
        .current_dir(repo.path())
        .args(["branch", "--list", "vela/task-*"])
        .output()
        .unwrap();
    assert!(branches.status.success());
    assert!(
        String::from_utf8_lossy(&branches.stdout).trim().is_empty(),
        "失败创建不得残留孤儿分支：{}",
        String::from_utf8_lossy(&branches.stdout)
    );
}

#[test]
fn failed_create_cleanup_preserves_external_directory_and_advanced_branch() {
    // Issue #376: 预检与 add 非原子，外部可在窗口内抢建同名
    // 目录与分支并推进分支。清理不得按存在即删：目录与分支
    // 都保留，只报告残留。
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let root = repo.path();
    let base = git(root, &["rev-parse", "HEAD"]).unwrap();
    git(root, &["branch", "vela/task-deadbeef", &base]).unwrap();
    let tree = git(root, &["rev-parse", "HEAD^{tree}"]).unwrap();
    let advanced = git(root, &["commit-tree", &tree, "-p", &base, "-m", "external"]).unwrap();
    git(
        root,
        &["update-ref", "refs/heads/vela/task-deadbeef", &advanced],
    )
    .unwrap();
    let target = home.path().join("wt/deadbeef");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("keep.txt"), "external\n").unwrap();
    let failures = Core::cleanup_failed_create(root, &target, "vela/task-deadbeef", &base);
    assert_eq!(failures.len(), 2, "{failures:?}");
    assert_eq!(
        fs::read_to_string(target.join("keep.txt")).unwrap(),
        "external\n"
    );
    assert_eq!(
        git(root, &["rev-parse", "refs/heads/vela/task-deadbeef"]).unwrap(),
        advanced
    );
}

#[test]
fn failed_create_cleanup_preserves_external_registered_worktree() {
    // Issue #376: 路径已被登记为其他分支的工作树时，清理
    // 不得强制移除它。
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let root = repo.path();
    let base = git(root, &["rev-parse", "HEAD"]).unwrap();
    let target = home.path().join("wt/deadbeef");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    git(
        root,
        &[
            "worktree",
            "add",
            "-b",
            "external-branch",
            &target.to_string_lossy(),
            &base,
        ],
    )
    .unwrap();
    fs::write(target.join("keep.txt"), "external\n").unwrap();
    let failures = Core::cleanup_failed_create(root, &target, "vela/task-deadbeef", &base);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(
        fs::read_to_string(target.join("keep.txt")).unwrap(),
        "external\n"
    );
    assert_eq!(
        git(root, &["rev-parse", "refs/heads/external-branch"]).unwrap(),
        base
    );
}

#[test]
fn failed_create_cleanup_preserves_same_branch_registered_worktree_advanced() {
    // Issue #490: 外部以同名分支登记工作树并推进分支时，
    // 清理必须先核 oid 再决定删不删：旧顺序先 --force 删除
    // 工作树（含未提交文件），之后才发现 oid 不符。工作树、
    // 未提交文件与分支都必须保留，只报告残留。
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let root = repo.path();
    let base = git(root, &["rev-parse", "HEAD"]).unwrap();
    let target = home.path().join("wt/deadbeef");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    git(
        root,
        &[
            "worktree",
            "add",
            "-b",
            "vela/task-deadbeef",
            &target.to_string_lossy(),
            &base,
        ],
    )
    .unwrap();
    fs::write(target.join("committed.txt"), "external\n").unwrap();
    git(&target, &["add", "committed.txt"]).unwrap();
    git(&target, &["commit", "-m", "external"]).unwrap();
    let advanced = git(root, &["rev-parse", "refs/heads/vela/task-deadbeef"]).unwrap();
    assert_ne!(advanced, base);
    fs::write(target.join("keep.txt"), "uncommitted\n").unwrap();
    let failures = Core::cleanup_failed_create(root, &target, "vela/task-deadbeef", &base);
    assert_eq!(failures.len(), 2, "{failures:?}");
    assert_eq!(
        fs::read_to_string(target.join("keep.txt")).unwrap(),
        "uncommitted\n"
    );
    assert_eq!(
        fs::read_to_string(target.join("committed.txt")).unwrap(),
        "external\n"
    );
    assert_eq!(
        git(root, &["rev-parse", "refs/heads/vela/task-deadbeef"]).unwrap(),
        advanced
    );
    let list = git(root, &["worktree", "list", "--porcelain"]).unwrap();
    assert!(
        list.contains("branch refs/heads/vela/task-deadbeef"),
        "登记不得被移除：{list}"
    );
}

#[test]
fn failed_create_cleanup_removes_own_registered_worktree_and_branch() {
    // Issue #376 的所有权核对不得挡住正常清理：登记与分支
    // 均属本次创建时，工作树（含未跟踪文件）与分支照常删除。
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let root = repo.path();
    let base = git(root, &["rev-parse", "HEAD"]).unwrap();
    let target = home.path().join("wt/cafef00d");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    git(
        root,
        &[
            "worktree",
            "add",
            "-b",
            "vela/task-cafef00d",
            &target.to_string_lossy(),
            &base,
        ],
    )
    .unwrap();
    fs::write(target.join(".env.local"), "secret\n").unwrap();
    let failures = Core::cleanup_failed_create(root, &target, "vela/task-cafef00d", &base);
    assert!(failures.is_empty(), "{failures:?}");
    assert!(!target.exists());
    assert!(!workspace::local_branch_refs(root)
        .unwrap()
        .contains(&"refs/heads/vela/task-cafef00d".to_owned()));
}

#[test]
fn failed_create_cleanup_removes_own_registration_after_dir_deleted() {
    // PR #484 审核 P2：Windows 下 porcelain 输出正斜杠路径，
    // target 是反斜杠路径；目录已被删时 canonicalize 双双
    // 失败，词法比较必须归一化分隔符，否则自有登记匹配
    // 不上，清理静默漏报、登记成孤儿。
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let root = repo.path();
    let base = git(root, &["rev-parse", "HEAD"]).unwrap();
    let target = home.path().join("wt").join("cafef00d");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    git(
        root,
        &[
            "worktree",
            "add",
            "-b",
            "vela/task-cafef00d",
            &target.to_string_lossy(),
            &base,
        ],
    )
    .unwrap();
    fs::remove_dir_all(&target).unwrap();
    let failures = Core::cleanup_failed_create(root, &target, "vela/task-cafef00d", &base);
    assert!(
        failures.is_empty(),
        "target={} {failures:?}",
        target.display()
    );
    let list = git(root, &["worktree", "list", "--porcelain"]).unwrap();
    assert!(
        !list.contains("cafef00d"),
        "登记不得残留：target={} failures={failures:?}\n{list}",
        target.display()
    );
    assert!(!workspace::local_branch_refs(root)
        .unwrap()
        .contains(&"refs/heads/vela/task-cafef00d".to_owned()));
}

#[test]
fn failed_create_cleanup_preserves_residual_dir_with_dangling_git_file() {
    // PR #484 审核 P3：未登记残缺目录的 `.git` 回指不存在的
    // 登记时证明不了所有权，只报告、不删除。
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let root = repo.path();
    let base = git(root, &["rev-parse", "HEAD"]).unwrap();
    let target = home.path().join("wt").join("deadbeef");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("keep.txt"), "residual\n").unwrap();
    fs::write(
        target.join(".git"),
        format!(
            "gitdir: {}\n",
            root.join(".git")
                .join("worktrees")
                .join("ghost")
                .to_string_lossy()
        ),
    )
    .unwrap();
    let failures = Core::cleanup_failed_create(root, &target, "vela/task-deadbeef", &base);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(
        fs::read_to_string(target.join("keep.txt")).unwrap(),
        "residual\n"
    );
}

#[test]
fn failed_create_cleanup_reports_locked_worktree_and_keeps_branch() {
    // PR #484 审核 P2：自有登记被 lock 时首次 remove --force
    // 失败、删目录后重试仍失败，旧代码吞掉重试错误，再用
    // update-ref 把仍被残留登记检出的分支删掉，failures
    // 为空、留 HEAD 悬空的孤儿登记。清理必须报告失败，
    // 并保留分支与登记，不静默消失。
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let root = repo.path();
    let base = git(root, &["rev-parse", "HEAD"]).unwrap();
    let target = home.path().join("wt").join("cafef00d");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    git(
        root,
        &[
            "worktree",
            "add",
            "-b",
            "vela/task-cafef00d",
            &target.to_string_lossy(),
            &base,
        ],
    )
    .unwrap();
    git(root, &["worktree", "lock", &target.to_string_lossy()]).unwrap();
    let failures = Core::cleanup_failed_create(root, &target, "vela/task-cafef00d", &base);
    assert!(!failures.is_empty(), "锁定残留必须报告：{failures:?}");
    assert!(
        failures.iter().any(|failure| failure.contains("检出")),
        "应说明分支仍被检出而未删：{failures:?}"
    );
    assert!(!target.exists(), "残留目录兜底删除应已生效");
    assert_eq!(
        git(root, &["rev-parse", "refs/heads/vela/task-cafef00d"]).unwrap(),
        base,
        "分支不得被删到悬空"
    );
    let list = git(root, &["worktree", "list", "--porcelain"]).unwrap();
    assert!(
        list.contains("branch refs/heads/vela/task-cafef00d"),
        "登记不得静默消失：{list}"
    );
}

#[test]
fn failed_create_cleanup_keeps_branch_checked_out_elsewhere() {
    // PR #484 审核 P2：分支被外部工作树检出时，plumbing
    // 条件删除没有检出保护，清理不得把外部工作树的 HEAD
    // 删到悬空，只报告不删。
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let root = repo.path();
    let base = git(root, &["rev-parse", "HEAD"]).unwrap();
    let external = home.path().join("external-wt");
    git(
        root,
        &[
            "worktree",
            "add",
            "-b",
            "vela/task-deadbeef",
            &external.to_string_lossy(),
            &base,
        ],
    )
    .unwrap();
    fs::write(external.join("keep.txt"), "external\n").unwrap();
    let target = home.path().join("wt").join("deadbeef");
    let failures = Core::cleanup_failed_create(root, &target, "vela/task-deadbeef", &base);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(
        fs::read_to_string(external.join("keep.txt")).unwrap(),
        "external\n"
    );
    assert_eq!(
        git(root, &["rev-parse", "refs/heads/vela/task-deadbeef"]).unwrap(),
        base
    );
}

#[cfg(unix)]
#[test]
fn failed_create_cleanup_preserves_external_symlink_target() {
    // Issue #376: 残留路径是外部建的链接时，清理不得删链接
    // 本身，更不得触及链接目标。
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let root = repo.path();
    let base = git(root, &["rev-parse", "HEAD"]).unwrap();
    let external = home.path().join("external");
    fs::create_dir_all(&external).unwrap();
    fs::write(external.join("keep.txt"), "external\n").unwrap();
    let target = home.path().join("wt/deadbeef");
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&external, &target).unwrap();
    let failures = Core::cleanup_failed_create(root, &target, "vela/task-deadbeef", &base);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(target.symlink_metadata().is_ok());
    assert_eq!(
        fs::read_to_string(external.join("keep.txt")).unwrap(),
        "external\n"
    );
}

#[test]
fn archive_recovers_after_git_removal_and_sqlite_failure() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let first = core.create(&repo_id, "归档", true).unwrap();
    let second = core.create(&repo_id, "相邻", true).unwrap();
    let retry = core.create(&repo_id, "直接重试", true).unwrap();
    let replaced = core.create(&repo_id, "路径被复用", true).unwrap();
    let reused = core.task(&replaced).unwrap();
    let original = core.task(&first).unwrap();
    let neighbor = core.task(&second).unwrap();
    core.db()
        .unwrap()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_archive BEFORE UPDATE OF worktree_path ON tasks
             WHEN NEW.worktree_path IS NULL BEGIN SELECT RAISE(ABORT, 'archive interrupted'); END;",
        )
        .unwrap();
    let error = core.archive(&first).unwrap_err();
    assert!(error.to_string().contains("archive interrupted"));
    assert!(!original.path.exists());
    assert_eq!(core.task(&first).unwrap().slot, original.slot);
    assert!(core.archive(&retry).is_err());
    assert!(core.archive(&replaced).is_err());
    fs::create_dir(&reused.path).unwrap();
    fs::write(reused.path.join("keep.txt"), "other").unwrap();
    core.db()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_archive")
        .unwrap();
    core.archive(&retry).unwrap();
    drop(core);
    let core = Core::open(home.path().to_owned()).unwrap();
    assert_eq!(core.task(&replaced).unwrap().slot, reused.slot);
    assert_eq!(
        fs::read_to_string(reused.path.join("keep.txt")).unwrap(),
        "other"
    );
    assert!(core
        .events(&replaced, 0)
        .unwrap()
        .iter()
        .any(|event| event.kind == "worktree.archive_aborted"));
    assert!(!core.tasks().unwrap().iter().any(|task| task.id == first));
    assert!(neighbor.path.join("README.md").is_file());
    assert_eq!(core.task(&second).unwrap().slot, neighbor.slot);
    let replacement = core.create(&repo_id, "复用", true).unwrap();
    assert_eq!(core.task(&replacement).unwrap().slot, original.slot);
    drop(core);
    let core = Core::open(home.path().to_owned()).unwrap();
    let events = core.events(&first, 0).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.data["reason"] == "已归档")
            .count(),
        1
    );
    core.archive(&second).unwrap();
    core.archive(&replacement).unwrap();
}

#[test]
fn missing_worktree_without_archive_evidence_keeps_its_slot() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let key = core.create(&repo_id, "外部移除", true).unwrap();
    let task = core.task(&key).unwrap();
    git(
        repo.path(),
        &["worktree", "remove", &task.path.to_string_lossy()],
    )
    .unwrap();
    drop(core);
    let core = Core::open(home.path().to_owned()).unwrap();
    assert!(core.archive(&key).is_err());
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
}

/// 模拟归档在 Git 已移除目录后、数据库收尾前中断：
/// archive_started 已落、目录已消失、资源记录仍在。
fn interrupted_archive() -> (
    tempfile::TempDir,
    tempfile::TempDir,
    Arc<Core>,
    String,
    Task,
) {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let key = core.create(&repo_id, "归档中断", true).unwrap();
    let task = core.task(&key).unwrap();
    core.db()
        .unwrap()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_archive BEFORE UPDATE OF worktree_path ON tasks
             WHEN NEW.worktree_path IS NULL BEGIN SELECT RAISE(ABORT, 'archive interrupted'); END;",
        )
        .unwrap();
    assert!(core.archive(&key).is_err());
    assert!(!task.path.exists());
    core.db()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_archive")
        .unwrap();
    (home, repo, core, key, task)
}

fn move_task_branch(repo: &Path, task: &Task) -> String {
    fs::write(repo.join("moved.txt"), "moved\n").unwrap();
    git(repo, &["add", "."]).unwrap();
    git(repo, &["commit", "-m", "moved"]).unwrap();
    git(repo, &["branch", "-f", &task.branch, "HEAD"]).unwrap();
    git(repo, &["rev-parse", &task.branch]).unwrap()
}

#[test]
fn archive_recovery_mismatch_stops_retrying_and_manual_archive_forces_finish() {
    let (home, repo, core, key, task) = interrupted_archive();
    let moved = move_task_branch(repo.path(), &task);
    drop(core);
    // 目录已消失但分支已移动：恢复对账失败须落 aborted 停止自动
    // 重试，保留资源记录，不能每次启动重复同一失败。
    let core = Core::open(home.path().to_owned()).unwrap();
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
    let failures = |core: &Core| {
        core.events(&key, 0)
            .unwrap()
            .iter()
            .filter(|event| {
                event.kind == "message.delta"
                    && event.data["chunk"]
                        .as_str()
                        .is_some_and(|chunk| chunk.contains("归档恢复失败"))
            })
            .count()
    };
    assert_eq!(failures(&core), 1);
    assert!(core
        .events(&key, 0)
        .unwrap()
        .iter()
        .any(|event| event.kind == "worktree.archive_aborted"));
    drop(core);
    let core = Core::open(home.path().to_owned()).unwrap();
    assert_eq!(failures(&core), 1, "落了 aborted 后不得再次自动重试");
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
    // 启动恢复落的 aborted 不算手动警告（#315）：重启后第一次手动
    // 归档只展示原因警告并保留记录，第二次才确认强制收尾。
    let error = core.archive(&key).unwrap_err();
    assert!(
        format!("{error:#}").contains("再次归档将强制收尾"),
        "{error:#}"
    );
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
    // 只清资源记录，分支保留。
    core.archive(&key).unwrap();
    assert!(!core.tasks().unwrap().iter().any(|item| item.id == key));
    assert_eq!(
        git(repo.path(), &["rev-parse", &task.branch]).unwrap(),
        moved
    );
    assert!(!task.path.exists());
}

#[test]
fn manual_archive_warns_once_before_forcing_a_missing_worktree() {
    let (_home, repo, core, key, task) = interrupted_archive();
    let moved = move_task_branch(repo.path(), &task);
    // 第一次手动归档只警告并保留记录，第二次才强制收尾。
    let error = core.archive(&key).unwrap_err();
    assert!(
        format!("{error:#}").contains("再次归档将强制收尾"),
        "{error:#}"
    );
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
    // 警告绑定最近 archive_started 的 seq 与当时分支 head。
    let events = core.events(&key, 0).unwrap();
    let started = events
        .iter()
        .find(|event| event.kind == "worktree.archive_started")
        .unwrap();
    let warning = events.last().unwrap();
    assert_eq!(warning.kind, "worktree.archive_aborted");
    assert_eq!(warning.data["forceWarning"], json!(true));
    assert_eq!(warning.data["archiveStartedSeq"], json!(started.seq));
    assert_eq!(warning.data["mismatch"]["branchHead"], json!(moved));
    core.archive(&key).unwrap();
    assert!(!core.tasks().unwrap().iter().any(|item| item.id == key));
    assert_eq!(
        git(repo.path(), &["rev-parse", &task.branch]).unwrap(),
        moved
    );
}

#[test]
fn archive_force_warning_expires_when_the_branch_moves_again() {
    let (_home, repo, core, key, task) = interrupted_archive();
    move_task_branch(repo.path(), &task);
    // 第一次手动归档警告当时的不符状态。
    assert!(core.archive(&key).is_err());
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
    // 警告后分支再移动：旧确认针对的已不是当前状态，不得直接强制，
    // 必须重新警告；新警告后再次归档才强制收尾。
    fs::write(repo.path().join("moved-again.txt"), "moved again\n").unwrap();
    git(repo.path(), &["add", "."]).unwrap();
    git(repo.path(), &["commit", "-m", "moved again"]).unwrap();
    git(repo.path(), &["branch", "-f", &task.branch, "HEAD"]).unwrap();
    let moved = git(repo.path(), &["rev-parse", &task.branch]).unwrap();
    let error = core.archive(&key).unwrap_err();
    assert!(
        format!("{error:#}").contains("再次归档将强制收尾"),
        "{error:#}"
    );
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
    core.archive(&key).unwrap();
    assert!(!core.tasks().unwrap().iter().any(|item| item.id == key));
    assert_eq!(
        git(repo.path(), &["rev-parse", &task.branch]).unwrap(),
        moved
    );
}

#[test]
fn archive_force_warning_expires_after_any_intervening_event() {
    let (_home, repo, core, key, task) = interrupted_archive();
    move_task_branch(repo.path(), &task);
    assert!(core.archive(&key).is_err());
    // 警告之后任务又发生了其他事件（继续工作/状态变化等），旧警告
    // 失效：下一次手动归档重新警告而不是强制收尾。
    core.event(
        &key,
        "message.delta",
        json!({"role":"user", "chunk":"继续处理", "turnId":"later"}),
    )
    .unwrap();
    assert!(core.archive(&key).is_err());
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
    core.archive(&key).unwrap();
    assert!(!core.tasks().unwrap().iter().any(|item| item.id == key));
}

#[test]
fn archive_force_warning_is_bound_to_the_latest_archive_started() {
    let (_home, repo, core, key, task) = interrupted_archive();
    move_task_branch(repo.path(), &task);
    assert!(core.archive(&key).is_err());
    // 新的 archive_started（同一份证据内容）使旧警告绑定的 seq
    // 过期：即使不符状态没变，也必须重新警告。
    let evidence = core
        .events(&key, 0)
        .unwrap()
        .into_iter()
        .find(|event| event.kind == "worktree.archive_started")
        .unwrap()
        .data;
    core.event(&key, "worktree.archive_started", evidence)
        .unwrap();
    assert!(core.archive(&key).is_err());
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
    core.archive(&key).unwrap();
    assert!(!core.tasks().unwrap().iter().any(|item| item.id == key));
}

#[test]
fn legacy_archive_aborted_without_warning_fields_never_forces() {
    let (_home, repo, core, key, task) = interrupted_archive();
    move_task_branch(repo.path(), &task);
    // 旧版本落的 aborted 只有 worktreeMissing，没有警告绑定字段：
    // 按未警告处理（fail-closed），第一次手动归档只警告。
    core.event(
        &key,
        "worktree.archive_aborted",
        json!({"reason":"工作树目录已消失但对账不符", "worktreeMissing":true}),
    )
    .unwrap();
    assert!(core.archive(&key).is_err());
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
    core.archive(&key).unwrap();
    assert!(!core.tasks().unwrap().iter().any(|item| item.id == key));
}

#[test]
fn archive_force_warning_expires_when_the_directory_reappears() {
    let (_home, repo, core, key, task) = interrupted_archive();
    move_task_branch(repo.path(), &task);
    assert!(core.archive(&key).is_err());
    // 目录重现后归档尝试观察到它，旧警告失效；目录再消失时必须
    // 重新警告，不能凭旧确认直接强制收尾。
    fs::create_dir(&task.path).unwrap();
    assert!(core.archive(&key).is_err());
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
    fs::remove_dir(&task.path).unwrap();
    assert!(core.archive(&key).is_err());
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
    core.archive(&key).unwrap();
    assert!(!core.tasks().unwrap().iter().any(|item| item.id == key));
}

#[test]
fn missing_worktree_that_reconciles_archives_without_a_warning() {
    let (_home, _repo, core, key, _task) = interrupted_archive();
    // 对账通过的正常路径不变：直接收尾，不需要警告确认。
    core.archive(&key).unwrap();
    assert!(!core.tasks().unwrap().iter().any(|item| item.id == key));
    assert!(!core
        .events(&key, 0)
        .unwrap()
        .iter()
        .any(|event| event.data["forceWarning"] == json!(true)));
}

#[test]
fn archive_never_force_clears_a_recreated_worktree_directory() {
    let (home, _repo, core, key, task) = interrupted_archive();
    fs::create_dir(&task.path).unwrap();
    fs::write(task.path.join("keep.txt"), "other").unwrap();
    drop(core);
    let core = Core::open(home.path().to_owned()).unwrap();
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
    assert!(core.archive(&key).is_err());
    assert_eq!(core.task(&key).unwrap().slot, task.slot);
    assert_eq!(
        fs::read_to_string(task.path.join("keep.txt")).unwrap(),
        "other"
    );
}

#[test]
fn sleep_releases_the_slot_but_wake_rechecks_the_worktree_and_trust() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    fs::write(
        repo.path().join(".vela.yaml"),
        "version: 1\nisolation:\n  ports:\n    WEB_PORT: { base: 18512 }\n",
    )
    .unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let (hash, _) = core.preview(&repo_id).unwrap();
    core.trust(&repo_id, &hash).unwrap();
    let first = core.create(&repo_id, "first", true).unwrap();
    let second = core.create(&repo_id, "second", true).unwrap();
    let original = core.task(&first).unwrap();
    core.sleep(&first).unwrap();
    let sleeping = core.task(&first).unwrap();
    assert_eq!(sleeping.state, "SLEEPING_DONE");
    assert!(sleeping.path.exists());
    assert!(sleeping.ports.is_empty());
    assert!(sleeping.slot.is_none());
    assert!(core.prompt(&first, "休眠中").is_err());
    let third = core.create(&repo_id, "third", true).unwrap();
    assert_eq!(core.task(&third).unwrap().slot, original.slot);
    assert_eq!(core.task(&third).unwrap().ports, original.ports);
    assert!(core.sleep(&first).is_err());
    fs::write(sleeping.path.join("kept.txt"), "work\n").unwrap();
    core.wake(&first).unwrap();
    let woken = core.task(&first).unwrap();
    assert_eq!(woken.state, "READY_FOR_REVIEW");
    assert!(woken.path.join("kept.txt").exists());
    assert!(woken.slot.is_some());
    let slots = core.tasks().unwrap();
    assert_eq!(
        slots.iter().filter(|task| task.slot == woken.slot).count(),
        1
    );
    core.sleep(&first).unwrap();
    git(&sleeping.path, &["checkout", "--detach"]).unwrap();
    assert!(core.wake(&first).is_err(), "分支变化后不得唤醒");
    assert!(core.task(&first).unwrap().slot.is_none());
    git(&sleeping.path, &["checkout", &sleeping.branch]).unwrap();
    fs::write(repo.path().join(".vela.yaml"), "version: 1\n").unwrap();
    assert!(core.wake(&first).is_err(), "配置变化后不得唤醒");
    assert!(core.task(&second).unwrap().slot.is_some());
}

#[test]
fn stop_joins_verification_before_releasing_the_worktree() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    fs::write(repo.path().join(".vela.yaml"), "verify:\n  fast:\n    - name: wait\n      run: 'echo started>running.txt & ping -n 12 127.0.0.1 >nul'\n    - name: forbidden\n      run: 'echo not-run'\n").unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let (hash, _) = core.preview(&repo_id).unwrap();
    core.trust(&repo_id, &hash).unwrap();
    let key = core.create(&repo_id, "停止验收", true).unwrap();
    let marker = core.task(&key).unwrap().path.join("running.txt");
    let worker = core.clone();
    let job = key.clone();
    let execution = std::thread::spawn(move || verify(worker, job, "fast".into()));
    let deadline = Instant::now() + Duration::from_secs(8);
    while !marker.exists() {
        assert!(
            Instant::now() < deadline && !execution.is_finished(),
            "验收未启动"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(core.queue(&key, "禁止排队").is_err());
    core.stop(&key).unwrap();
    assert_eq!(core.task(&key).unwrap().state, "READY_FOR_REVIEW");
    let events = core.events(&key, 0).unwrap();
    assert!(events
        .iter()
        .any(|event| event.data["status"] == "cancelled"));
    assert!(!events
        .iter()
        .any(|event| event.data["stepName"] == "forbidden"));
    fs::remove_file(marker).unwrap();
    core.archive(&key).unwrap();
    execution.join().unwrap().unwrap();
}

#[test]
fn verify_uses_task_environment_and_drains_large_output_from_both_pipes() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    fs::write(repo.path().join(".vela.yaml"), r#"version: 1
isolation:
  ports:
    TEST_PORT: { base: 24040 }
  env:
    TEST_LABEL: "${VELA_TASK_ID}:${VELA_SLOT}:${TEST_PORT}"
verify:
  fast:
    - name: 读取任务环境
      cwd: src
      run: 'echo %TEST_LABEL% & cd'
    - name: 大量输出
      timeoutSec: 6
      run: 'for /L %i in (1,1,4000) do @(echo output-%i-abcdefghijklmnop & echo error-%i-abcdefghijklmnop 1>&2)'
  invalid:
    - name: 越界目录
      cwd: ../outside
      run: 'echo must-not-run'
"#).unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let (hash, _) = core.preview(&repo_id).unwrap();
    core.trust(&repo_id, &hash).unwrap();
    let key = core.create(&repo_id, "验收环境", true).unwrap();
    let task = core.task(&key).unwrap();
    let cwd = task.path.join("src");
    fs::create_dir(&cwd).unwrap();
    verify(core.clone(), key.clone(), "fast".into()).unwrap();
    let results = core
        .events(&key, 0)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "verify.result" && event.data["status"] != "running")
        .collect::<Vec<_>>();
    let log = results[0].data["logTail"].as_str().unwrap();
    let label = format!("{}:{}:{}", key, task.slot.unwrap(), task.ports["TEST_PORT"]);
    assert!(log.contains(&label), "任务变量未展开：{log}");
    assert!(log.contains(cwd.to_str().unwrap()), "验收目录错误：{log}");
    assert_eq!(results[1].data["status"], "passed");
    let tail = results[1].data["logTail"].as_str().unwrap();
    assert!(tail.contains("output-4000-") && tail.contains("error-4000-"));
    assert!(tail.chars().count() <= 12_000);
    assert!(verify(core.clone(), key.clone(), "invalid".into()).is_err());
    assert!(!core.active().unwrap().contains_key(&key));
    assert!(!core
        .events(&key, 0)
        .unwrap()
        .iter()
        .any(|event| event.data.to_string().contains("must-not-run")));
}

#[test]
#[ignore = "requires isolated Windows desktop and release WebView2"]
fn mission_control_isolates_three_worktrees() -> Result<()> {
    ensure!(std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted"));
    let home = tempfile::tempdir()?;
    let repo = repo();
    fs::write(
        repo.path().join(".vela.yaml"),
        "version: 1\nisolation:\n  ports:\n    WEB_PORT: { base: 25413 }\n",
    )?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(repo.path())?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let mut tasks = Vec::new();
    for title in ["Alpha", "Beta", "Gamma"] {
        let id = core.create_with_engine(&repo_id, title, true, Some("mock-acp"))?;
        let task = core.task(&id)?;
        ensure!(task.managed && task.slot.is_some() && task.ports.contains_key("WEB_PORT"));
        ensure!(tasks.iter().all(|other: &Task| other.ports != task.ports
            && other.path != task.path
            && other.slot != task.slot));
        tasks.push(task);
    }
    drop(core);
    let manifest = home.path().join("mission.json");
    fs::write(&manifest, serde_json::to_vec(&tasks)?)?;
    let mut app = Command::new(workspace::desktop()?)
        .env("VELA_HOME", home.path())
        .env("WEBVIEW2_USER_DATA_FOLDER", home.path().join("webview"))
        .env(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--force-renderer-accessibility --disable-gpu",
        )
        .spawn()?;
    let result = Command::new("pwsh")
        .args(["-NoProfile", "-File"])
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tools/test-webview-accessibility.ps1"),
        )
        .arg("-AppPid")
        .arg(app.id().to_string())
        .arg("-Mission")
        .arg(manifest)
        .status();
    app.kill()?;
    app.wait()?;
    ensure!(result?.success(), "Windows Mission Control failed");
    let core = Core::open(home.path().into())?;
    let mut requests = std::collections::HashSet::new();
    for (i, task) in tasks.iter().enumerate() {
        let events = core.events(&task.id, 0)?;
        let select = |kind: &str| events.iter().filter(|e| e.kind == kind).collect::<Vec<_>>();
        let request = select("permission.request");
        let decision = select("permission.decision");
        ensure!(request.len() == 1 && decision.len() == 1);
        let id = request[0].data["reqId"]
            .as_str()
            .context("missing request")?;
        ensure!(requests.insert(id.to_owned()) && decision[0].data["reqId"] == id);
        ensure!(decision[0].data["decision"] == if i == 0 { "allow_once" } else { "deny" });
        ensure!((decision[0].data["note"] == "已停止") == (i == 2));
        let released = core.task(&task.id)?;
        ensure!(
            released.state == "SLEEPING_DONE"
                && released.slot.is_none()
                && released.ports.is_empty()
        );
        core.archive(&task.id)?;
        ensure!(!task.path.exists());
    }
    ensure!(core.tasks()?.is_empty());
    println!("PASS: Mission Control verified three worktrees, approvals, cancellation and cleanup");
    Ok(())
}

#[test]
#[ignore = "requires isolated Windows desktop and release WebView2"]
fn approval_controls_gate_builtin_tools_in_windows_desktop() -> Result<()> {
    ensure!(std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted"));
    let home = tempfile::tempdir()?;
    let repo = repo();
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(repo.path())?;
    let (hash, _) = core.preview(&repo_id)?;
    core.trust(&repo_id, &hash)?;
    let deny = core.set_policy("kernel:vela_create:*禁止创建*", "Deny", "禁止建任务")?;
    let policies_before = core.policies()?;
    let actor = core.create_with_engine(&repo_id, "审批验收", true, Some(kernel::ENGINE_ID))?;
    let other = core.create_with_engine(&repo_id, "跨任务目标", true, Some(kernel::ENGINE_ID))?;
    core.state(&actor, "READY_FOR_REVIEW", "准备审批验收")?;
    core.state(&other, "READY_FOR_REVIEW", "准备跨任务读取")?;
    let actor_path = core.task(&actor)?.path;
    drop(core);
    let evidence = std::env::var_os("VELA_APPROVAL_EVIDENCE")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.path().join("evidence"));
    fs::create_dir_all(&evidence)?;
    let desktop = workspace::desktop()?;
    let mut app = Command::new(&desktop)
        .env("VELA_HOME", home.path())
        .env("WEBVIEW2_USER_DATA_FOLDER", home.path().join("webview"))
        .env(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--force-renderer-accessibility --disable-gpu",
        )
        .env(kernel::MODEL_COMMAND_ENV, &desktop)
        .env(kernel::MODEL_ARGS_ENV, r#"["--model-fixture","中文 参数"]"#)
        .spawn()?;
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/test-webview-accessibility.ps1");
    let pwsh_available = Command::new("pwsh")
        .args(["-NoProfile", "-Command", "exit 0"])
        .status()
        .is_ok();
    let script_dir = if pwsh_available {
        None
    } else {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("uia.ps1");
        fs::write(&path, format!("\u{feff}{}", fs::read_to_string(&script)?))?;
        Some((dir, path))
    };
    let mut command = if let Some((_, path)) = &script_dir {
        let mut command = Command::new("powershell.exe");
        command
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(path);
        command
    } else {
        let mut command = Command::new("pwsh");
        command.args(["-NoProfile", "-File"]).arg(&script);
        command
    };
    let result = command
        .arg("-AppPid")
        .arg(app.id().to_string())
        .arg("-ApprovalTask")
        .arg("审批验收")
        .arg("-OtherTask")
        .arg(&other)
        .arg("-EvidenceDir")
        .arg(&evidence)
        .status();
    app.kill()?;
    app.wait()?;
    ensure!(
        result?.success(),
        "Windows desktop approval acceptance failed"
    );
    let core = Core::open(home.path().into())?;
    let events = core.events(&actor, 0)?;
    let calls: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "tool.call")
        .collect();
    let results: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "tool.result")
        .collect();
    let requests: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "permission.request")
        .collect();
    let decisions: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "permission.decision")
        .collect();
    ensure!(
        calls.len() == 5 && results.len() == 5,
        "工具调用与结果未成对"
    );
    ensure!(
        requests.len() == 4 && decisions.len() == 5,
        "审批请求或裁决数量不符"
    );
    for call in &calls {
        let call_id = call.data["callId"].as_str().context("缺少调用编号")?;
        ensure!(call.data["turnId"].is_string());
        ensure!(results
            .iter()
            .any(|result| result.data["callId"] == call_id));
    }
    for request in &requests {
        let req_id = request.data["reqId"].as_str().context("缺少审批编号")?;
        let call_id = request.data["callId"]
            .as_str()
            .context("审批缺少调用编号")?;
        ensure!(req_id == format!("kernel-{call_id}"));
        ensure!(request.data["turnId"].is_string());
        ensure!(decisions
            .iter()
            .any(|decision| decision.data["reqId"] == req_id));
    }
    let targets: Vec<&str> = requests
        .iter()
        .filter_map(|request| request.data["target"].as_str())
        .collect();
    ensure!(targets.contains(&"kernel:write_file:approval.txt"));
    ensure!(targets.contains(&"kernel:write_file:approval-denied.txt"));
    ensure!(targets.iter().any(|target| {
        target.starts_with("kernel:vela_create:") && target.contains("审批创建任务")
    }));
    let cross_target = format!("kernel:vela_task:task:{other}");
    ensure!(targets.contains(&cross_target.as_str()));
    ensure!(
        decisions
            .iter()
            .filter(
                |decision| decision.data["decidedBy"] == "builtin_harness_user"
                    && decision.data["decision"] == "allow_once"
            )
            .count()
            == 3
    );
    let user_deny = decisions
        .iter()
        .find(|decision| decision.data["decidedBy"] == "user")
        .context("缺少按钮拒绝裁决")?;
    ensure!(user_deny.data["decision"] == "deny");
    ensure!(user_deny.data["rule"] == "NATIVE_APPROVAL");
    ensure!(user_deny.data["reason"] == "用户拒绝");
    let policy_deny = decisions
        .iter()
        .find(|decision| decision.data["decidedBy"] == "operator_policy")
        .context("缺少规则拒绝裁决")?;
    ensure!(policy_deny.data["decision"] == "deny");
    ensure!(policy_deny.data["rule"] == deny);
    ensure!(policy_deny.data["reason"] == "禁止建任务");
    let denied_results: Vec<_> = results
        .iter()
        .filter(|result| result.data["status"] == "failed")
        .collect();
    ensure!(denied_results.len() == 2);
    let rule_message = format!("审批拒绝：{deny} · 禁止建任务");
    ensure!(denied_results
        .iter()
        .any(|result| result.data["outputPreview"] == rule_message));
    ensure!(denied_results
        .iter()
        .any(|result| result.data["outputPreview"] == "审批拒绝：NATIVE_APPROVAL · 用户拒绝"));
    ensure!(!events.iter().any(|event| event.kind == "kernel.interrupt"));
    for result in denied_results {
        ensure!(events.iter().any(|event| {
            event.seq > result.seq
                && event.data["turnId"] == result.data["turnId"]
                && event.data["role"] == "agent"
        }));
    }
    let tasks = core.tasks()?;
    ensure!(tasks.len() == 3, "应只新增一个获准任务");
    ensure!(tasks
        .iter()
        .any(|task| task.title == "审批创建任务" && task.managed));
    ensure!(!tasks.iter().any(|task| task.title == "禁止创建任务"));
    ensure!(fs::read_to_string(actor_path.join("approval.txt"))? == "已批准");
    ensure!(!actor_path.join("approval-denied.txt").exists());
    ensure!(core.task(&actor)?.state == "READY_FOR_REVIEW");
    ensure!(core.task(&other)?.state == "READY_FOR_REVIEW");
    ensure!(core.active()?.is_empty());
    ensure!(core.policies()? == policies_before);
    let grants: i64 = core
        .db()?
        .query_row("SELECT COUNT(*) FROM session_grants", [], |row| row.get(0))?;
    ensure!(grants == 0);
    for name in [
        "approval-write-card",
        "approval-write-allowed",
        "approval-write-deny-card",
        "approval-write-denied",
        "approval-create-card",
        "approval-create-allowed",
        "approval-cross-task-card",
        "approval-cross-task-allowed",
        "approval-rule-denied",
    ] {
        ensure!(
            evidence.join(format!("{name}.png")).is_file(),
            "缺少截图 {name}"
        );
    }
    fs::write(
        evidence.join("approval-events.json"),
        serde_json::to_vec_pretty(&json!({
            "task": actor,
            "other": other,
            "events": events,
            "policies": policies_before,
        }))?,
    )?;
    println!(
        "PASS: Windows desktop approval gates verified creation, cross-task read, write, text approval, button denial and rule denial"
    );
    Ok(())
}

#[test]
fn five_managed_tasks_isolate_approvals_ports_checkpoints_and_stop_audits() {
    use std::{collections::HashSet, net::TcpListener};

    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    fs::write(repo.path().join(".vela.yaml"), "version: 1\nisolation:\n  ports:\n    WEB_PORT: { base: 25020 }\n    API_PORT: { base: 25020 }\n").unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let (hash, _) = core.preview(&repo_id).unwrap();
    core.trust(&repo_id, &hash).unwrap();
    let mut slots = HashSet::new();
    let mut ports = HashSet::new();
    let mut pending = Vec::new();
    for number in 0..5 {
        let key = core
            .create(&repo_id, &format!("并发 {number}"), true)
            .unwrap();
        let task = core.task(&key).unwrap();
        assert!(slots.insert(task.slot.unwrap()));
        assert_eq!(task.ports.len(), 2);
        assert!(task.ports.values().all(|port| ports.insert(*port)));
        let reference = core.checkpoint(&key, false).unwrap();
        assert!(
            reference.starts_with(&format!("refs/vela/checkpoints/{key}/1-")),
            "{reference}"
        );
        core.prompt(&key, &format!("写文件 {key}")).unwrap();
        let request = wait_event(&core, &key, "permission.request");
        core.queue(&key, &format!("追问 {key}")).unwrap();
        pending.push((task, request));
    }
    assert_eq!(
        core.tasks()
            .unwrap()
            .iter()
            .filter(|task| task.state == "NEEDS_YOU")
            .count(),
        5
    );
    for (task, request) in pending.iter().rev() {
        let key = &task.id;
        assert!(core.sleep(key).is_err());
        assert!(core.archive(key).is_err());
        assert!(core.checkpoint(key, false).is_err());
        core.stop(key).unwrap();
        assert!(core
            .decide(request.data["reqId"].as_str().unwrap(), "allow_once")
            .is_err());
        let events = core.events(key, request.seq).unwrap();
        assert!(events
            .iter()
            .all(|event| event.task == *key && event.seq > request.seq));
        assert!(events.windows(2).all(|pair| pair[0].seq < pair[1].seq));
        let queued = events
            .iter()
            .find(|event| event.kind == "prompt.queued")
            .unwrap();
        assert_eq!(queued.data["text"], format!("追问 {key}"));
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "prompt.cancelled"
                    && event.data["queueId"] == queued.data["queueId"])
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "permission.decision"
                    && event.data["decision"] == "deny"
                    && event.data["reqId"] == request.data["reqId"])
                .count(),
            1
        );
        assert!(!events.iter().any(|event| event.data["queued"] == true));
        let occupied = TcpListener::bind(("127.0.0.1", task.ports["WEB_PORT"])).unwrap();
        assert!(core.sleep(key).is_err());
        assert_eq!(core.task(key).unwrap().slot, task.slot);
        drop(occupied);
        core.sleep(key).unwrap();
        assert!(core.task(key).unwrap().slot.is_none());
        core.wake(key).unwrap();
        assert_eq!(core.task(key).unwrap().branch, task.branch);
        core.archive(key).unwrap();
        assert!(!task.path.exists());
        assert!(core.wake(key).is_err());
    }
    assert!(core.tasks().unwrap().is_empty());
    assert!(ports.iter().all(|port| !port_open(port)));
}

#[test]
fn terminals_are_interactive_isolated_and_reaped_with_their_task() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let first = core.create(&repo_id, "终端一", false).unwrap();
    let second = core.create(&repo_id, "终端二", false).unwrap();
    let first_pid = core.terminal_open(&first, 20, 80).unwrap();
    let second_pid = core.terminal_open(&second, 20, 80).unwrap();
    assert!(process_alive(first_pid) && process_alive(second_pid));
    core.terminal_write(&first, b"echo first-\xe4\xb8\xad\xe6\x96\x87\r\n")
        .unwrap();
    core.terminal_write(&second, b"echo second-only\r\n")
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let one = core.terminal_snapshot(&first).unwrap();
        let two = core.terminal_snapshot(&second).unwrap();
        if one.contains("first-中文") && two.contains("second-only") {
            assert!(!one.contains("second-only") && !two.contains("first-中文"));
            break;
        }
        assert!(Instant::now() < deadline, "终端未输出：{one}\n---\n{two}");
        std::thread::sleep(Duration::from_millis(50));
    }
    core.terminal_resize(&first, 30, 100).unwrap();
    assert_eq!(core.terminal_size(&first).unwrap(), (30, 100));
    core.terminal_write(&first, b"mode con\r\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = core.terminal_snapshot(&first).unwrap();
        if snapshot.contains("100") && snapshot.contains("30") {
            break;
        }
        assert!(Instant::now() < deadline, "终端未应用尺寸：{snapshot}");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(core.sleep(&first).is_err(), "终端打开时不得休眠");
    assert!(core.archive(&first).is_err(), "终端打开时不得归档");
    // issue #137：终端可并发写工作区，创建与回滚检查点都必须拒绝。
    for restore in [false, true] {
        let error = core.checkpoint(&first, restore).unwrap_err().to_string();
        assert!(error.contains("关闭终端"), "{error}");
    }
    assert!(core.terminal_close(&first, "测试关闭").unwrap());
    assert!(!core.terminal_close(&first, "重复关闭").unwrap());
    assert!(!process_alive(first_pid));
    assert!(process_alive(second_pid));
    core.terminal_write(
        &second,
        b"powershell -NoProfile -Command \"$p=Start-Process powershell -ArgumentList '-NoProfile','-Command','Start-Sleep 30' -PassThru; Write-Output ('child='+$p.Id); Start-Sleep 30\"\r\n",
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let child_pid = loop {
        let snapshot = core.terminal_snapshot(&second).unwrap();
        if let Some(pid) = snapshot
            .split("child=")
            .filter_map(|tail| tail.split_whitespace().next())
            .filter(|pid| !pid.is_empty() && pid.chars().all(|c| c.is_ascii_digit()))
            .filter_map(|pid| pid.parse::<u32>().ok())
            .last()
        {
            break pid;
        }
        assert!(Instant::now() < deadline, "未取得终端子进程：{snapshot}");
        std::thread::sleep(Duration::from_millis(50));
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    while !process_alive(child_pid) {
        assert!(Instant::now() < deadline, "终端子进程未存活：{child_pid}");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(core.terminal_write(&first, b"echo closed\r\n").is_err());
    let events = core.events(&first, 0).unwrap();
    assert!(events
        .iter()
        .any(|event| event.kind == "terminal.opened" && event.data["pid"] == first_pid));
    assert!(events
        .iter()
        .any(|event| event.kind == "terminal.closed" && event.data["pid"] == first_pid));
    core.terminal_close(&second, "测试结束").unwrap();
    assert!(!process_alive(second_pid));
    assert!(!process_alive(child_pid), "Job Object 未回收终端子进程");
    assert!(!core.task(&first).unwrap().terminal_open);
}

#[test]
fn adapter_version_drift_is_rejected_and_diagnosed() {
    let home = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let module = root
        .path()
        .join("node_modules")
        .join("@agentclientprotocol")
        .join("codex-acp");
    fs::create_dir_all(module.join("dist")).unwrap();
    let adapter = module.join("dist").join("index.js");
    fs::write(&adapter, "").unwrap();
    fs::write(
        module.join("package.json"),
        r#"{"name":"@agentclientprotocol/codex-acp","version":"2.14.1"}"#,
    )
    .unwrap();
    assert_eq!(
        acp::installed_version("codex-acp", &[adapter.to_string_lossy().into_owned()])
            .unwrap()
            .as_deref(),
        Some("2.14.1")
    );
    fs::write(
        module.join("package.json"),
        r#"{"name":"other","version":"2.14.1"}"#,
    )
    .unwrap();
    assert!(
        acp::installed_version("codex-acp", &[adapter.to_string_lossy().into_owned()]).is_err()
    );
    fs::write(
        module.join("package.json"),
        r#"{"name":"@agentclientprotocol/codex-acp","version":"2.14.2"}"#,
    )
    .unwrap();
    assert_eq!(
        acp::installed_version("codex-acp", &[adapter.to_string_lossy().into_owned()])
            .unwrap()
            .as_deref(),
        Some("2.14.2")
    );
    let path = home.path().to_owned();
    let core = Core::open(path.clone()).unwrap();
    let adapter = adapter.to_string_lossy().to_string();
    core.db().unwrap().execute("INSERT INTO engine_profiles(id,name,command,args_json,env_json,status,protocol_version,adapter_version,digest,reason,updated_at) VALUES('codex-acp','Codex','x',?1,'{}','verified',1,'2.14.1','x','',0) ON CONFLICT(id) DO UPDATE SET args_json=excluded.args_json,status='verified',protocol_version=1,adapter_version='2.14.1',digest='x',reason=''",[serde_json::to_string(&vec![adapter]).unwrap()]).unwrap();
    let report = Core::doctor_report(path).unwrap();
    let profile = report["acp"]["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["id"] == "codex-acp")
        .unwrap();
    assert_eq!(profile["status"], "failed");
    assert_eq!(profile["installedVersion"], "2.14.2");
    assert_eq!(profile["probedVersion"], "2.14.1");
}

#[test]
#[ignore = "requires uvx, Python and the Serena 2.1.0 distribution"]
fn live_serena_kernel_search_requires_approval_and_leaves_the_tree_clean() {
    verify_live_mcp(
        repo(),
        "serena",
        "search_for_pattern",
        json!({"relative_path":"README.md","substring_pattern":"base"}),
        &["README.md", "base"],
        &[],
    );
}

#[test]
#[ignore = "requires uvx, Python and the Serena 2.1.0 distribution"]
fn live_serena_ignored_paths_hide_protected_backup_despite_gitignore_negation() {
    // Issue #437：真实 Serena/pathspec 语义（无斜杠模式任意层级、
    // 目录段命中排除子内容、.gitignore 否定优先级）CI 内的自制
    // 匹配器证明不了，只能在这里对真实进程验证，手动跑并记录
    // 结果。全树搜索（不带 relative_path）同一标记模式：公开
    // 标记必须命中（正对照，证明搜索真的扫了全树），受保护
    // 备份/目录内的秘密标记与文件名不得出现，即使 .gitignore
    // 用否定把它们重新纳入。
    let repo = repo();
    let root = repo.path();
    fs::write(root.join("README.md"), "base\nVELA_SERENA_PUBLIC_MARKER\n").unwrap();
    fs::write(root.join("auth.json.bak"), "VELA_SERENA_SECRET_MARKER\n").unwrap();
    fs::create_dir_all(root.join("nested")).unwrap();
    fs::write(
        root.join("nested/server.pem.bak"),
        "VELA_SERENA_SECRET_MARKER\n",
    )
    .unwrap();
    fs::create_dir_all(root.join(".kube")).unwrap();
    fs::write(root.join(".kube/config"), "VELA_SERENA_SECRET_MARKER\n").unwrap();
    fs::write(
        root.join(".gitignore"),
        "*.bak\n!auth.json.bak\n!nested/server.pem.bak\n",
    )
    .unwrap();
    for args in [
        vec!["add", "-A"],
        vec!["commit", "-m", "protected backup fixtures"],
    ] {
        let output = Command::new("git")
            .current_dir(root)
            .args(&args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    verify_live_mcp(
        repo,
        "serena",
        "search_for_pattern",
        json!({
            "substring_pattern":"VELA_SERENA_[A-Z]+_MARKER",
            "restrict_search_to_code_files":false
        }),
        &["README.md", "VELA_SERENA_PUBLIC_MARKER"],
        &[
            "VELA_SERENA_SECRET_MARKER",
            "auth.json.bak",
            "server.pem.bak",
            ".kube/config",
        ],
    );
}

#[test]
#[ignore = "requires a local Playwright MCP distribution and matching browser"]
fn live_playwright_mcp_reject_then_allow_isolated_tabs() {
    verify_live_mcp(
        repo(),
        "playwright",
        "browser_tabs",
        json!({"action":"list"}),
        &["about:blank"],
        &[],
    );
}

fn verify_live_mcp(
    repo: tempfile::TempDir,
    preset: &str,
    tool: &str,
    arguments: Value,
    expected: &[&str],
    forbidden: &[&str],
) {
    let home = tempfile::tempdir().unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let server = core.add_mcp_template(preset).unwrap();
    let profile = core.probe_mcp(&server).unwrap();
    assert_eq!(profile.status, "verified", "{}", profile.reason);
    println!(
        "{preset} protocol={:?} {}",
        profile.protocol, profile.reason
    );
    fs::write(
        repo.path().join(".vela.local.yaml"),
        format!("mcpServers: [{server}]\n"),
    )
    .unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let key = core
        .create_with_engine(&repo_id, preset, true, Some(kernel::ENGINE_ID))
        .unwrap();
    let task = core.task(&key).unwrap();
    if preset == "serena" {
        assert!(mcp::validate(&profile, &task.path, "rename_symbol", &json!({})).is_err());
        assert!(mcp::validate(
            &profile,
            &task.path,
            "search_for_pattern",
            &json!({"relative_path":"../outside"})
        )
        .is_err());
    }
    for allow in [false, true] {
        let cursor = core
            .events(&key, 0)
            .unwrap()
            .last()
            .map_or(0, |event| event.seq);
        core.prompt(&key, &format!("/mcp {server} {tool} {arguments}"))
            .unwrap();
        let request = wait_event_after(&core, &key, cursor, "permission.request");
        assert!(request.data["target"].as_str().unwrap().contains(tool));
        core.decide(
            request.data["reqId"].as_str().unwrap(),
            if allow { "allow_once" } else { "deny" },
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(45);
        while core.active_turn(&key).is_some() {
            assert!(Instant::now() < deadline, "MCP 调用未结束");
            std::thread::sleep(Duration::from_millis(50));
        }
        let events = core.events(&key, cursor).unwrap();
        let reply = events
            .iter()
            .filter(|event| event.kind == "message.delta" && event.data["role"] != "user")
            .filter_map(|event| event.data["chunk"].as_str())
            .collect::<String>();
        if allow {
            assert!(expected.iter().all(|text| reply.contains(text)), "{reply}");
            assert!(
                forbidden.iter().all(|text| !reply.contains(text)),
                "reply leaked forbidden content: {reply}"
            );
        } else {
            assert!(reply.contains("被拒绝"), "{reply}");
        }
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "mcp.tool_result")
                .count(),
            usize::from(allow)
        );
        assert_eq!(
            git(
                &task.path,
                &["status", "--porcelain", "--untracked-files=all"]
            )
            .unwrap(),
            ""
        );
        assert!(!task.path.join(".serena").exists());
        assert!(core.policies().unwrap().is_empty());
    }
    core.archive(&key).unwrap();
}

#[test]
fn acp_fixture_smoke_deny_allow_diff_and_commit() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let fixture = workspace::desktop().unwrap();
    let engine = core
        .add_engine("fixture", &fixture, &["--acp-fixture".into()])
        .unwrap();
    let profile = core.probe_engine(&engine).unwrap();
    assert_eq!(profile.status, "verified", "{}", profile.reason);
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let key = core
        .create_with_engine(&repo_id, "ACP smoke", true, Some(&engine))
        .unwrap();
    let task = core.task(&key).unwrap();
    let file = task.path.join("vela-acp-probe.txt");
    for allow in [false, true] {
        let cursor = core
            .events(&key, 0)
            .unwrap()
            .last()
            .map_or(0, |event| event.seq);
        core.prompt(&key, "Write vela-acp-probe.txt").unwrap();
        let request = wait_event_after(&core, &key, cursor, "permission.request");
        assert_eq!(request.data["target"], "acp:edit:vela-acp-probe.txt");
        assert!(!file.exists());
        core.decide(
            request.data["reqId"].as_str().unwrap(),
            if allow { "allow_once" } else { "deny" },
        )
        .unwrap();
        wait(&core, &key);
        assert_eq!(file.exists(), allow);
    }
    assert_eq!(fs::read_to_string(&file).unwrap().trim(), "probe");
    let preview = core.preview_commit(&key).unwrap();
    assert!(preview.diff.contains("+probe"));
    assert_eq!(
        git(&task.path, &["status", "--porcelain"]).unwrap(),
        "?? vela-acp-probe.txt"
    );
    let oid = core.commit(&preview, "ACP fixture smoke").unwrap();
    assert_eq!(git(&task.path, &["rev-parse", "HEAD"]).unwrap(), oid);
    assert_ne!(git(repo.path(), &["rev-parse", "HEAD"]).unwrap(), oid);
    core.archive(&key).unwrap();
}

#[test]
fn acp_unsupported_execute_permission_is_rejected_and_turn_continues() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let fixture = workspace::desktop().unwrap();
    let engine = core
        .add_engine(
            "fixture-execute",
            &fixture,
            &["--acp-fixture".into(), "--execute-permission-first".into()],
        )
        .unwrap();
    // The probe also meets the execute request first: it must be
    // rejected without failing the write-approval self-check.
    let profile = core.probe_engine(&engine).unwrap();
    assert_eq!(profile.status, "verified", "{}", profile.reason);
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let key = core
        .create_with_engine(&repo_id, "ACP execute", true, Some(&engine))
        .unwrap();
    let task = core.task(&key).unwrap();
    core.prompt(&key, "Write vela-acp-probe.txt").unwrap();
    // Only the edit request reaches the user; the execute request
    // was auto-rejected and the turn carried on to ask about it.
    let request = wait_event(&core, &key, "permission.request");
    assert_eq!(request.data["target"], "acp:edit:vela-acp-probe.txt");
    let events = core.events(&key, 0).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|event| event.kind == "permission.request")
            .count(),
        1
    );
    assert!(
        events.iter().any(|event| event.kind == "message.delta"
            && event.data["role"] == "system"
            && event.data["chunk"]
                .as_str()
                .is_some_and(|chunk| chunk.contains("execute"))),
        "auto-rejection should be visible"
    );
    assert!(!task.path.join("vela-acp-execute-allowed.txt").exists());
    core.decide(request.data["reqId"].as_str().unwrap(), "deny")
        .unwrap();
    wait(&core, &key);
    assert!(!task.path.join("vela-acp-probe.txt").exists());
    assert!(!task.path.join("vela-acp-execute-allowed.txt").exists());
    core.archive(&key).unwrap();
}

#[test]
fn managed_commit_confirms_exact_tree_and_leaves_main_unchanged() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let main = git(repo.path(), &["rev-parse", "HEAD"]).unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let key = core.create(&repo_id, "本地提交", true).unwrap();
    let task = core.task(&key).unwrap();
    assert!(core.preview_commit(&key).is_err());
    fs::write(task.path.join("中文.txt"), "一\n").unwrap();
    let preview = core.preview_commit(&key).unwrap();
    assert!(preview.diff.contains("+一"));
    fs::write(task.path.join("中文.txt"), "二\n").unwrap();
    assert!(core.commit(&preview, "拒绝陈旧快照").is_err());
    assert_eq!(git(&task.path, &["rev-parse", "HEAD"]).unwrap(), main);
    let preview = core.preview_commit(&key).unwrap();
    let oid = core.commit(&preview, "中文提交").unwrap();
    assert_eq!(git(&task.path, &["rev-parse", "HEAD"]).unwrap(), oid);
    assert_eq!(git(&task.path, &["status", "--porcelain"]).unwrap(), "");
    assert_eq!(git(repo.path(), &["rev-parse", "HEAD"]).unwrap(), main);
    assert_eq!(wait_event(&core, &key, "git.committed").data["commit"], oid);
    core.archive(&key).unwrap();
}

#[test]
fn preview_commit_refuses_protected_copy_under_harmless_name() {
    // Issue #424: the ignored `.env` copied to `notes.txt` passed the
    // name check and entered git history through auto-commit, while
    // diff/review/checkpoint already hid or refused it.
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let key = core.create(&repo_id, "副本提交", true).unwrap();
    let task = core.task(&key).unwrap();
    let secret = "TOKEN=<redacted>\n";
    fs::write(task.path.join(".gitignore"), ".env\n").unwrap();
    fs::write(task.path.join(".env"), secret).unwrap();
    fs::write(task.path.join("notes.txt"), secret).unwrap();
    fs::write(task.path.join("change.txt"), "ok\n").unwrap();
    let error = core.preview_commit(&key).err().unwrap().to_string();
    assert!(error.contains("notes.txt"), "{error}");
    assert!(!error.contains("super-secret"), "{error}");
    // Removing the copy lets the ordinary change through, and the
    // ignored original never enters the preview.
    fs::remove_file(task.path.join("notes.txt")).unwrap();
    let preview = core.preview_commit(&key).unwrap();
    assert!(preview.diff.contains("+ok"), "{}", preview.diff);
    assert!(!preview.diff.contains("super-secret"), "{}", preview.diff);
}

#[test]
fn preview_commit_refuses_copy_of_tracked_protected_source() {
    // Issue #424: a tracked, unchanged `.env` is not itself in the
    // changed list, but its copy under a harmless name must still be
    // refused — the source fingerprints come from the worktree and
    // from HEAD, whose exact-predicate enumeration also backstops
    // the worktree pathspec approximation (issue #441).
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let secret = "TOKEN=<redacted>\n";
    fs::write(repo.path().join(".env"), secret).unwrap();
    git(repo.path(), &["add", "-A"]).unwrap();
    git(repo.path(), &["commit", "-m", "env"]).unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let key = core.create(&repo_id, "基准副本", true).unwrap();
    let task = core.task(&key).unwrap();
    fs::write(task.path.join("notes.txt"), secret).unwrap();
    let error = core.preview_commit(&key).err().unwrap().to_string();
    assert!(error.contains("notes.txt"), "{error}");
    assert!(!error.contains("super-secret"), "{error}");
}

#[test]
fn preview_commit_allows_cleaning_a_committed_copy() {
    // The base-side check fingerprints HEAD protected sources, not
    // HEAD candidates: replacing a committed copy with clean content
    // is the cleanup and must stay committable.
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let secret = "TOKEN=<redacted>\n";
    fs::write(repo.path().join(".gitignore"), ".env\n").unwrap();
    fs::write(repo.path().join("notes.txt"), secret).unwrap();
    git(repo.path(), &["add", "-A"]).unwrap();
    git(repo.path(), &["commit", "-m", "notes"]).unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let key = core.create(&repo_id, "清理副本", true).unwrap();
    let task = core.task(&key).unwrap();
    fs::write(task.path.join(".env"), secret).unwrap();
    fs::write(task.path.join("notes.txt"), "clean\n").unwrap();
    let preview = core.preview_commit(&key).unwrap();
    assert!(preview.diff.contains("+clean"), "{}", preview.diff);
}

#[test]
fn doctor_reads_live_profiles_without_recovery_or_disclosing_environment() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().to_owned();
    assert_eq!(
        Core::doctor_report(path.clone()).unwrap()["acp"]["status"],
        "unconfigured"
    );
    assert!(!path.join("native.db").exists());
    let core = Core::open(path.clone()).unwrap();
    let repo = repo();
    let repo_id = core.register(repo.path()).unwrap();
    let task = core.create(&repo_id, "诊断", false).unwrap();
    let binary = workspace::desktop().unwrap();
    let id = core
        .add_engine_with_env(
            "检查",
            &binary,
            &["--acp-fixture".into()],
            &BTreeMap::from([("TEST_VAR".into(), "test-private-value".into())]),
        )
        .unwrap();
    core.db()
        .unwrap()
        .execute(
            "UPDATE engine_profiles SET args_json='[]' WHERE id=?",
            [&id],
        )
        .unwrap();
    let report = Core::doctor_report(path.clone()).unwrap();
    assert_eq!(
        report["home"].as_str(),
        Some(path.to_string_lossy().as_ref())
    );
    assert_eq!(core.doctor().unwrap()["home"], report["home"]);
    assert!(!report.to_string().contains("test-private-value"));
    assert!(report["acp"]["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .any(|profile| profile["id"] == id
            && profile["digest"] == "changed"
            && profile["status"] == "failed"));
    assert_eq!(core.task(&task).unwrap().state, "WORKING");
    assert!(core
        .create_with_engine(&repo_id, "未准入", false, Some(&id))
        .is_err());
}

#[test]
fn model_roundtrip_streams_tools_queues_and_counts_cached_input() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let task = core
        .create_with_engine(&repo_id, "模型", false, Some(kernel::ENGINE_ID))
        .unwrap();
    core.state(&task, "WORKING", "测试模型").unwrap();
    core.event(
        &task,
        "message.delta",
        json!({"turnId":"first","role":"user","chunk":"写入"}),
    )
    .unwrap();
    // Production builds kernel work from task.path; the approved-write
    // check compares against it, and repo.path() may differ in form on
    // Windows (git toplevel vs tempdir), so mirror production here.
    let cwd = core.task(&task).unwrap().path;
    core.begin_turn(
        &task,
        Box::new(kernel::KernelWork::fixture("写入", &cwd).unwrap()),
        "first".into(),
        true,
    )
    .unwrap();
    let request = wait_event(&core, &task, "permission.request");
    assert!(!repo.path().join("fixture.txt").exists());
    core.queue(&task, "追问").unwrap();
    core.queue(&task, "/status").unwrap();
    core.decide(request.data["reqId"].as_str().unwrap(), "allow_once")
        .unwrap();
    wait(&core, &task);
    assert_eq!(
        fs::read_to_string(repo.path().join("fixture.txt")).unwrap(),
        "已批准"
    );
    let events = core.events(&task, 0).unwrap();
    let chunks: Vec<_> = events
        .iter()
        .filter(|event| event.data["role"] == "agent")
        .map(|event| event.data["chunk"].as_str().unwrap())
        .collect();
    assert!(chunks.len() <= 4, "{chunks:?}");
    assert!(chunks.last().unwrap().starts_with("status "));
    assert_eq!(chunks[..chunks.len() - 1].concat(), "中文回复中文回复");
    let counts: (i64,i64,i64) = core.db().unwrap().query_row("SELECT SUM(fresh_input_tokens),SUM(cached_input_tokens),SUM(output_tokens) FROM usage_ledger WHERE task_id=? AND model_id='model-jsonl'", [&task], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap();
    assert_eq!(counts, (9, 27, 6));
    core.prompt(&task, "/compact").unwrap();
    wait(&core, &task);
    let compact = wait_event(&core, &task, "kernel.compacted");
    assert_eq!(compact.data["removed"], 4);
    core.prompt(&task, "/status").unwrap();
    wait(&core, &task);
    assert_eq!(
        wait_event_after(&core, &task, compact.seq, "kernel.context").data["history"],
        0
    );
}

#[test]
fn prompt_and_commit_are_rejected_while_a_kernel_turn_is_running() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let task = core
        .create_with_engine(&repo_id, "并发", true, Some(kernel::ENGINE_ID))
        .unwrap();
    let cwd = core.task(&task).unwrap().path;
    fs::write(cwd.join("README.md"), "pending\n").unwrap();
    let preview = core.preview_commit(&task).unwrap();
    core.start(
        &task,
        Box::new(kernel::KernelWork::fixture("等待", &cwd).unwrap()),
    )
    .unwrap();
    let chunk = wait_event(&core, &task, "message.delta");
    assert!(core.active().unwrap().contains_key(&task));

    let prompt = core.prompt(&task, "在内核 turn 内再发一条").unwrap_err();
    assert!(
        prompt.to_string().contains("任务正在运行"),
        "prompt 应因 active 检查失败，实际：{prompt}"
    );
    let commit = core.commit(&preview, "不应提交").unwrap_err();
    assert!(
        commit
            .to_string()
            .contains("请先唤醒任务、停止执行并关闭终端"),
        "commit 应因 active 检查失败，实际：{commit}"
    );

    core.stop(&task).unwrap();
    assert!(!core
        .events(&task, chunk.seq)
        .unwrap()
        .iter()
        .any(|event| { event.kind == "prompt.dispatching" || event.kind == "git.committed" }));
}

#[test]
fn model_invalid_json_and_stop_release_job_without_late_writes() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let task = core
        .create_with_engine(&repo_id, "中断", false, Some(kernel::ENGINE_ID))
        .unwrap();
    core.state(&task, "WORKING", "异常").unwrap();
    core.start(
        &task,
        Box::new(kernel::KernelWork::fixture("异常", repo.path()).unwrap()),
    )
    .unwrap();
    wait(&core, &task);
    let events = core.events(&task, 0).unwrap();
    assert!(events.iter().any(|event| event.data["chunk"]
        .as_str()
        .is_some_and(|text| text.contains("JSONL 格式无效"))));
    assert!(events.iter().any(|event| {
        event.kind == "kernel.interrupt"
            && event.data["kind"] == "model_error"
            && event.data["turnId"].is_string()
            && event.data["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("JSONL 格式无效"))
    }));
    core.start(
        &task,
        Box::new(kernel::KernelWork::fixture("等待", repo.path()).unwrap()),
    )
    .unwrap();
    let chunk = wait_event_after(&core, &task, events.last().unwrap().seq, "message.delta");
    let pid = chunk.data["chunk"].as_str().unwrap().parse().unwrap();
    assert!(process_alive(pid));
    core.stop(&task).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while process_alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!process_alive(pid));
    let stopped = core.events(&task, chunk.seq).unwrap();
    assert!(!stopped.iter().any(|event| event.kind == "kernel.usage"));
    assert!(stopped.iter().any(|event| {
        event.kind == "kernel.interrupt"
            && event.data["kind"] == "user_stop"
            && event.data["reason"] == "已停止"
    }));
    assert_eq!(core.task(&task).unwrap().state, "READY_FOR_REVIEW");
}

struct IdleWork;

impl Work for IdleWork {
    fn cancel(&mut self) {}
    fn join(self) {}
}

#[test]
fn kernel_interrupt_is_isolated_to_builtin_engine() -> Result<()> {
    let home = tempfile::tempdir()?;
    let repo = repo();
    let core = Core::open(home.path().to_owned())?;
    let repo_id = core.register(repo.path())?;
    let fixture = workspace::desktop()?;
    let acp_engine = core.add_engine("fixture", &fixture, &["--acp-fixture".into()])?;
    core.probe_engine(&acp_engine)?;
    let cases = [
        ("mock-acp", None),
        ("fixture", Some(acp_engine.as_str())),
        (kernel::ENGINE_ID, Some(kernel::ENGINE_ID)),
    ];
    let mut tasks = Vec::new();
    for (label, engine) in cases {
        let task = core.create_with_engine(&repo_id, label, false, engine)?;
        tasks.push((label, task.clone()));
        for (kind, action) in [
            ("user_stop", "stop"),
            ("user_cancel", "cancel"),
            ("model_error", "error"),
        ] {
            core.start(&task, Box::new(IdleWork))?;
            let turn = core.active_turn(&task).context("缺少活动轮次")?;
            let cursor = core.events(&task, 0)?.last().map_or(0, |event| event.seq);
            match action {
                "stop" => core.stop(&task)?,
                "cancel" => core.cancel(&task)?,
                _ => core.interrupt_with_kind(&task, Some(&turn), "model_error", "模型异常")?,
            }
            let events = core.events(&task, cursor)?;
            assert!(
                events.iter().any(|event| {
                    event.kind == "message.delta" && event.data["role"] == "system"
                }),
                "{label} {kind} 缺少旧系统提示"
            );
            let interrupts: Vec<_> = events
                .iter()
                .filter(|event| event.kind == "kernel.interrupt")
                .collect();
            if engine == Some(kernel::ENGINE_ID) {
                assert_eq!(interrupts.len(), 1, "{label} {kind}");
                assert_eq!(interrupts[0].data["kind"], kind);
                assert_eq!(interrupts[0].data["turnId"], turn);
                assert_eq!(
                    interrupts[0].data["reason"],
                    match action {
                        "stop" => "已停止",
                        "cancel" => "已取消",
                        _ => "模型异常",
                    }
                );
            } else {
                assert!(
                    interrupts.is_empty(),
                    "{label} {kind} 不应产生 kernel.interrupt"
                );
            }
        }
        core.state(&task, "WORKING", "重启前")?;
    }
    let cursors: Vec<_> = tasks
        .iter()
        .map(|(_, task)| {
            core.events(task, 0)
                .unwrap()
                .last()
                .map_or(0, |event| event.seq)
        })
        .collect();
    drop(core);
    let reopened = Core::open(home.path().to_owned())?;
    for ((label, task), cursor) in tasks.iter().zip(cursors) {
        let events = reopened.events(task, cursor)?;
        assert!(events
            .iter()
            .any(|event| { event.kind == "message.delta" && event.data["role"] == "system" }));
        let interrupts: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "kernel.interrupt")
            .collect();
        if *label == kernel::ENGINE_ID {
            assert_eq!(interrupts.len(), 1, "{label} crash_reopen");
            assert_eq!(interrupts[0].data["kind"], "crash_reopen");
            assert!(interrupts[0].data["turnId"].is_string());
        } else {
            assert!(
                interrupts.is_empty(),
                "{label} crash_reopen 不应产生 kernel.interrupt"
            );
        }
        assert_eq!(reopened.task(task)?.state, "READY_FOR_REVIEW");
    }
    Ok(())
}

#[test]
fn system_prompts_state_only_stable_contracts() {
    let repo = repo();
    let prefix = kernel::context_prefix(repo.path(), &kernel::tools()).unwrap();
    assert_eq!(prefix.len(), 3);
    assert!(prefix.iter().all(|message| message.role == "system"));
    assert_eq!(prefix[0].content, kernel::SYSTEM_PROMPT);
    assert_eq!(
        kernel::context_prefix(repo.path(), &kernel::tools()).unwrap()[0].content,
        kernel::SYSTEM_PROMPT
    );
    for phrase in [
        "工作区边界",
        "审批被拒绝",
        "没有终端工具",
        "一次只提一个调用",
        "自动附加的状态、记忆和技能块",
        "AGENTS.md",
    ] {
        assert!(
            kernel::SYSTEM_PROMPT.contains(phrase),
            "内核契约缺少：{phrase}"
        );
    }
    for phrase in [
        "AGENTS.md",
        "worktree",
        "approval",
        "never claim unverified results",
    ] {
        assert!(
            kernel::ACP_APPEND_PROMPT.contains(phrase),
            "ACP 追加契约缺少：{phrase}"
        );
    }
    // Per-turn facts must never enter the cache prefix or the ACP append
    // prompt; they belong in the latest user message tail via append_dynamic.
    // These are the exact markers emitted by kernel::dynamic_context.
    for marker in [
        "[Dynamic context]",
        "Timestamp:",
        "Task state:",
        "Branch:",
        "Engine:",
        "reasoning_effort:",
    ] {
        assert!(
            !kernel::SYSTEM_PROMPT.contains(marker),
            "内核契约含动态字段：{marker}"
        );
        assert!(
            !kernel::ACP_APPEND_PROMPT.contains(marker),
            "ACP 追加契约含动态字段：{marker}"
        );
    }
    // `[Dynamic context]` is the reserved marker for the user-tail block; the
    // stable prefix must never mention it, or fixture guards treat it as
    // dynamic context leaking into the cache prefix.
    assert!(!kernel::SYSTEM_PROMPT.contains("[Dynamic context]"));
    assert!(!prefix
        .iter()
        .any(|message| message.content.contains("[Dynamic context]\nTimestamp:")));
    assert!(!kernel::ACP_APPEND_PROMPT.contains("[Dynamic context]"));
}

#[test]
fn builtin_kernel_keeps_a_stable_prefix_and_runs_workspace_tools() {
    let repo = repo();
    fs::write(
        repo.path().join("AGENTS.md"),
        "# 仓库规则\n\n仅修改任务目录。\n",
    )
    .unwrap();
    fs::write(repo.path().join("notes.ts"), "const velaKernelProbe = 1;\n").unwrap();
    let tools = kernel::tools();
    let first = kernel::context_prefix(repo.path(), &tools).unwrap();
    let second = kernel::context_prefix(repo.path(), &tools).unwrap();
    assert!(first.len() >= 3);
    assert_eq!(first[0].content, second[0].content);
    assert_eq!(first[1].content, second[1].content);
    assert!(first.last().unwrap().content.contains("仅修改任务目录"));
    let dynamic = kernel::append_dynamic(first, "动态问题");
    assert_eq!(dynamic.len(), 4);
    assert!(dynamic.last().unwrap().content.ends_with("动态问题"));
    let glob = kernel::run_tool(repo.path(), "glob", &json!({"pattern":"notes.*"})).unwrap();
    assert!(glob["files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|file| file.as_str() == Some("notes.ts")));
    let grep = kernel::run_tool(repo.path(), "grep", &json!({"query":"velaKernelProbe"})).unwrap();
    assert_eq!(grep["matches"][0]["path"], "notes.ts");
    assert!(kernel::run_tool(repo.path(), "read_file", &json!({"path":"../outside"})).is_err());
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("outside.ts"), "privateProbe").unwrap();
    let link = repo.path().join("linked");
    junction::create(outside.path(), &link).unwrap();
    fs::write(repo.path().join(".env.local"), "privateProbe").unwrap();
    assert!(kernel::run_tool(repo.path(), "read_file", &json!({"path":".env.local"})).is_err());
    assert!(kernel::run_tool(
        repo.path(),
        "write_file",
        &json!({"path":"notes.ts","content":"no"})
    )
    .is_err());
    assert_eq!(
        kernel::run_tool(repo.path(), "grep", &json!({"query":"privateProbe"})).unwrap()["matches"],
        json!([])
    );
    assert_eq!(
        kernel::run_tool(repo.path(), "glob", &json!({"pattern":"outside.ts"})).unwrap()["files"],
        json!([])
    );
    junction::delete(link).unwrap();
}

#[test]
fn builtin_kernel_runs_a_task_through_normalized_events() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    fs::write(repo.path().join("notes.md"), "# note\n").unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let task = core
        .create_with_engine(&repo_id, "自研内核", false, Some(kernel::ENGINE_ID))
        .unwrap();
    assert_eq!(core.task(&task).unwrap().engine, kernel::ENGINE_ID);
    core.prompt(&task, "列出文件").unwrap();
    wait(&core, &task);
    let events = core.events(&task, 0).unwrap();
    assert!(events.iter().any(|event| event.kind == "kernel.context"));
    assert!(events
        .iter()
        .any(|event| event.kind == "tool.call" && event.data["name"] == "glob"));
    assert!(events.iter().any(|event| event.kind == "tool.result"));
    assert!(events.iter().any(|event| event.data["role"] == "agent"));
    assert!(core.remove_engine(kernel::ENGINE_ID).is_err());
}

#[test]
fn builtin_kernel_status_compact_and_usage_ledger() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let task = core
        .create_with_engine(&repo_id, "内核命令", false, Some(kernel::ENGINE_ID))
        .unwrap();
    for (text, marker) in [("/status", "status "), ("/compact", "compact ")] {
        core.prompt(&task, text).unwrap();
        wait(&core, &task);
        let events = core.events(&task, 0).unwrap();
        assert!(events.iter().any(|event| {
            event.data["role"] == "agent"
                && event.data["chunk"]
                    .as_str()
                    .is_some_and(|chunk| chunk.starts_with(marker))
        }));
    }
    let rows: i64 = core
        .db()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM usage_ledger WHERE task_id=?",
            [&task],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 2);
    assert_eq!(kernel::command("/status"), Some("status"));
    assert_eq!(kernel::command("/compact"), Some("compact"));
    assert!(kernel::command("hello").is_none());
}

#[test]
fn builtin_kernel_write_file_requires_approval_and_honors_session_grant() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let task = core
        .create_with_engine(&repo_id, "内核写入", false, Some(kernel::ENGINE_ID))
        .unwrap();
    let file = core.task(&task).unwrap().path.join("kernel.txt");
    core.prompt(&task, "写文件 kernel.txt 内容: hello").unwrap();
    let request = wait_event_after(&core, &task, 0, "permission.request");
    core.decide(request.data["reqId"].as_str().unwrap(), "deny")
        .unwrap();
    wait(&core, &task);
    assert!(!file.exists());
    let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
    core.prompt(&task, "写文件 kernel.txt 内容: hello").unwrap();
    let request = wait_event_after(&core, &task, cursor, "permission.request");
    core.decide(request.data["reqId"].as_str().unwrap(), "allow_once")
        .unwrap();
    wait(&core, &task);
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
    let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
    core.prompt(&task, "写文件 kernel.txt 内容: hello").unwrap();
    let request = wait_event_after(&core, &task, cursor, "permission.request");
    core.decide(request.data["reqId"].as_str().unwrap(), "allow_session")
        .unwrap();
    wait(&core, &task);
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
    let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
    core.prompt(&task, "写文件 kernel.txt 内容: hello").unwrap();
    wait(&core, &task);
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
    assert!(!core
        .events(&task, cursor)
        .unwrap()
        .iter()
        .any(|event| event.kind == "permission.request"));
    // 会话授权绑定内容哈希：同路径换内容重新审批（issue #95）。
    let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
    core.prompt(&task, "写文件 kernel.txt 内容: changed")
        .unwrap();
    let request = wait_event_after(&core, &task, cursor, "permission.request");
    assert_eq!(request.data["detail"]["kind"], "write_file");
    assert!(request.data["detail"].get("preview").is_none());
    let pending = core.pending_approval(&task).unwrap().unwrap();
    assert_eq!(
        pending.detail.as_ref().unwrap()["preview"].as_str(),
        Some("changed")
    );
    core.decide(request.data["reqId"].as_str().unwrap(), "deny")
        .unwrap();
    wait(&core, &task);
    assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
    // 敏感路径不提供会话授权，每次单独确认（issue #95）。
    let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
    core.prompt(&task, "写文件 AGENTS.md 内容: injected")
        .unwrap();
    let request = wait_event_after(&core, &task, cursor, "permission.request");
    assert_eq!(request.data["allowSessionOption"], false);
    assert_eq!(request.data["detail"]["sensitive"], true);
    assert!(core
        .decide(request.data["reqId"].as_str().unwrap(), "allow_session")
        .is_err());
    core.decide(request.data["reqId"].as_str().unwrap(), "deny")
        .unwrap();
    wait(&core, &task);
    assert!(!core.task(&task).unwrap().path.join("AGENTS.md").exists());
}

#[test]
fn acp_probe_verifies_permission_coverage_and_rejects_non_adapters() {
    let home = tempfile::tempdir().unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let fixture = workspace::desktop().unwrap();
    let fixture = core
        .add_engine("fixture", &fixture, &["--acp-fixture".into()])
        .unwrap();
    let verified = core.probe_engine(&fixture).unwrap();
    assert_eq!(verified.status, "verified");
    assert_eq!(verified.protocol, Some(1));
    assert!(verified.reason.contains("写入审批=true"));
    let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32")
        .join("cmd.exe");
    let failed = core
        .add_engine("not-acp", &shell, &["/c".into(), "exit".into()])
        .unwrap();
    let failed = core.probe_engine(&failed).unwrap();
    assert_eq!(failed.status, "failed");
    assert!(failed.reason.contains("超时") || failed.reason.contains("退出"));
    assert!(core
        .add_engine("relative", Path::new("vela.exe"), &[])
        .is_err());
    assert!(core.probe_engine("missing").is_err());
    assert!(core.remove_engine("mock-acp").is_err());
}

#[test]
fn acp_failed_load_rebuilds_only_prior_turns() {
    check_failed_load(true);
}

#[test]
fn acp_failed_load_stops_when_recovery_is_unavailable() {
    check_failed_load(false);
}

fn check_failed_load(supports_system: bool) {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let fixture = workspace::desktop().unwrap();
    let mut args = vec!["--acp-fixture".into(), "--fail-load".into()];
    if !supports_system {
        args.push("--no-system".into());
    }
    let engine = core.add_engine("fixture", &fixture, &args).unwrap();
    core.probe_engine(&engine).unwrap();
    let task = core
        .create_with_engine(&repo_id, "恢复", false, Some(&engine))
        .unwrap();
    core.prompt(&task, "上一轮").unwrap();
    wait(&core, &task);
    let original = core.external_session(&task).unwrap().unwrap();
    let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
    core.prompt(&task, "本轮唯一标记").unwrap();
    wait(&core, &task);
    let events = core.events(&task, cursor).unwrap();
    let session = events.iter().find(|event| event.kind == "acp.session");
    let recovered = events.iter().find(|event| event.kind == "acp.recovered");
    let reply = events.iter().find(|event| event.data["role"] == "agent");
    if supports_system {
        assert_eq!(session.unwrap().data["restored"], false);
        assert_eq!(recovered.unwrap().data["previousSession"], original);
        assert_ne!(core.external_session(&task).unwrap().unwrap(), original);
        let text = reply.unwrap().data["chunk"].as_str().unwrap();
        assert!(text.contains("上一轮"));
        assert_eq!(text.matches("本轮唯一标记").count(), 1);
    } else {
        assert!(session.is_none() && recovered.is_none() && reply.is_none());
        assert_eq!(core.external_session(&task).unwrap().unwrap(), original);
        assert!(events.iter().any(|event| event.data["role"] == "system"
            && event.data["chunk"].as_str().unwrap().contains("无法回退")));
    }
}

#[test]
fn verified_acp_engine_runs_a_task_and_unverified_engines_cannot_be_selected() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let fixture = workspace::desktop().unwrap();
    let engine = core
        .add_engine("fixture", &fixture, &["--acp-fixture".into()])
        .unwrap();
    core.probe_engine(&engine).unwrap();
    let task = core
        .create_with_engine(&repo_id, "ACP 任务", false, Some(&engine))
        .unwrap();
    assert_eq!(core.task(&task).unwrap().engine, engine);
    core.prompt(&task, "你好").unwrap();
    wait(&core, &task);
    let events = core.events(&task, 0).unwrap();
    assert!(events.iter().any(|event| {
        event.data["role"] == "agent"
            && event.data["chunk"]
                .as_str()
                .is_some_and(|text| text.contains("收到：你好"))
    }));
    let cursor = events.last().unwrap().seq;
    core.prompt(&task, "第二次").unwrap();
    wait(&core, &task);
    let restored = core.events(&task, cursor).unwrap();
    assert!(restored
        .iter()
        .any(|event| event.kind == "acp.session" && event.data["restored"] == true));
    let cursor = restored.last().unwrap().seq;
    core.prompt(&task, "写文件").unwrap();
    let request = wait_event_after(&core, &task, cursor, "permission.request");
    core.queue(&task, "排队第一条").unwrap();
    core.queue(&task, "排队第二条").unwrap();
    core.decide(request.data["reqId"].as_str().unwrap(), "deny")
        .unwrap();
    wait(&core, &task);
    let replies = core.events(&task, request.seq).unwrap();
    let replies: Vec<_> = replies
        .iter()
        .filter(|event| event.data["role"] == "agent")
        .map(|event| event.data["chunk"].as_str().unwrap())
        .collect();
    assert_eq!(replies, ["收到：排队第一条", "收到：排队第二条"]);
    // Successfully transmitted queued prompts are recorded as sent
    // exactly once each.
    let sent: Vec<_> = core
        .events(&task, request.seq)
        .unwrap()
        .iter()
        .filter(|event| event.data["queued"] == true)
        .map(|event| event.data["chunk"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(sent, ["排队第一条", "排队第二条"]);
    let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32")
        .join("cmd.exe");
    let bad = core
        .add_engine("bad", &shell, &["/c".into(), "exit".into()])
        .unwrap();
    core.probe_engine(&bad).unwrap();
    assert!(core
        .create_with_engine(&repo_id, "bad", false, Some(&bad))
        .is_err());
}

#[test]
fn acp_queued_follow_up_is_not_sent_when_adapter_fails_to_initialize() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let fixture = workspace::desktop().unwrap();
    // The adapter initializes for the first turn, then fails to
    // initialize for the queued turn's fresh process.
    let engine = core
        .add_engine(
            "fixture",
            &fixture,
            &[
                "--acp-fixture".into(),
                "--fail-initialize-after-first".into(),
            ],
        )
        .unwrap();
    core.probe_engine(&engine).unwrap();
    let task = core
        .create_with_engine(&repo_id, "ACP 排队失败", false, Some(&engine))
        .unwrap();
    core.prompt(&task, "写文件").unwrap();
    let request = wait_event(&core, &task, "permission.request");
    core.queue(&task, "排队追问").unwrap();
    core.queue(&task, "排队第二条").unwrap();
    core.decide(request.data["reqId"].as_str().unwrap(), "deny")
        .unwrap();
    // The queued turn's adapter cannot initialize: the follow-up must
    // settle as delivery-unknown, never as a sent user message, and
    // the still-queued second prompt is cancelled.
    wait_event_after(&core, &task, request.seq, "prompt.delivery_unknown");
    wait(&core, &task);
    let events = core.events(&task, request.seq).unwrap();
    assert!(
        !events.iter().any(|event| event.data["queued"] == true),
        "未送达的追问不得写入已发送对话：{events:?}"
    );
    let unknown: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "prompt.delivery_unknown")
        .map(|event| event.data["text"].as_str().unwrap())
        .collect();
    assert_eq!(unknown, ["排队追问"]);
    let cancelled: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "prompt.cancelled")
        .map(|event| event.data["text"].as_str().unwrap())
        .collect();
    assert_eq!(cancelled, ["排队第二条"]);
}

#[test]
fn acp_permission_denial_prevents_writes_and_allow_once_permits_one_write() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let fixture = workspace::desktop().unwrap();
    let engine = core
        .add_engine("fixture", &fixture, &["--acp-fixture".into()])
        .unwrap();
    core.probe_engine(&engine).unwrap();
    let task = core
        .create_with_engine(&repo_id, "ACP 审批", false, Some(&engine))
        .unwrap();
    let file = repo.path().join("vela-acp-probe.txt");
    for allow in [false, true] {
        let cursor = core
            .events(&task, 0)
            .unwrap()
            .last()
            .map_or(0, |event| event.seq);
        core.prompt(&task, "写文件").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let request = loop {
            if let Some(event) = core
                .events(&task, cursor)
                .unwrap()
                .into_iter()
                .rev()
                .find(|event| event.kind == "permission.request")
            {
                break event;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        };
        core.decide(
            request.data["reqId"].as_str().unwrap(),
            if allow { "allow_once" } else { "deny" },
        )
        .unwrap();
        wait(&core, &task);
        if allow {
            assert_eq!(fs::read_to_string(&file).unwrap(), "probe");
            fs::remove_file(&file).unwrap();
        } else {
            assert!(!file.exists());
        }
    }
}

#[test]
fn approvals_match_only_the_active_turn_and_exact_grant_target() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let task = core.create(&repo_id, "授权范围", false).unwrap();
    let (cancel, stopped) = std::sync::mpsc::channel();
    core.start(&task, Box::new(jobs::Cancel(cancel, stopped)))
        .unwrap();
    core.set_policy("private:*", "Deny", "保护私有目录")
        .unwrap();
    let target = "edit:notes_1%";
    let answer = core
        .request_approval(&task, None, "first", target, true)
        .unwrap();
    let first = core
        .events(&task, 0)
        .unwrap()
        .into_iter()
        .find(|event| event.data["reqId"] == "first")
        .unwrap();
    assert_eq!(first.data["ruleName"], "NATIVE_APPROVAL");
    assert!(first.data.get("turnId").is_none() && first.data.get("callId").is_none());
    core.decide("first", "allow_session").unwrap();
    assert_eq!(answer.blocking_recv().unwrap(), "allow_session");
    assert!(core
        .request_approval(&task, Some("stale"), "old", target, true)
        .is_err());
    for other in ["edit:notesA1%", "edit:notes_1%.txt", "other:edit:notes_1%"] {
        let request = id();
        let answer = core
            .request_approval(&task, None, &request, other, true)
            .unwrap();
        core.decide(&request, "deny").unwrap();
        assert_eq!(answer.blocking_recv().unwrap(), "deny");
    }
    let rule = core.set_policy("edit:*", "Ask", "逐次确认").unwrap();
    core.set_policy("*", "Allow", "普通操作").unwrap();
    let answer = core
        .request_approval(&task, None, "ask", target, true)
        .unwrap();
    let request = core
        .events(&task, 0)
        .unwrap()
        .into_iter()
        .find(|event| event.data["reqId"] == "ask")
        .unwrap();
    assert_eq!(request.data["ruleName"], rule);
    assert_eq!(request.data["reason"], "逐次确认");
    core.set_policy("edit:*", "Deny", "禁止编辑").unwrap();
    core.decide("ask", "allow_once").unwrap();
    assert_eq!(answer.blocking_recv().unwrap(), "deny");
    assert_eq!(core.ask(&task, "again", target).unwrap(), "deny");
    core.stop(&task).unwrap();
    assert!(core
        .request_approval(&task, None, "late", target, true)
        .is_err());
}

#[test]
fn approval_timeout_settles_non_kernel_pending_as_deny() {
    // ACP approvals have no kernel call; their timeout must
    // still settle the pending entry exactly once (issue #117),
    // so a late click cannot revive an abandoned approval.
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let task = core.create(&repo_id, "ACP 审批超时", false).unwrap();
    let (cancel, stopped) = std::sync::mpsc::channel();
    core.start(&task, Box::new(jobs::Cancel(cancel, stopped)))
        .unwrap();
    let turn = core.active_turn(&task).unwrap();
    let answer = core
        .request_approval(
            &task,
            Some(&turn),
            "acp-timeout",
            "acp:edit:notes.txt",
            true,
        )
        .unwrap();
    core.decide_from(
        "acp-timeout",
        "deny",
        DecisionSource::Timeout {
            task: &task,
            turn: &turn,
        },
    )
    .unwrap();
    assert_eq!(answer.blocking_recv().unwrap(), "deny");
    assert!(core.pending_approval(&task).unwrap().is_none());
    let decision = core
        .events(&task, 0)
        .unwrap()
        .into_iter()
        .find(|event| event.kind == "permission.decision" && event.data["reqId"] == "acp-timeout")
        .unwrap();
    assert_eq!(decision.data["decision"], "deny");
    assert_eq!(decision.data["decidedBy"], "timeout");
    assert_eq!(decision.data["reason"], "审批超时");
    assert!(core.decide("acp-timeout", "allow_once").is_err());
    core.stop(&task).unwrap();
}

#[test]
fn removing_missing_engine_mcp_or_policy_errors_instead_of_fake_success() {
    // issue #170：id 过期/打错时 DELETE 影响 0 行，不得报删除成功，
    // 也不得推进 revision 让界面误以为状态已变化。
    let home = tempfile::tempdir().unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let revision = core.revision();
    assert!(core.remove_engine("missing-engine").is_err());
    assert!(core.remove_mcp("missing-mcp").is_err());
    assert!(core.remove_policy("missing-policy").is_err());
    assert_eq!(core.revision(), revision);

    {
        let db = core.db().unwrap();
        db.execute(
            "INSERT INTO engine_profiles(id,name,command,args_json,env_json,status,digest,reason,updated_at) VALUES('engine-1','引擎','/bin/true','[]','{}','unverified','','',0)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO mcp_profiles(id,name,command,args_json,preset,status,digest,reason,updated_at) VALUES('mcp-1','MCP','/bin/true','[]','','unverified','','',0)",
            [],
        )
        .unwrap();
    }
    let policy = core.set_policy("mcp:*", "Deny", "禁止派发").unwrap();
    core.remove_engine("engine-1").unwrap();
    core.remove_mcp("mcp-1").unwrap();
    core.remove_policy(&policy).unwrap();
    // 已删除后再删同样必须报错，而不是假成功。
    assert!(core.remove_engine("engine-1").is_err());
    assert!(core.remove_mcp("mcp-1").is_err());
    assert!(core.remove_policy(&policy).is_err());
}

#[test]
fn policy_pattern_star_wildcard_and_percent_underscore_are_literal() {
    // 界面提示的 `*` 必须真的通配（旧版 LIKE 里只是字面量，Deny 静默失效）
    assert!(approvals::policy_pattern_matches(
        "mcp:prompt_send:*",
        "mcp:prompt_send:task-1",
        false
    ));
    assert!(approvals::policy_pattern_matches("*", "anything", false));
    assert!(approvals::policy_pattern_matches("a*c", "abbbc", false));
    assert!(!approvals::policy_pattern_matches("a*c", "abbbd", false));
    // `%`、`_` 是字面量，精确 Allow 不得被放大成通配
    assert!(approvals::policy_pattern_matches(
        "edit:notes_1%",
        "edit:notes_1%",
        false
    ));
    assert!(!approvals::policy_pattern_matches(
        "edit:notes_1%",
        "edit:notesA1xyz",
        false
    ));
    assert!(!approvals::policy_pattern_matches(
        "edit:%",
        "edit:anything",
        false
    ));
    // 大小写敏感（LIKE 对 ASCII 不敏感）
    assert!(!approvals::policy_pattern_matches(
        "MCP:*",
        "mcp:prompt_send:t",
        false
    ));
    // `?` 单字符，`\\*` 是字面星号
    assert!(approvals::policy_pattern_matches(
        "edit:notes?",
        "edit:notes1",
        false
    ));
    assert!(!approvals::policy_pattern_matches(
        "edit:notes?",
        "edit:notes12",
        false
    ));
    assert!(approvals::policy_pattern_matches(
        "edit:notes\\*",
        "edit:notes*",
        false
    ));
    assert!(!approvals::policy_pattern_matches(
        "edit:notes\\*",
        "edit:notes1",
        false
    ));
}

#[test]
fn legacy_like_policy_patterns_migrate_without_losing_deny() {
    let home = tempfile::tempdir().unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    {
        let db = core.db().unwrap();
        for (id, pattern) in [
            ("legacy-percent", "kernel:vela_create:%"),
            ("legacy-star", "mcp:prompt_send:*"),
            ("legacy-underscore", "edit:notes_1%"),
        ] {
            db.execute(
                "INSERT INTO operator_policies(id,scope,action_pattern,decision,reason,created_at,pattern_syntax) VALUES(?1,'global',?2,'Deny','旧版规则',1,0)",
                params![id, pattern],
            )
            .unwrap();
        }
        approvals::migrate_legacy_policy_patterns(&db).unwrap();
        let mut stmt = db
            .prepare("SELECT action_pattern FROM operator_policies")
            .unwrap();
        let patterns: Vec<String> = stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        drop(stmt);
        assert!(patterns.contains(&"kernel:vela?create:*".to_owned()));
        assert!(patterns.contains(&"mcp:prompt?send:*".to_owned()));
        assert!(patterns.contains(&"edit:notes?1*".to_owned()));
        // 迁移后旧 Deny 仍命中，且按直觉写的 `*` 规则开始生效
        assert_eq!(
            approvals::evaluate(&db, "kernel:vela_create:标题")
                .unwrap()
                .unwrap()
                .0,
            "legacy-percent"
        );
        assert_eq!(
            approvals::evaluate(&db, "mcp:prompt_send:task-1")
                .unwrap()
                .unwrap()
                .0,
            "legacy-star"
        );
    }
    // 新写入的精确 pattern 含 `%_` 时不通配
    core.set_policy("file:read_1%", "Allow", "精确允许")
        .unwrap();
    let db = core.db().unwrap();
    assert!(approvals::evaluate(&db, "file:read_1%").unwrap().is_some());
    assert!(approvals::evaluate(&db, "file:readA1xyz")
        .unwrap()
        .is_none());
}

#[test]
fn legacy_allow_star_migrates_to_literal_not_wildcard() {
    // 旧版 LIKE 下 `*` 是字面量：旧 Allow `mcp:prompt_send:*` 从未命中，
    // 迁移后不得放大成通配免审通道（issue #224）；Deny/Ask 的 `*` 仍按
    // 界面直觉转通配，旧 `%` 本就是通配、迁移后保持通配。
    let home = tempfile::tempdir().unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let db = core.db().unwrap();
    for (id, pattern, decision) in [
        ("legacy-allow-star", "mcp:prompt_send:*", "Allow"),
        ("legacy-allow-write", "kernel:write_file:*", "Allow"),
        ("legacy-ask-star", "mcp:ask_send:*", "Ask"),
        ("legacy-allow-percent", "file:read:%", "Allow"),
    ] {
        db.execute(
            "INSERT INTO operator_policies(id,scope,action_pattern,decision,reason,created_at,pattern_syntax) VALUES(?1,'global',?2,?3,'旧版规则',1,0)",
            params![id, pattern, decision],
        )
        .unwrap();
    }
    approvals::migrate_legacy_policy_patterns(&db).unwrap();
    let migrated = |id: &str| {
        db.query_row(
            "SELECT action_pattern FROM operator_policies WHERE id=?1",
            [id],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
    };
    assert_eq!(migrated("legacy-allow-star"), "mcp:prompt?send:\\*");
    assert_eq!(migrated("legacy-allow-write"), "kernel:write?file:\\*");
    assert_eq!(migrated("legacy-ask-star"), "mcp:ask?send:*");
    assert_eq!(migrated("legacy-allow-percent"), "file:read:*");
    // 迁移后的 Allow 只命中字面 `*`，不放行任意任务/任意路径
    assert!(approvals::evaluate(&db, "mcp:prompt_send:task-1")
        .unwrap()
        .is_none());
    assert!(approvals::evaluate(&db, "kernel:write_file:AGENTS.md")
        .unwrap()
        .is_none());
    assert_eq!(
        approvals::evaluate(&db, "mcp:prompt_send:*")
            .unwrap()
            .unwrap()
            .1,
        "Allow"
    );
    // Ask 的 `*` 与 Allow 的旧 `%` 迁移后仍通配
    assert_eq!(
        approvals::evaluate(&db, "mcp:ask_send:task-1")
            .unwrap()
            .unwrap()
            .1,
        "Ask"
    );
    assert_eq!(
        approvals::evaluate(&db, "file:read:anything")
            .unwrap()
            .unwrap()
            .1,
        "Allow"
    );
}

#[test]
fn legacy_uppercase_policy_migration_keeps_ascii_case_insensitive() {
    // 旧版 LIKE 对 ASCII 大小写不敏感：含大写字母的旧 Deny/Ask 迁移后若变
    // 大小写敏感，会不再命中小写 target 而静默失效（issue #226）。迁移结果
    // 标 pattern_syntax=2 保留不敏感；新建规则仍大小写敏感。旧 Allow 的
    // 不敏感本就实际生效，保留它不算放大授权（与 #224 的字面 `*` 不同）。
    let home = tempfile::tempdir().unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let db = core.db().unwrap();
    for (id, pattern, decision) in [
        ("legacy-upper-deny", "MCP:%", "Deny"),
        ("legacy-mixed-deny", "Kernel:Vela_Create:%", "Deny"),
        ("legacy-upper-file", "kernel:WRITE_FILE:AGENTS.MD", "Deny"),
        ("legacy-upper-allow", "FILE:READ:%", "Allow"),
        ("legacy-nonascii", "edit:\u{c4}nderung%", "Deny"),
    ] {
        db.execute(
            "INSERT INTO operator_policies(id,scope,action_pattern,decision,reason,created_at,pattern_syntax) VALUES(?1,'global',?2,?3,'旧版规则',1,0)",
            params![id, pattern, decision],
        )
        .unwrap();
    }
    approvals::migrate_legacy_policy_patterns(&db).unwrap();
    let syntax: i64 = db
        .query_row(
            "SELECT pattern_syntax FROM operator_policies WHERE id='legacy-upper-deny'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(syntax, 2);
    // 迁移后的大写 Deny 仍命中小写 target
    assert_eq!(
        approvals::evaluate(&db, "mcp:prompt_send:task-1")
            .unwrap()
            .unwrap()
            .0,
        "legacy-upper-deny"
    );
    assert_eq!(
        approvals::evaluate(&db, "kernel:vela_create:标题")
            .unwrap()
            .unwrap()
            .0,
        "legacy-mixed-deny"
    );
    assert_eq!(
        approvals::evaluate(&db, "kernel:write_file:agents.md")
            .unwrap()
            .unwrap()
            .0,
        "legacy-upper-file"
    );
    // 旧 Allow 的大小写不敏感本就生效，迁移后保持
    assert_eq!(
        approvals::evaluate(&db, "file:read:notes.txt")
            .unwrap()
            .unwrap()
            .1,
        "Allow"
    );
    // 只保留 ASCII 不敏感（与 SQLite LIKE 一致）：非 ASCII 大小写仍敏感
    assert!(approvals::evaluate(&db, "edit:\u{e4}nderung")
        .unwrap()
        .is_none());
    assert!(approvals::evaluate(&db, "edit:\u{c4}nderung")
        .unwrap()
        .is_some());
    drop(db);
    // 新建规则大小写敏感，不受旧规则标记影响
    core.set_policy("ACP:*", "Deny", "新规则").unwrap();
    let db = core.db().unwrap();
    assert!(approvals::evaluate(&db, "acp:prompt_send:task-1")
        .unwrap()
        .is_none());
    assert!(approvals::evaluate(&db, "ACP:prompt_send:task-1")
        .unwrap()
        .is_some());
}

#[test]
fn beta1_migrated_policies_are_remediated_on_open() {
    // v0.2.0-beta.1 已把旧 LIKE 规则迁移为 pattern_syntax=1：字面 `*`
    // 被写成通配、ASCII 大小写不敏感丢失，与当时新建规则不可区分
    // （issue #409）。经 Core::open 重开后：Deny/Ask 恢复不敏感，
    // 含未转义 `*` 的 Allow 降级为 Ask 待复核，无 `*`/已转义的 Allow
    // 不受影响；新建规则标 3，通配与大小写敏感都不被误伤。
    let home = tempfile::tempdir().unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    {
        let db = core.db().unwrap();
        for (id, pattern, decision) in [
            ("beta-deny", "MCP:*", "Deny"),
            ("beta-ask", "Kernel:Ask:*", "Ask"),
            ("beta-allow-star", "kernel:write?file:*", "Allow"),
            ("beta-allow-plain", "file:read:notes.txt", "Allow"),
            ("beta-allow-escaped", "file:read:\\*", "Allow"),
        ] {
            db.execute(
                "INSERT INTO operator_policies(id,scope,action_pattern,decision,reason,created_at,pattern_syntax) VALUES(?1,'global',?2,?3,'beta.1 已迁移规则',1,1)",
                params![id, pattern, decision],
            )
            .unwrap();
        }
    }
    drop(core);
    let core = Core::open(home.path().to_owned()).unwrap();
    let db = core.db().unwrap();
    let syntax = |id: &str| {
        db.query_row(
            "SELECT pattern_syntax FROM operator_policies WHERE id=?1",
            [id],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(syntax("beta-deny"), 2);
    assert_eq!(syntax("beta-ask"), 2);
    assert_eq!(syntax("beta-allow-star"), 1);
    // 含大写的旧 Deny/Ask 恢复命中小写 target，不再静默失效
    assert_eq!(
        approvals::evaluate(&db, "mcp:prompt_send:task-1")
            .unwrap()
            .unwrap()
            .1,
        "Deny"
    );
    assert_eq!(
        approvals::evaluate(&db, "kernel:ask:task-1")
            .unwrap()
            .unwrap()
            .1,
        "Ask"
    );
    // 被放大的 Allow 不再免审：降级 Ask 且原因说明复核方式
    let downgraded = approvals::evaluate(&db, "kernel:write_file:AGENTS.md")
        .unwrap()
        .unwrap();
    assert_eq!(downgraded.0, "beta-allow-star");
    assert_eq!(downgraded.1, "Ask");
    assert!(downgraded.2.contains("旧版策略待复核"));
    // 无通配与字面转义的存量 Allow 保持免审
    assert_eq!(
        approvals::evaluate(&db, "file:read:notes.txt")
            .unwrap()
            .unwrap()
            .1,
        "Allow"
    );
    assert_eq!(
        approvals::evaluate(&db, "file:read:*").unwrap().unwrap().1,
        "Allow"
    );
    assert!(approvals::evaluate(&db, "file:read:other.txt")
        .unwrap()
        .is_none());
    drop(db);
    // 策略列表只给待复核的存量 Allow 打标记
    let policies = core.policies().unwrap();
    let review = |id: &str| {
        policies.iter().find(|policy| policy["id"] == id).unwrap()["legacyReview"]
            .as_bool()
            .unwrap()
    };
    assert!(review("beta-allow-star"));
    assert!(!review("beta-allow-plain"));
    assert!(!review("beta-deny"));
    // 新建规则标 3：有意写的 Allow 通配正常免审、Deny 大小写敏感，
    // 且重开后不被补救逻辑改写
    core.set_policy("shell:send:*", "Allow", "新规则").unwrap();
    core.set_policy("ACP:*", "Deny", "新规则").unwrap();
    drop(core);
    let core = Core::open(home.path().to_owned()).unwrap();
    let db = core.db().unwrap();
    assert_eq!(
        approvals::evaluate(&db, "shell:send:task-1")
            .unwrap()
            .unwrap()
            .1,
        "Allow"
    );
    assert!(approvals::evaluate(&db, "acp:prompt_send:task-1")
        .unwrap()
        .is_none());
    assert_eq!(
        approvals::evaluate(&db, "ACP:prompt_send:task-1")
            .unwrap()
            .unwrap()
            .1,
        "Deny"
    );
}

#[test]
fn operator_deny_is_loud_and_session_grants_cannot_override_it() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let fixture = workspace::desktop().unwrap();
    let engine = core
        .add_engine("fixture", &fixture, &["--acp-fixture".into()])
        .unwrap();
    core.probe_engine(&engine).unwrap();
    let task = core
        .create_with_engine(&repo_id, "策略", false, Some(&engine))
        .unwrap();
    core.prompt(&task, "写文件").unwrap();
    let request = wait_event(&core, &task, "permission.request");
    core.decide(request.data["reqId"].as_str().unwrap(), "allow_session")
        .unwrap();
    wait(&core, &task);
    let policy = core
        .set_policy("*vela-acp-probe.txt*", "Deny", "L3 禁止写入探针文件")
        .unwrap();
    let grants: i64 = core
        .db()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM session_grants", [], |row| row.get(0))
        .unwrap();
    assert_eq!(grants, 1);
    let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
    core.prompt(&task, "写文件").unwrap();
    wait(&core, &task);
    let events = core.events(&task, cursor).unwrap();
    let decision = events
        .iter()
        .find(|event| event.kind == "permission.decision")
        .unwrap();
    assert_eq!(decision.data["decision"], "deny");
    assert_eq!(decision.data["decidedBy"], "operator_policy");
    assert_eq!(decision.data["rule"], policy);
    assert_eq!(decision.data["reason"], "L3 禁止写入探针文件");
    assert!(!events
        .iter()
        .any(|event| event.kind == "permission.request"));
    assert!(events
        .iter()
        .any(|event| event.data["chunk"].as_str() == Some("L3 硬拦截：L3 禁止写入探针文件")));
    assert_eq!(core.policies().unwrap().len(), 1);
    core.remove_policy(&policy).unwrap();
    assert!(core.policies().unwrap().is_empty());
}

#[test]
fn allow_session_grant_reuses_approval_without_a_new_prompt() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let fixture = workspace::desktop().unwrap();
    let engine = core
        .add_engine("fixture", &fixture, &["--acp-fixture".into()])
        .unwrap();
    core.probe_engine(&engine).unwrap();
    let task = core
        .create_with_engine(&repo_id, "会话授权", false, Some(&engine))
        .unwrap();
    core.prompt(&task, "写文件").unwrap();
    let request = wait_event(&core, &task, "permission.request");
    core.decide(request.data["reqId"].as_str().unwrap(), "allow_session")
        .unwrap();
    wait(&core, &task);
    let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
    core.prompt(&task, "写文件").unwrap();
    wait(&core, &task);
    let events = core.events(&task, cursor).unwrap();
    assert!(!events
        .iter()
        .any(|event| event.kind == "permission.request"));
    assert!(events.iter().any(|event| {
        event.kind == "permission.decision" && event.data["decidedBy"] == "session_grant"
    }));
    assert!(repo.path().join("vela-acp-probe.txt").exists());
    let policies: i64 = core
        .db()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM operator_policies", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(policies, 0, "会话授权不得修改全局策略");
    let grants: i64 = core
        .db()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM session_grants", [], |row| row.get(0))
        .unwrap();
    assert_eq!(grants, 1);
}

#[test]
fn verified_mcp_server_is_not_exposed_directly_to_acp_sessions() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let templates = core.mcp_templates();
    assert_eq!(templates.len(), 2);
    assert!(templates.iter().any(|template| template.preset == "serena"));
    assert!(templates
        .iter()
        .any(|template| template.preset == "playwright"));
    let repo_id = core.register(repo.path()).unwrap();
    let fixture = workspace::desktop().unwrap();
    let mcp = core
        .add_mcp("fixture", &fixture, &["--mcp-fixture".into()], "test")
        .unwrap();
    let mcp = core.probe_mcp(&mcp).unwrap();
    assert_eq!(mcp.status, "verified");
    assert_eq!(mcp.protocol.as_deref(), Some(mcp::PROTOCOL));
    assert!(mcp.reason.contains("tools=1"));
    let engine = core
        .add_engine("fixture", &fixture, &["--acp-fixture".into()])
        .unwrap();
    core.probe_engine(&engine).unwrap();
    let task = core
        .create_with_engine(&repo_id, "MCP", false, Some(&engine))
        .unwrap();
    core.prompt(&task, "你好").unwrap();
    wait(&core, &task);
    assert!(core
        .events(&task, 0)
        .unwrap()
        .iter()
        .any(|event| { event.kind == "acp.session" && event.data["mcpServers"] == 0 }));
    let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32")
        .join("cmd.exe");
    let bad = core
        .add_mcp("bad", &shell, &["/c".into(), "exit".into()], "")
        .unwrap();
    assert_eq!(core.probe_mcp(&bad).unwrap().status, "failed");
}

#[test]
fn mcp_tools_call_uses_approval_and_session_grant() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let fixture = workspace::desktop().unwrap();
    let server = core
        .add_mcp("fixture", &fixture, &["--mcp-fixture".into()], "test")
        .unwrap();
    core.probe_mcp(&server).unwrap();
    let task = core.create(&repo_id, "MCP 调用", false).unwrap();
    let (cancel, stopped) = std::sync::mpsc::channel();
    core.start(&task, Box::new(jobs::Cancel(cancel, stopped)))
        .unwrap();
    assert!(core.mcp_call(&task, &server, "echo", &json!({})).is_err());
    fs::write(
        repo.path().join(".vela.yaml"),
        format!("mcpServers: [{server}]\n"),
    )
    .unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let worker = core.clone();
    let call_task = task.clone();
    let call_server = server.clone();
    let call = std::thread::spawn(move || {
        worker.mcp_call(&call_task, &call_server, "echo", &json!({"text":"你好"}))
    });
    let request = wait_event(&core, &task, "permission.request");
    assert!(request.data["target"].as_str().unwrap().contains("echo"));
    core.decide(request.data["reqId"].as_str().unwrap(), "allow_session")
        .unwrap();
    let result = call.join().unwrap().unwrap();
    assert_eq!(result["content"][0]["text"], "echo:你好");
    let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
    let second = core
        .mcp_call(&task, &server, "echo", &json!({"text":"你好"}))
        .unwrap();
    assert_eq!(second["content"][0]["text"], "echo:你好");
    let events = core.events(&task, cursor).unwrap();
    assert!(!events
        .iter()
        .any(|event| event.kind == "permission.request"));
    assert!(events.iter().any(|event| {
        event.kind == "permission.decision" && event.data["decidedBy"] == "session_grant"
    }));
    core.stop(&task).unwrap();
}

#[test]
fn mcp_call_revalidates_after_approval() {
    // Issue #191: 审批前 validate 通过后，等待期间相对路径组件被
    // 换成指向 worktree 外的 junction，审批后必须重跑 validate
    // 拒绝 spawn；preset/protocol 在等待期间被改同样拒绝。
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.txt"), "outside\n").unwrap();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let fixture = workspace::desktop().unwrap();
    // fixture 只提供 echo，serena 预设探针要求 search_for_pattern，
    // 故先以 test 预设探针通过，再把行 preset 改为 serena，
    // 模拟已注册核验的 Serena 服务器（digest 不覆盖 preset）。
    let server = core
        .add_mcp("fixture", &fixture, &["--mcp-fixture".into()], "test")
        .unwrap();
    assert_eq!(core.probe_mcp(&server).unwrap().status, "verified");
    core.db()
        .unwrap()
        .execute(
            "UPDATE mcp_profiles SET preset='serena' WHERE id=?",
            [&server],
        )
        .unwrap();
    fs::write(
        repo.path().join(".vela.yaml"),
        format!("mcpServers: [{server}]\n"),
    )
    .unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let task = core.create(&repo_id, "MCP 复核", false).unwrap();
    let (cancel, stopped) = std::sync::mpsc::channel();
    core.start(&task, Box::new(jobs::Cancel(cancel, stopped)))
        .unwrap();
    let linked = repo.path().join("linked");
    fs::create_dir(&linked).unwrap();
    fs::write(linked.join("inside.txt"), "inside\n").unwrap();

    let call = |core: &Arc<Core>| {
        let worker = core.clone();
        let call_task = task.clone();
        let call_server = server.clone();
        std::thread::spawn(move || {
            worker.mcp_call(
                &call_task,
                &call_server,
                "search_for_pattern",
                &json!({"relative_path":"linked","substring_pattern":"inside"}),
            )
        })
    };

    // 1) 审批窗口内目录被换成指向 worktree 外的 junction。
    let handle = call(&core);
    let request = wait_event(&core, &task, "permission.request");
    fs::remove_dir_all(&linked).unwrap();
    let output = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&linked)
        .arg(outside.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    core.decide(request.data["reqId"].as_str().unwrap(), "allow_once")
        .unwrap();
    let error = handle.join().unwrap().unwrap_err().to_string();
    assert!(error.contains("拒绝链接路径"), "{error}");
    assert!(!core
        .events(&task, 0)
        .unwrap()
        .iter()
        .any(|event| event.kind == "mcp.tool_result"));
    fs::remove_dir(&linked).unwrap();
    fs::create_dir(&linked).unwrap();
    fs::write(linked.join("inside.txt"), "inside\n").unwrap();

    // 2) 审批窗口内 preset 被改（validate 口径随之变化）。
    let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
    let handle = call(&core);
    let request = wait_event_after(&core, &task, cursor, "permission.request");
    core.db()
        .unwrap()
        .execute(
            "UPDATE mcp_profiles SET preset='test' WHERE id=?",
            [&server],
        )
        .unwrap();
    core.decide(request.data["reqId"].as_str().unwrap(), "allow_once")
        .unwrap();
    let error = handle.join().unwrap().unwrap_err().to_string();
    assert!(error.contains("审批后 MCP 服务器已变化"), "{error}");
    core.db()
        .unwrap()
        .execute(
            "UPDATE mcp_profiles SET preset='serena' WHERE id=?",
            [&server],
        )
        .unwrap();

    // 3) 审批窗口内 protocol 被改。
    let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
    let handle = call(&core);
    let request = wait_event_after(&core, &task, cursor, "permission.request");
    core.db()
        .unwrap()
        .execute(
            "UPDATE mcp_profiles SET protocol_version='2099-01-01' WHERE id=?",
            [&server],
        )
        .unwrap();
    core.decide(request.data["reqId"].as_str().unwrap(), "allow_once")
        .unwrap();
    let error = handle.join().unwrap().unwrap_err().to_string();
    assert!(error.contains("审批后 MCP 服务器已变化"), "{error}");
    assert!(!core
        .events(&task, 0)
        .unwrap()
        .iter()
        .any(|event| event.kind == "mcp.tool_result"));
    core.stop(&task).unwrap();
}

#[test]
fn stopping_a_task_closes_its_terminal() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let task = core.create(&repo_id, "停止终端", false).unwrap();
    let pid = core.terminal_open(&task, 20, 80).unwrap();
    let (cancel, stopped) = std::sync::mpsc::channel();
    core.start(&task, Box::new(jobs::Cancel(cancel, stopped)))
        .unwrap();
    core.stop(&task).unwrap();
    assert!(!process_alive(pid));
    assert!(!core.task(&task).unwrap().terminal_open);
    assert!(core
        .events(&task, 0)
        .unwrap()
        .iter()
        .any(|event| { event.kind == "terminal.closed" && event.data["reason"] == "已停止" }));
}

#[test]
fn stop_cancels_the_engine_even_while_the_workspace_lock_is_held() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let task = core.create(&repo_id, "锁争用停止", false).unwrap();
    let (cancel, cancelled) = std::sync::mpsc::channel();
    let (stopped, ack) = std::sync::mpsc::channel();
    core.start(&task, Box::new(jobs::Cancel(cancel, ack)))
        .unwrap();
    // Simulate a long workspace operation (e.g. a network push)
    // holding the lock: the engine must still be cancelled promptly,
    // with only the bookkeeping waiting for the lock.
    let guard = core.workspace_lock().unwrap();
    let worker = core.clone();
    let stop_task = task.clone();
    let stop = std::thread::spawn(move || worker.stop(&stop_task));
    cancelled
        .recv_timeout(Duration::from_secs(10))
        .expect("engine cancelled despite the held workspace lock");
    stopped.send(()).unwrap();
    drop(guard);
    stop.join().unwrap().unwrap();
    assert_eq!(core.task(&task).unwrap().state, "READY_FOR_REVIEW");
}

#[test]
fn stale_agent_events_cannot_modify_or_stop_the_replacement_turn() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let task = core.create(&repo_id, "换轮", false).unwrap();
    core.prompt(&task, "写文件").unwrap();
    let request = wait_event(&core, &task, "permission.request");
    let old = core.active().unwrap()[&task].turn.clone();
    core.stop(&task).unwrap();
    core.prompt(&task, "再次写文件").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while core.task(&task).unwrap().state != "NEEDS_YOU" {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    let cursor = core.events(&task, request.seq).unwrap().last().unwrap().seq;
    assert!(core
        .agent_update(&task, &old, &json!({"type":"chunk","text":"旧轮输出"}))
        .is_err());
    assert!(core
        .agent_update(&task, &old, &json!({"type":"steered","steerId":"stale"}))
        .is_err());
    assert!(core.complete(&task, &old).is_err());
    core.interrupt(&task, Some(&old), "旧进程退出").unwrap();
    assert!(core.events(&task, cursor).unwrap().is_empty());
    assert_eq!(core.task(&task).unwrap().state, "NEEDS_YOU");
    core.cancel(&task).unwrap();
}

#[test]
fn queue_interrupted_handoff_is_neither_cancelled_nor_replayed() {
    struct Sender {
        fail: bool,
        attempts: Arc<AtomicU64>,
    }
    impl Work for Sender {
        fn accepts_follow_up(&self) -> bool {
            true
        }
        fn follow_up(&mut self, _turn: &str, text: &str) -> Result<FollowUpDelivery> {
            assert_eq!(text, "第一条");
            self.attempts.fetch_add(1, Ordering::Relaxed);
            ensure!(!self.fail, "交接失败");
            // Local handoff only; nobody confirms transmission, so the
            // prompt must never be recorded as sent.
            Ok(FollowUpDelivery::Pending)
        }
        fn cancel(&mut self) {}
        fn join(self) {}
    }

    for fail in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let repo = repo();
        let core = Core::open(home.path().to_owned()).unwrap();
        let repo_id = core.register(repo.path()).unwrap();
        let key = core.create(&repo_id, "排队中断", false).unwrap();
        let attempts = Arc::new(AtomicU64::new(0));
        core.start(
            &key,
            Box::new(Sender {
                fail,
                attempts: attempts.clone(),
            }),
        )
        .unwrap();
        let turn = core.active_turn(&key).unwrap();
        core.queue(&key, "第一条").unwrap();
        core.queue(&key, "第二条").unwrap();
        if fail {
            let error = core.complete(&key, &turn).unwrap_err();
            assert!(error.to_string().contains("交接失败"));
            core.stop(&key).unwrap();
        } else {
            // Handoff entered the local channel but was never confirmed
            // as transmitted: no sent user message may appear, and a
            // restart settles it as delivery-unknown below.
            assert!(core.complete(&key, &turn).unwrap().is_some());
            let events = core.events(&key, 0).unwrap();
            assert!(events
                .iter()
                .any(|event| event.kind == "prompt.dispatching"));
            assert!(!events.iter().any(|event| event.data["queued"] == true));
        }
        drop(core);
        for _ in 0..2 {
            let core = Core::open(home.path().to_owned()).unwrap();
            let events = core.events(&key, 0).unwrap();
            let ids = |kind: &str| {
                events
                    .iter()
                    .filter(|event| event.kind == kind)
                    .map(|event| event.data["queueId"].clone())
                    .collect::<Vec<_>>()
            };
            let queued = ids("prompt.queued");
            assert_eq!(ids("prompt.dispatching"), queued[..1]);
            assert_eq!(ids("prompt.delivery_unknown"), queued[..1]);
            assert_eq!(ids("prompt.cancelled"), queued[1..]);
            assert!(!events.iter().any(|event| event.data["queued"] == true));
            assert_eq!(attempts.load(Ordering::Relaxed), 1);
            assert!(!events.iter().any(|event| event.kind == "kernel.interrupt"));
        }
    }
}

#[test]
fn queue_pending_handoff_confirms_once_and_settles_unknown_before_confirmation() {
    struct Pending;
    impl Work for Pending {
        fn accepts_follow_up(&self) -> bool {
            true
        }
        fn follow_up(&mut self, _turn: &str, _text: &str) -> Result<FollowUpDelivery> {
            Ok(FollowUpDelivery::Pending)
        }
        fn cancel(&mut self) {}
        fn join(self) {}
    }

    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let key = core.create(&repo_id, "排队确认", false).unwrap();
    core.start(&key, Box::new(Pending)).unwrap();
    let turn = core.active_turn(&key).unwrap();
    core.queue(&key, "第一条").unwrap();
    core.queue(&key, "第二条").unwrap();
    let sent = |core: &Core| {
        core.events(&key, 0)
            .unwrap()
            .iter()
            .filter(|event| event.data["queued"] == true)
            .map(|event| event.data["chunk"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    // Dispatch alone (local handoff) records nothing as sent.
    let next = core.complete(&key, &turn).unwrap().unwrap();
    assert!(sent(&core).is_empty());
    // Confirmation records it exactly once; repeats and stale turns
    // write nothing.
    core.confirm_prompt_delivery(&key, &next).unwrap();
    core.confirm_prompt_delivery(&key, &next).unwrap();
    core.confirm_prompt_delivery(&key, &turn).unwrap();
    assert_eq!(sent(&core), ["第一条"]);

    // The next prompt settles as delivery-unknown when stopped before
    // confirmation, and a late confirmation cannot resurrect it.
    let following = core.complete(&key, &next).unwrap().unwrap();
    assert_eq!(sent(&core), ["第一条"]);
    core.stop(&key).unwrap();
    core.confirm_prompt_delivery(&key, &following).unwrap();
    assert_eq!(sent(&core), ["第一条"]);
    let events = core.events(&key, 0).unwrap();
    let unknown: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "prompt.delivery_unknown")
        .map(|event| event.data["text"].as_str().unwrap())
        .collect();
    assert_eq!(unknown, ["第二条"]);
    assert!(!events.iter().any(|event| event.kind == "prompt.cancelled"));
}

#[test]
fn restart_settles_only_unconfirmed_prompts_and_does_not_replay_them() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let key = core.create(&repo_id, "中断恢复", false).unwrap();
    for request in ["done", "pending"] {
        core.event(
            &key,
            "prompt.queued",
            json!({"queueId":request,"text":"排队"}),
        )
        .unwrap();
        core.event(
            &key,
            "prompt.steer_requested",
            json!({"turnId":"current","steerId":request,"text":"插话"}),
        )
        .unwrap();
    }
    core.event(
        &key,
        "message.delta",
        json!({"queueId":"done","queued":true,"role":"user","chunk":"已发送"}),
    )
    .unwrap();
    core.event(
        &key,
        "prompt.steered",
        json!({"turnId":"current","steerId":"done"}),
    )
    .unwrap();
    let cursor = core.events(&key, 0).unwrap().last().unwrap().seq;
    drop(core);
    for _ in 0..2 {
        let reopened = Core::open(home.path().to_owned()).unwrap();
        let events = reopened.events(&key, cursor).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "prompt.cancelled")
                .map(|event| &event.data["queueId"])
                .collect::<Vec<_>>(),
            ["pending"]
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "prompt.steer_rejected")
                .map(|event| &event.data["steerId"])
                .collect::<Vec<_>>(),
            ["pending"]
        );
        assert!(!events.iter().any(|event| event.kind == "kernel.interrupt"));
        assert!(!events.iter().any(|event| event.data["role"] == "user"));
        assert_eq!(reopened.task(&key).unwrap().state, "READY_FOR_REVIEW");
    }
}

#[test]
fn cancelled_approval_is_denied_once_and_never_replayed() {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_owned()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    let task = core.create(&repo_id, "审批中断", false).unwrap();
    let (cancel, _receiver) = std::sync::mpsc::channel();
    let (_, stopped) = std::sync::mpsc::channel();
    core.start(&task, Box::new(jobs::Cancel(cancel, stopped)))
        .unwrap();
    let worker = core.clone();
    let key = task.clone();
    let answer = std::thread::spawn(move || worker.ask(&key, "pending", "demo.txt"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while core.task(&task).unwrap().state != "NEEDS_YOU" {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    let cursor = core.events(&task, 0).unwrap().last().unwrap().seq;
    core.cancel(&task).unwrap();
    assert_eq!(answer.join().unwrap().unwrap(), "deny");
    assert!(core.decide("pending", "allow_once").is_err());
    drop(core);
    let core = Core::open(home.path().to_owned()).unwrap();
    let events = core.events(&task, cursor).unwrap();
    let decisions: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "permission.decision")
        .collect();
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0].data["reqId"], "pending");
    assert_eq!(decisions[0].data["decision"], "deny");
    assert!(!events.iter().any(|event| event.kind == "kernel.interrupt"));
    assert_eq!(core.task(&task).unwrap().state, "READY_FOR_REVIEW");
}

#[test]
fn job_exec_runs_cmd_and_powershell_adapters_with_utf8_arguments() {
    let home = tempfile::tempdir().unwrap();
    let cmd = home.path().join("adapter.cmd");
    fs::write(&cmd, "@echo off\r\necho cmd-%1\r\n").unwrap();
    let output = workspace::job_exec(home.path(), &cmd, &["中文".into()])
        .unwrap()
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("cmd-中文"), "stdout={stdout}");
    let ps1 = home.path().join("adapter.ps1");
    fs::write(&ps1, "param($Name)\r\nWrite-Output \"ps-$Name\"\r\n").unwrap();
    let output = workspace::job_exec(home.path(), &ps1, &["中文".into()])
        .unwrap()
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    if output.status.success() {
        assert!(stdout.contains("ps-中文"), "stdout={stdout}");
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("UnauthorizedAccess") && stderr.contains("SecurityError"),
            "{stderr}"
        );
        let baseline = workspace::job(home.path(), "run")
            .unwrap()
            .arg(
                PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                    .join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
            )
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(&ps1)
            .arg("中文")
            .output()
            .unwrap();
        assert!(!baseline.status.success());
        assert!(String::from_utf8_lossy(&baseline.stderr).contains("UnauthorizedAccess"));
    }
    assert_eq!(fs::read_dir(home.path()).unwrap().count(), 2);
    assert!(workspace::job_exec(home.path(), &cmd, &["& echo extra".into()]).is_err());
}

#[test]
fn activities_summarize_latest_normalized_event_of_active_tasks() -> Result<()> {
    let home = tempfile::tempdir()?;
    let repo = repo();
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(repo.path())?;
    let active = core.create(&repo_id, "进行中", false)?;
    let sleeping = core.create(&repo_id, "已休眠", false)?;
    core.start(&active, Box::new(IdleWork))?;
    {
        let db = core.db()?;
        db.execute(
            "UPDATE tasks SET updated_at=?1 WHERE id=?2",
            params![now() - 60 * 60_000, active],
        )?;
        for (task, kind, payload, created_at) in [
            (
                &active,
                "tool.call",
                json!({"summaryLabel": "读取 payment-form.tsx", "name": "read_file"}),
                now() - 4 * 60_000,
            ),
            (
                &active,
                "message.delta",
                json!({"role": "agent", "chunk": " 已经复现问题\n下一行"}),
                now() - 60_000,
            ),
            (
                &sleeping,
                "tool.call",
                json!({"summaryLabel": "不该出现"}),
                now(),
            ),
        ] {
            db.execute(
                "INSERT INTO events(task_id,session_id,kind,payload_json,created_at) VALUES(?1,'session-'||?1,?2,?3,?4)",
                params![task, kind, payload.to_string(), created_at],
            )?;
        }
        db.execute(
            "UPDATE tasks SET state='SLEEPING_DONE' WHERE id=?1",
            params![sleeping],
        )?;
    }
    let items = core.activities()?;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].task, active);
    assert_eq!(items[0].kind, "message.delta");
    assert_eq!(items[0].label, "已经复现问题");
    // 历史事件和上次状态更新时间都早于当前回合。
    assert!((0..60_000).contains(&items[0].elapsed_ms));
    core.stop(&active)?;
    Ok(())
}

#[test]
fn config_hash_changes_with_trusted_bytes_and_rejects_unsafe_paths() {
    let repo = repo();
    let (_, empty) = workspace::load(repo.path()).unwrap();
    fs::write(repo.path().join(".vela.yaml"), "version: 1\n").unwrap();
    let (_, changed) = workspace::load(repo.path()).unwrap();
    assert_ne!(empty, changed);
    assert!(workspace::safe_path(repo.path(), ".git/config").is_err());
    assert!(workspace::safe_path(repo.path(), "../outside").is_err());
    assert!(workspace::safe_path(repo.path(), "src/file").is_ok());
}

#[test]
fn plain_folder_can_register_and_create_task_without_git() -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("note.txt"), "hello\n")?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(dir.path())?;
    let registered = core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == repo_id)
        .unwrap();
    assert!(!registered.is_git);
    assert_eq!(registered.root, super::catalog::canonical_root(dir.path())?);

    let task = core.create_with_engine(&repo_id, "普通目录", false, None)?;
    let created = core.task(&task)?;
    assert_eq!(created.path, registered.root);
    assert!(created.branch.is_empty());
    assert!(!created.managed);
    let error = core
        .check_checkpoint_worktree(&created)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("不是 Git 仓库"),
        " unexpected error: {error}"
    );
    let managed_error = core
        .create_with_engine(&repo_id, "受管", true, None)
        .unwrap_err()
        .to_string();
    assert!(
        managed_error.contains("不支持受管 Git 工作树"),
        " unexpected error: {managed_error}"
    );
    Ok(())
}

/// 把目录改成只读/恢复可写，供 issue #460 回归使用。Windows 目录
/// 只读属性不挡建文件，必须用 ACL 拒绝写；Unix 用权限位。
#[cfg(unix)]
fn set_dir_writable(path: &Path, writable: bool) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if writable { 0o755 } else { 0o555 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

#[cfg(windows)]
fn set_dir_writable(path: &Path, writable: bool) -> Result<()> {
    // Everyone(S-1-1-0) 拒绝写：对目录即拒绝新建文件，管理员同样受
    // 拒绝 ACE 约束；恢复时移除该拒绝项。
    let args: &[&str] = if writable {
        &["/remove:d", "*S-1-1-0"]
    } else {
        &["/deny", "*S-1-1-0:(OI)(CI)(W)"]
    };
    let output = Command::new("icacls").arg(path).args(args).output()?;
    ensure!(
        output.status.success(),
        "icacls {args:?} failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn set_dir_writable(_path: &Path, _writable: bool) -> Result<()> {
    Ok(())
}

#[test]
fn plain_folder_create_and_wake_recheck_writable() -> Result<()> {
    // Issue #460：注册后目录变只读，建任务与 wake 必须当场拒绝，
    // 不能等执行阶段才失败；sleep 不要求可写，恢复可写后正常。
    let home = tempfile::tempdir()?;
    let dir = tempfile::tempdir()?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(dir.path())?;
    let root = core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == repo_id)
        .unwrap()
        .root;
    let sleeping = core.create_with_engine(&repo_id, "待唤醒", false, None)?;
    let awake = core.create_with_engine(&repo_id, "待休眠", false, None)?;
    core.sleep(&sleeping)?;

    set_dir_writable(&root, false)?;
    // 特权环境（Unix root 等）下权限位挡不住建文件，无法模拟只读：
    // 先独立验证目录确实不可写，不能则恢复并跳过，避免假红。
    let manual = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(root.join(".vela-readonly-check"));
    if manual.is_ok() {
        drop(manual);
        set_dir_writable(&root, true)?;
        fs::remove_file(root.join(".vela-readonly-check"))?;
        return Ok(());
    }
    // 先收集结果、恢复可写再断言，断言失败也不把只读目录留给清理。
    let create_error = match core.create_with_engine(&repo_id, "只读新建", false, None) {
        Ok(_) => String::new(),
        Err(error) => error.to_string(),
    };
    let wake_error = match core.wake(&sleeping) {
        Ok(()) => String::new(),
        Err(error) => error.to_string(),
    };
    let sleep_result = core.sleep(&awake);
    let task_count = core.tasks()?.len();
    let sleeping_state = core.task(&sleeping)?.state;
    set_dir_writable(&root, true)?;

    assert!(
        create_error.contains("不可写") && create_error.contains("写权限"),
        "unexpected error: {create_error}"
    );
    assert!(
        wake_error.contains("不可写") && wake_error.contains("写权限"),
        "unexpected error: {wake_error}"
    );
    assert_eq!(task_count, 2, "只读建任务失败不得留下任务行");
    assert_eq!(sleeping_state, "SLEEPING_DONE", "wake 失败不得改状态");
    sleep_result?;
    // 恢复可写后 wake 与建任务都正常，且写探针不留残留文件。
    core.wake(&sleeping)?;
    core.create_with_engine(&repo_id, "恢复后新建", false, None)?;
    let residue: Vec<_> = fs::read_dir(&root)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".vela-probe-"))
        .collect();
    assert!(residue.is_empty(), "写探针残留文件：{residue:?}");
    Ok(())
}

#[test]
fn session_workspace_scaffolds_plain_folder_on_first_message() -> Result<()> {
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.session_workspace("修复登录")?;
    let registered = core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == repo_id)
        .unwrap();
    assert!(!registered.is_git);
    assert!(registered
        .root
        .starts_with(super::catalog::canonical_root(home.path())?.join("sessions")));
    for sub in ["outputs", "work", "tmp"] {
        assert!(registered.root.join(sub).is_dir());
    }
    let task = core.create_with_engine(&repo_id, "首轮", false, None)?;
    assert_eq!(core.task(&task)?.path, registered.root);
    Ok(())
}

#[test]
fn git_repo_still_registers_as_git() -> Result<()> {
    let home = tempfile::tempdir()?;
    let git_repo = repo();
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(git_repo.path())?;
    assert!(
        core.repositories()?
            .into_iter()
            .find(|entry| entry.id == repo_id)
            .unwrap()
            .is_git
    );
    let (hash, _) = core.preview(&repo_id)?;
    core.trust(&repo_id, &hash)?;
    let task = core.create_with_engine(&repo_id, "隔离", true, None)?;
    assert!(core.task(&task)?.managed);
    Ok(())
}

#[test]
fn git_subdirectory_is_not_silently_expanded_to_repo_root() -> Result<()> {
    let home = tempfile::tempdir()?;
    let git_repo = repo();
    let sub = git_repo.path().join("src").join("nested");
    fs::create_dir_all(&sub)?;
    let core = Core::open(home.path().into())?;
    let error = core.register(&sub).unwrap_err();
    assert!(
        format!("{error:#}").contains("子目录"),
        "子目录注册必须响亮拒绝并指明仓库根：{error:#}"
    );
    assert!(core.repositories()?.is_empty(), "拒绝后不得留下登记行");
    // 明确选择仓库根仍可正常接入。
    let repo_id = core.register(git_repo.path())?;
    assert!(
        core.repositories()?
            .into_iter()
            .find(|entry| entry.id == repo_id)
            .unwrap()
            .is_git
    );
    Ok(())
}

#[test]
fn session_workspace_slug_cannot_escape_sessions_dir() -> Result<()> {
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().into())?;
    let sessions = super::catalog::canonical_root(home.path())?.join("sessions");
    let mut roots = Vec::new();
    for hint in [
        "../../etc/passwd",
        "..\\..\\windows\\system32",
        "///",
        "a/b\\c:d*e?f\"g<h>i|j",
        "..",
    ] {
        let repo_id = core.session_workspace(hint)?;
        let root = core
            .repositories()?
            .into_iter()
            .find(|entry| entry.id == repo_id)
            .unwrap()
            .root;
        assert_eq!(
            root.parent(),
            Some(sessions.as_path()),
            "hint {hint:?} 逃逸会话目录"
        );
        let name = root.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            !name.contains(['/', '\\', ':']) && !name.starts_with('.'),
            "hint {hint:?} 生成了不安全目录名 {name}"
        );
        assert!(root.is_dir());
        roots.push(root);
    }
    roots.sort();
    roots.dedup();
    assert_eq!(roots.len(), 5, "不同会话不得共用同一目录");
    Ok(())
}

#[test]
fn is_git_migration_is_idempotent_on_reopen() -> Result<()> {
    let home = tempfile::tempdir()?;
    let legacy_root = tempfile::tempdir()?;
    // 预置 #448 之前的旧库：repositories 没有 is_git 列。
    {
        let db = rusqlite::Connection::open(home.path().join("native.db"))?;
        db.execute_batch(
            "CREATE TABLE repositories (\
               id TEXT PRIMARY KEY, name TEXT NOT NULL,\
               root_path TEXT NOT NULL UNIQUE, env_kind TEXT NOT NULL,\
               wsl_distro TEXT, default_base_ref TEXT NOT NULL DEFAULT 'HEAD',\
               trusted_config_hash TEXT, trusted_at INTEGER,\
               created_at INTEGER NOT NULL);",
        )?;
        db.execute(
            "INSERT INTO repositories(id,name,root_path,env_kind,created_at) VALUES('legacy','legacy',?1,?2,1)",
            rusqlite::params![
                legacy_root.path().display().to_string(),
                if cfg!(windows) { "windows" } else { "wsl" }
            ],
        )?;
    }
    for round in 0..2 {
        let core = Core::open(home.path().into())?;
        let repos = core.repositories()?;
        assert_eq!(repos.len(), 1, "第 {round} 次打开不得重复登记");
        assert!(
            repos[0].is_git,
            "旧行迁移后默认按 Git 仓库（第 {round} 次打开）"
        );
        drop(core);
    }
    Ok(())
}

#[test]
fn broken_dot_git_is_not_downgraded_to_plain_folder() -> Result<()> {
    let home = tempfile::tempdir()?;
    let dir = tempfile::tempdir()?;
    // 有 .git 但内容损坏：git rev-parse 必然失败，不能因此降级成普通文件夹。
    fs::create_dir(dir.path().join(".git"))?;
    let core = Core::open(home.path().into())?;
    assert!(core.register(dir.path()).is_err());
    Ok(())
}

#[test]
fn symlinked_broken_git_repo_is_not_downgraded_to_plain_folder() -> Result<()> {
    // Issue #457：经链接指向损坏仓库子目录时词法祖先上没有 .git，
    // 必须先 canonicalize 再查真实祖先，不能降级成普通文件夹。
    let home = tempfile::tempdir()?;
    let repo_dir = tempfile::tempdir()?;
    fs::create_dir(repo_dir.path().join(".git"))?;
    let sub = repo_dir.path().join("sub");
    fs::create_dir(&sub)?;
    let link_parent = tempfile::tempdir()?;
    let link = link_parent.path().join("link");
    junction::create(&sub, &link)?;
    let core = Core::open(home.path().into())?;
    let result = core.register(&link);
    junction::delete(&link)?;
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("Git 仓库探测失败"),
        "unexpected error: {error}"
    );
    Ok(())
}

#[test]
fn bare_repo_is_not_downgraded_to_plain_folder() -> Result<()> {
    // Issue #457：bare 仓库没有 .git 子目录，靠 HEAD + objects + refs 识别。
    let home = tempfile::tempdir()?;
    let parent = tempfile::tempdir()?;
    let bare = parent.path().join("repo.git");
    let output = Command::new("git")
        .args(["init", "--bare"])
        .arg(&bare)
        .output()?;
    assert!(
        output.status.success(),
        "git init --bare failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let core = Core::open(home.path().into())?;
    assert!(core.register(&bare).is_err());
    // bare 仓库子目录同样不能降级。
    assert!(core.register(&bare.join("objects/pack")).is_err());
    Ok(())
}

#[test]
fn near_bare_layout_still_registers_as_plain_folder() -> Result<()> {
    // Issue #457：bare 标记缺一或类型不对的普通文件夹不能被误伤。
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().into())?;
    let missing_refs = tempfile::tempdir()?;
    fs::write(missing_refs.path().join("HEAD"), "notes\n")?;
    fs::create_dir(missing_refs.path().join("objects"))?;
    let head_is_dir = tempfile::tempdir()?;
    fs::create_dir(head_is_dir.path().join("HEAD"))?;
    fs::create_dir(head_is_dir.path().join("objects"))?;
    fs::create_dir(head_is_dir.path().join("refs"))?;
    for dir in [missing_refs.path(), head_is_dir.path()] {
        let repo_id = core.register(dir)?;
        assert!(
            !core
                .repositories()?
                .into_iter()
                .find(|entry| entry.id == repo_id)
                .unwrap()
                .is_git
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn dangling_dot_git_symlink_is_not_downgraded_to_plain_folder() -> Result<()> {
    // Issue #457：.git 是悬空链接属于损坏仓库，条目存在即不能降级。
    let home = tempfile::tempdir()?;
    let dir = tempfile::tempdir()?;
    std::os::unix::fs::symlink(dir.path().join("missing-git-dir"), dir.path().join(".git"))?;
    let core = Core::open(home.path().into())?;
    assert!(core.register(dir.path()).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn git_marker_probe_permission_error_is_loud() -> Result<()> {
    // Issue #457：标记探测遇权限错误必须响亮传播，不能 fail-open 成没有仓库。
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let parent = dir.path().join("parent");
    fs::create_dir_all(parent.join("sub"))?;
    fs::create_dir(parent.join(".git"))?;
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o000))?;
    let result = super::catalog::has_git_marker_ancestor(&parent.join("sub"));
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755))?;
    assert!(result.is_err(), "权限错误必须响亮报错：{result:?}");
    Ok(())
}

#[test]
fn session_workspace_is_not_hijacked_by_ancestor_git_repo() -> Result<()> {
    let git_repo = repo();
    let home = git_repo.path().join(".vela-home");
    let core = Core::open(home.clone())?;
    let repo_id = core.session_workspace("首轮")?;
    let registered = core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == repo_id)
        .unwrap();
    assert!(!registered.is_git);
    assert!(registered
        .root
        .starts_with(super::catalog::canonical_root(&home)?.join("sessions")));
    Ok(())
}

#[test]
fn session_workspace_insert_failure_leaves_no_orphan_dir() -> Result<()> {
    // Issue #461：mkdir 后登记失败必须清理刚建的目录。
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().into())?;
    core.db()?.execute_batch(
        "CREATE TRIGGER fail_repository_insert BEFORE INSERT ON repositories \
         BEGIN SELECT RAISE(ABORT, 'forced insert failure'); END;",
    )?;
    assert!(core.session_workspace("首轮").is_err());
    let sessions = home.path().join("sessions");
    let leftovers: Vec<_> = fs::read_dir(&sessions)?
        .filter_map(|entry| entry.ok())
        .collect();
    assert!(leftovers.is_empty(), "登记失败留下孤儿目录：{leftovers:?}");
    assert!(core.repositories()?.is_empty());
    Ok(())
}

#[test]
fn discard_session_workspace_removes_dir_and_row_and_is_idempotent() -> Result<()> {
    // Issue #461：建任务失败回滚会话工作区；重复回滚（响应丢失）也安全。
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.session_workspace("首轮")?;
    let root = core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == repo_id)
        .unwrap()
        .root;
    assert!(root.is_dir());
    core.discard_session_workspace(&repo_id)?;
    assert!(!root.exists(), "回滚后目录应删除");
    assert!(core.repositories()?.is_empty(), "回滚后登记行应删除");
    core.discard_session_workspace(&repo_id)?;
    Ok(())
}

#[test]
fn discard_session_workspace_refuses_referenced_or_non_session_dirs() -> Result<()> {
    // Issue #461：已有任务的会话、会话目录外的普通文件夹都不能回滚删除。
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.session_workspace("首轮")?;
    let root = core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == repo_id)
        .unwrap()
        .root;
    core.create_with_engine(&repo_id, "首轮", false, None)?;
    assert!(core.discard_session_workspace(&repo_id).is_err());
    assert!(root.is_dir(), "有任务时目录不得删除");
    assert_eq!(core.repositories()?.len(), 1);

    let plain = tempfile::tempdir()?;
    let plain_id = core.register(plain.path())?;
    assert!(core.discard_session_workspace(&plain_id).is_err());
    assert!(plain.path().is_dir(), "会话目录外的文件夹不得删除");
    assert_eq!(core.repositories()?.len(), 2);
    Ok(())
}

#[test]
fn discard_session_workspace_refuses_dirs_with_user_content() -> Result<()> {
    // PR #543 审核 P2-1：内容超出空骨架（outputs/work/tmp）即拒绝，
    // 不能递归删用户文件；手动登记的 sessions 直下文件夹同理。
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.session_workspace("首轮")?;
    let root = core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == repo_id)
        .unwrap()
        .root;
    let note = root.join("outputs").join("note.txt");
    fs::write(&note, "用户文件")?;
    assert!(core.discard_session_workspace(&repo_id).is_err());
    assert_eq!(fs::read_to_string(&note)?, "用户文件");
    assert_eq!(core.repositories()?.len(), 1, "拒绝时登记行保留待复用");
    // 顶层多出未知条目同样拒绝；清掉内容恢复空骨架后可正常回滚。
    fs::remove_file(&note)?;
    let stray = root.join("stray.txt");
    fs::write(&stray, "x")?;
    assert!(core.discard_session_workspace(&repo_id).is_err());
    assert!(stray.is_file());
    fs::remove_file(&stray)?;
    core.discard_session_workspace(&repo_id)?;
    assert!(!root.exists());
    assert!(core.repositories()?.is_empty());

    let manual = home.path().join("sessions").join("manual");
    fs::create_dir_all(&manual)?;
    fs::write(manual.join("keep.txt"), "keep")?;
    let manual_id = core.register(&manual)?;
    assert!(core.discard_session_workspace(&manual_id).is_err());
    assert!(manual.join("keep.txt").is_file(), "手动登记目录不得删除");
    assert_eq!(core.repositories()?.len(), 1);
    Ok(())
}

#[test]
fn discard_session_workspace_refuses_duplicate_root_in_other_form() -> Result<()> {
    // PR #543 审核 P2-2：同一物理目录的重复登记行即使 root_path
    // 字符串形态不同（尾斜杠），也必须按 canonical 路径识别并拒绝，
    // 否则删目录后另一行及其任务悬空、引用检查被绕过。
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.session_workspace("首轮")?;
    let root = core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == repo_id)
        .unwrap()
        .root;
    core.db()?.execute(
        "INSERT INTO repositories(id,name,root_path,env_kind,default_base_ref,is_git,created_at) \
         VALUES('dup','dup',?1,'windows','HEAD',0,0)",
        [format!("{}/", root.display())],
    )?;
    assert!(core.discard_session_workspace(&repo_id).is_err());
    assert!(root.is_dir(), "有重复登记行时目录不得删除");
    assert_eq!(core.repositories()?.len(), 2);
    Ok(())
}

#[test]
fn plain_folder_git_init_reregister_refused_until_tasks_archived() -> Result<()> {
    // Issue #458：普通文件夹 git init 后重注册翻成 Git，会让存量普通
    // 任务 sleep/wake 被「仅支持受管工作树」挡住；有未归档任务时拒绝。
    let home = tempfile::tempdir()?;
    let dir = tempfile::tempdir()?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(dir.path())?;
    let task = core.create_with_engine(&repo_id, "普通任务", false, None)?;
    let output = Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(dir.path())
        .output()?;
    assert!(
        output.status.success(),
        "git init failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let error = core.register(dir.path()).unwrap_err().to_string();
    assert!(
        error.contains("未归档任务") && error.contains("归档"),
        "unexpected error: {error}"
    );
    let registered = core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == repo_id)
        .unwrap();
    assert!(!registered.is_git, "拒绝翻转后登记类型不得变化");
    // 归档全部任务后允许翻转，且仍是同一登记行。
    core.archive(&task)?;
    assert_eq!(core.register(dir.path())?, repo_id);
    assert!(
        core.repositories()?
            .into_iter()
            .find(|entry| entry.id == repo_id)
            .unwrap()
            .is_git
    );
    Ok(())
}

#[test]
fn git_repo_dot_git_removed_reregister_refused_and_flip_clears_trust() -> Result<()> {
    // Issue #458：Git 仓库删 .git 后重注册翻成普通文件夹会挡住存量
    // 任务的 Diff/归档/Checkpoint；有未归档任务时拒绝，无任务翻转
    // 时必须清 trusted_config_hash。
    let home = tempfile::tempdir()?;
    let git_repo = repo();
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(git_repo.path())?;
    let (hash, _) = core.preview(&repo_id)?;
    core.trust(&repo_id, &hash)?;
    // 同类型重注册保留信任。
    assert_eq!(core.register(git_repo.path())?, repo_id);
    assert_eq!(
        core.repositories()?
            .into_iter()
            .find(|entry| entry.id == repo_id)
            .unwrap()
            .trusted
            .as_deref(),
        Some(hash.as_str())
    );
    let task = core.create_with_engine(&repo_id, "本地任务", false, None)?;
    fs::remove_dir_all(git_repo.path().join(".git"))?;
    let error = core.register(git_repo.path()).unwrap_err().to_string();
    assert!(
        error.contains("未归档任务") && error.contains("恢复 .git"),
        "unexpected error: {error}"
    );
    let registered = core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == repo_id)
        .unwrap();
    assert!(registered.is_git, "拒绝翻转后登记类型不得变化");
    assert_eq!(registered.trusted.as_deref(), Some(hash.as_str()));
    core.archive(&task)?;
    assert_eq!(core.register(git_repo.path())?, repo_id);
    let registered = core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == repo_id)
        .unwrap();
    assert!(!registered.is_git);
    assert!(
        registered.trusted.is_none(),
        "翻转后必须清信任哈希，重新按新类型信任"
    );
    Ok(())
}

#[test]
fn reregister_flip_matches_canonical_form_not_root_path_string() -> Result<()> {
    // Issue #458 / PR #530 审核 P3：登记行 root_path 与重注册根字符串
    // 形态不同（canonical 路径 vs rev-parse 输出，Windows 斜杠/短路径
    // 同理）时，必须靠 canonical 形态认同一目录：翻转拒绝不能漏检，
    // 也不能建重复行。
    let home = tempfile::tempdir()?;
    let dir = tempfile::tempdir()?;
    fs::create_dir(dir.path().join("sub"))?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(dir.path())?;
    let task = core.create_with_engine(&repo_id, "普通任务", false, None)?;
    let output = Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(dir.path())
        .output()?;
    assert!(
        output.status.success(),
        "git init failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // 把登记行改成同一目录的另一种字符串形态，模拟历史登记形态与
    // rev-parse 输出不一致。
    let canonical = super::catalog::canonical_root(dir.path())?;
    let alias = format!("{}/sub/..", canonical.display());
    core.db()?.execute(
        "UPDATE repositories SET root_path=?1 WHERE id=?2",
        params![alias, repo_id],
    )?;
    let error = core.register(dir.path()).unwrap_err().to_string();
    assert!(error.contains("未归档任务"), "unexpected error: {error}");
    assert_eq!(
        core.repositories()?.len(),
        1,
        "canonical 形态匹配不得建重复行"
    );
    // 归档后同一形态仍认同一登记行并完成翻转（归档前先恢复 root_path
    // 形态，存量任务 path 与 entry.root 做字符串相等校验）。
    core.db()?.execute(
        "UPDATE repositories SET root_path=?1 WHERE id=?2",
        params![canonical.display().to_string(), repo_id],
    )?;
    core.archive(&task)?;
    core.db()?.execute(
        "UPDATE repositories SET root_path=?1 WHERE id=?2",
        params![alias, repo_id],
    )?;
    assert_eq!(core.register(dir.path())?, repo_id);
    let registered = core.repositories()?;
    assert_eq!(registered.len(), 1);
    assert!(registered[0].is_git);
    Ok(())
}

#[cfg(windows)]
#[test]
fn windows_canonical_root_normalizes_verbatim_prefixes() {
    use super::catalog::normalize_windows_canonical;
    assert_eq!(
        normalize_windows_canonical(r"\\?\C:\Users\Jack\project"),
        Path::new(r"C:\Users\Jack\project")
    );
    assert_eq!(
        normalize_windows_canonical(r"\\?\UNC\server\share\project"),
        Path::new(r"\\server\share\project")
    );
    assert_eq!(
        normalize_windows_canonical(r"C:\Users\Jack\project"),
        Path::new(r"C:\Users\Jack\project")
    );
    // 超过 MAX_PATH 时保留 verbatim 前缀，长路径语义不丢失（#462）。
    let long = format!(r"\\?\C:\{}", "a".repeat(260));
    assert_eq!(normalize_windows_canonical(&long), Path::new(&long));
    let long_unc = format!(r"\\?\UNC\server\share\{}", "b".repeat(260));
    assert_eq!(normalize_windows_canonical(&long_unc), Path::new(&long_unc));
}
