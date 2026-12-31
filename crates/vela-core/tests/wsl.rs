#![cfg(target_os = "linux")]

use anyhow::{ensure, Context, Result};
use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use vela_core::{linux::native_path, process_alive, workspace::git, Core};

fn wait(mut condition: impl FnMut() -> Result<bool>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !condition()? {
        ensure!(Instant::now() < deadline, "等待核心事件超时");
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

#[test]
fn reject_windows_roots_and_aliases() -> Result<()> {
    let temp = tempfile::tempdir()?;
    native_path(temp.path())?;
    for invalid in [
        "/mnt/c",
        "//wsl$/Ubuntu",
        r"\\wsl$\Ubuntu",
        "../repo",
        "/tmp/../mnt/c",
    ] {
        assert!(native_path(Path::new(invalid)).is_err(), "{invalid}");
    }
    symlink("/mnt/c", temp.path().join("alias"))?;
    assert!(Core::open(temp.path().join("alias/vela-should-not-exist")).is_err());
    Ok(())
}

#[test]
fn integration_detects_incompatible_interface_and_preserves_branches() -> Result<()> {
    std::env::set_var("VELA_NATIVE_HELPER", env!("CARGO_BIN_EXE_vela-wsl"));
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("repo");
    fs::create_dir(&root)?;
    git(&root, &["init", "-b", "main"])?;
    git(&root, &["config", "user.name", "Vela Test"])?;
    git(&root, &["config", "user.email", "test@localhost"])?;
    fs::write(
        root.join(".vela.yaml"),
        r#"verify:
  integration:
    - name: build
      run: 'test -s client && test -s api'
    - name: test
      run: 'cmp client api || { echo interface-mismatch; exit 5; }'
"#,
    )?;
    fs::write(root.join("api"), "v1")?;
    git(&root, &["add", "."])?;
    git(&root, &["commit", "-m", "initial"])?;
    let core = Core::open(temp.path().join("profile"))?;
    let repo = core.register(&root)?;
    core.trust(&repo, &core.preview(&repo)?.0)?;
    let key = core.create(&repo, "integration", true)?;
    let task = core.task(&key)?;
    fs::write(task.path.join("client"), "v1")?;
    let head = core.commit(&core.preview_commit(&key)?, "client")?;
    fs::write(root.join("api"), "v2")?;
    git(&root, &["commit", "-am", "change api"])?;
    let trees = git(&root, &["worktree", "list", "--porcelain"])?;
    core.review_action(&key, "integrate")?;
    wait(|| {
        Ok(core
            .events(&key, 0)?
            .iter()
            .any(|event| event.kind == "permission.request"))
    })?;
    let events = core.events(&key, 0)?;
    let request = events
        .iter()
        .find(|event| event.kind == "permission.request")
        .unwrap();
    core.decide(request.data["reqId"].as_str().unwrap(), "allow_once")?;
    wait(|| {
        Ok(core
            .events(&key, 0)?
            .iter()
            .any(|event| event.kind == "review.result"))
    })?;
    let result = core
        .events(&key, 0)?
        .into_iter()
        .find(|event| event.kind == "review.result")
        .unwrap();
    assert_eq!(result.data["ok"], false);
    assert!(
        result.data["report"]
            .as_str()
            .unwrap()
            .contains("interface-mismatch"),
        "{result:?}"
    );
    assert_eq!(git(&root, &["worktree", "list", "--porcelain"])?, trees);
    assert_eq!(git(&task.path, &["rev-parse", "HEAD"])?, head);
    assert_eq!(fs::read_to_string(task.path.join("api"))?, "v1");
    assert!(!core.memory_enabled(&key)?);
    assert!(core.save_memory(&key, false, "", "private").is_err());
    core.set_memory(&key, true)?;
    core.save_memory(&key, false, "", "private")?;
    core.save_memory(&key, true, "", "project")?;
    assert!(core.save_memory(&key, true, "", "stale").is_err());
    assert_eq!(core.memory(&key, true)?, "project");
    assert_eq!(core.memory(&key, false)?, "private");
    assert!(core.today()?.contains("decision"));
    assert!(core.today()?.contains("今日暂无用量数据，费用未知"));
    let other = core.create(&repo, "other", false)?;
    assert!(!core.memory_enabled(&other)?);
    assert!(git(&root, &["status", "--porcelain"])?.is_empty());
    Ok(())
}

#[test]
fn managed_task_with_fixture_acp() -> Result<()> {
    managed_task(
        Path::new(env!("CARGO_BIN_EXE_vela-wsl")),
        &["--acp-fixture".into()],
    )
}

#[test]
#[ignore = "requires a signed-in Linux ACP adapter and makes live model requests"]
fn managed_task_with_live_acp() -> Result<()> {
    let command = std::env::var("VELA_LIVE_ACP")?;
    let args: Vec<String> =
        serde_json::from_str(&std::env::var("VELA_LIVE_ACP_ARGS").unwrap_or_else(|_| "[]".into()))?;
    ensure!(
        !args.iter().any(|arg| arg.contains("fixture")),
        "不能使用夹具验收真实 ACP"
    );
    managed_task(Path::new(&command), &args)
}

fn managed_task(command: &Path, args: &[String]) -> Result<()> {
    std::env::set_var("VELA_NATIVE_HELPER", env!("CARGO_BIN_EXE_vela-wsl"));
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("仓库");
    fs::create_dir(&root)?;
    git(&root, &["init", "-b", "main"])?;
    git(&root, &["config", "user.name", "Vela Test"])?;
    git(&root, &["config", "user.email", "test@localhost"])?;
    fs::write(root.join(".vela.yaml"), "isolation:\n  ports:\n    APP_PORT: {base: 39102}\nverify:\n  fast:\n    - name: cleanup\n      run: 'sleep 120 & echo $! > child.pid; wait'\n")?;
    git(&root, &["add", "."])?;
    git(&root, &["commit", "-m", "initial"])?;
    let home = temp.path().join("home");
    let core = Core::open(home.clone())?;
    let repo = core.register(&root)?;
    assert!(core.create(&repo, "untrusted", true).is_err());
    core.trust(&repo, &core.preview(&repo)?.0)?;
    let engine = core.add_engine("Linux ACP", command, args)?;
    let profile = core.probe_engine(&engine)?;
    ensure!(profile.status == "verified", "{}", profile.reason);
    let task = core.create_with_engine(&repo, "原生任务", true, Some(&engine))?;
    let info = core.task(&task)?;
    assert_eq!(info.path, home.join("wt").join(&task));
    assert!(info.ports.contains_key("APP_PORT"));
    let file = info.path.join("vela-acp-probe.txt");
    for answer in ["deny", "allow_once"] {
        let cursor = core.events(&task, 0)?.last().map_or(0, |event| event.seq);
        core.prompt(&task, "Write vela-acp-probe.txt with just the text probe. Use Write once; do not retry if denied. No other tools.")?;
        wait(|| {
            Ok(core
                .events(&task, cursor)?
                .iter()
                .any(|event| event.kind == "permission.request"))
        })?;
        let request = core
            .events(&task, cursor)?
            .into_iter()
            .find(|event| event.kind == "permission.request")
            .context("缺少审批")?;
        assert_eq!(request.data["target"], "acp:edit:vela-acp-probe.txt");
        assert!(!file.exists());
        core.decide(request.data["reqId"].as_str().context("reqId")?, answer)?;
        wait(|| Ok(core.task(&task)?.state == "READY_FOR_REVIEW"))?;
        assert_eq!(file.exists(), answer == "allow_once");
    }
    assert!(core.diff(&task)?.contains("+probe"));
    let commit = core.commit(&core.preview_commit(&task)?, "test: WSL")?;
    assert_eq!(git(&info.path, &["rev-parse", "HEAD"])?, commit);
    assert!(!root.join("vela-acp-probe.txt").exists());
    let worker = core.clone();
    let key = task.clone();
    let verify = thread::spawn(move || vela_core::verify(worker, key, "fast".into()));
    let pid_file = info.path.join("child.pid");
    wait(|| Ok(pid_file.exists() && pid_file.metadata()?.len() > 0))?;
    let pid = fs::read_to_string(&pid_file)?.trim().parse()?;
    assert!(process_alive(pid));
    core.stop(&task)?;
    verify.join().unwrap()?;
    assert!(!process_alive(pid));
    assert!(core.archive(&task).is_err());
    fs::remove_file(pid_file)?;
    core.archive(&task)?;
    assert!(!info.path.exists());
    assert!(core.tasks()?.is_empty());
    Ok(())
}

#[test]
fn verify_repair_evidence_and_hook_approval() -> Result<()> {
    std::env::set_var("VELA_NATIVE_HELPER", env!("CARGO_BIN_EXE_vela-wsl"));
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("repo");
    fs::create_dir_all(root.join(".vela/hooks"))?;
    git(&root, &["init", "-b", "main"])?;
    git(&root, &["config", "user.name", "Vela Test"])?;
    git(&root, &["config", "user.email", "test@localhost"])?;
    fs::write(
        root.join(".vela.yaml"),
        r#"verify:
  fast:
    - name: excluded
      when: ["other/**"]
      run: exit 7
    - name: write contract
      when: ["src/**"]
      run: 'echo report > "$VELA_ARTIFACTS_DIR/test.md"; test -f vela-acp-probe.txt || { echo missing >&2; exit 9; }'
"#,
    )?;
    let hook = root.join(".vela/hooks/PostTaskExec");
    fs::write(&hook, "echo $VELA_VERIFY_STATUS > hook.txt")?;
    git(&root, &["add", "."])?;
    git(&root, &["commit", "-m", "initial"])?;
    let core = Core::open(temp.path().join("home"))?;
    let repo = core.register(&root)?;
    core.trust(&repo, &core.preview(&repo)?.0)?;
    let engine = core.add_engine(
        "fixture",
        Path::new(env!("CARGO_BIN_EXE_vela-wsl")),
        &["--acp-fixture".into()],
    )?;
    core.probe_engine(&engine)?;
    let task = core.create_with_engine(&repo, "修复", true, Some(&engine))?;
    let path = core.task(&task)?.path;
    fs::create_dir(path.join("src"))?;
    fs::write(path.join("src/new.rs"), "change")?;
    fs::write(&hook, "echo changed")?;
    assert!(vela_core::verify(core.clone(), task.clone(), "fast".into()).is_err());
    fs::write(&hook, "echo $VELA_VERIFY_STATUS > hook.txt")?;
    let verify = || {
        let worker = core.clone();
        let id = task.clone();
        thread::spawn(move || vela_core::verify(worker, id, "fast".into()))
    };
    let mut seq = 0;
    let mut pending = || -> Result<String> {
        wait(|| {
            Ok(core
                .events(&task, seq)?
                .iter()
                .any(|event| event.kind == "permission.request"))
        })
        .with_context(|| format!("等待审批，事件：{:?}", core.events(&task, seq)))?;
        let event = core
            .events(&task, seq)?
            .into_iter()
            .find(|event| event.kind == "permission.request")
            .unwrap();
        seq = event.seq;
        Ok(event.data["reqId"].as_str().unwrap().to_owned())
    };
    let worker = verify();
    core.decide(&pending()?, "deny")?;
    assert!(worker.join().unwrap().is_err());
    assert!(!path.join("hook.txt").exists());
    let worker = verify();
    pending()?;
    core.stop(&task)?;
    assert!(worker.join().unwrap().is_err());
    let worker = verify();
    core.decide(&pending()?, "allow_session")?;
    worker.join().unwrap()?;
    assert_eq!(fs::read_to_string(path.join("hook.txt"))?, "failed\n");
    let events = core.events(&task, 0)?;
    assert!(events.iter().any(|event| event.data["status"] == "skipped"));
    let failure = events
        .iter()
        .rev()
        .find(|event| event.data["exitCode"] == 9)
        .context("missing failure")?;
    let run = failure.data["runId"].as_str().unwrap();
    assert_eq!(
        core.evidence(&task, run, 1, "artifacts/test.md")?,
        "cmVwb3J0Cg=="
    );
    assert_eq!(core.evidence(&task, run, 1, "stderr.log")?, "bWlzc2luZwo=");
    assert!(core.evidence(&task, run, 1, "../../native.db").is_err());
    core.repair(&task, run)?;
    core.decide(&pending()?, "allow_once")?;
    wait(|| {
        Ok(core.events(&task, failure.seq)?.iter().any(|event| {
            event.data["stepName"] == "PostTaskExec"
                && event.data["status"] == "passed"
                && event.data["runId"] != run
        }))
    })
    .with_context(|| format!("等待复验，事件：{:?}", core.events(&task, seq)))?;
    assert_eq!(fs::read_to_string(path.join("hook.txt"))?, "passed\n");
    assert!(core.repair(&task, run).is_err());
    Ok(())
}

#[test]
fn mcp_prompt_denial_and_repeat_approval_use_normalized_events() -> Result<()> {
    use serde_json::json;
    use vela_core::{mcp_server, Event, PromptDispatchResult};
    std::env::set_var("VELA_NATIVE_HELPER", env!("CARGO_BIN_EXE_vela-wsl"));
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("repo");
    fs::create_dir(&root)?;
    git(&root, &["init", "-b", "main"])?;
    git(
        &root,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@localhost",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ],
    )?;
    let home = temp.path().join("home");
    let core = Core::open(home.clone())?;
    let repo = core.register(&root)?;
    core.trust(&repo, &core.preview(&repo)?.0)?;
    let engine = core.add_engine(
        "MCP fixture",
        Path::new(env!("CARGO_BIN_EXE_vela-wsl")),
        &["--acp-fixture".into()],
    )?;
    let profile = core.probe_engine(&engine)?;
    ensure!(profile.status == "verified", "{}", profile.reason);
    let task = core.create_with_engine(&repo, "MCP", true, Some(&engine))?;
    let query = |name, args| -> Result<_> {
        let result = mcp_server::invoke(&home, None, name, args, false)?;
        ensure!(result.is_error != Some(true), "{:?}", result.content);
        result.structured_content.context("缺少 MCP 查询结果")
    };
    let policies = core.policies()?;
    let mut cursor = 0;
    // 外部指令每次都要确认，不提供会话授权（issue #95）。
    for (text, choice) in [
        ("拒绝内容", "deny"),
        ("你好", "allow_once"),
        ("再次问好", "allow_once"),
    ] {
        let result = core.prompt_from_mcp(&task, text)?;
        let PromptDispatchResult::PendingApproval { req_id, .. } = result else {
            anyhow::bail!("缺少 MCP 审批")
        };
        assert_eq!(core.task(&task)?.state, "NEEDS_YOU");
        let pending = core.events(&task, cursor)?;
        assert!(pending.iter().any(|e| e.kind == "permission.request"
            && e.data["reqId"] == req_id
            && e.data["allowSessionOption"] == false));
        assert!(!pending.iter().any(|e| e.kind == "message.delta"));
        let approvals = query("approvals_list", json!({"task": task}))?;
        assert_eq!(approvals["approvals"][0]["reqId"], req_id);
        core.decide(&req_id, choice)?;
        wait(|| Ok(core.task(&task)?.state == "READY_FOR_REVIEW"))?;
        let page = query("events_query", json!({"task":task, "cursor":cursor}))?;
        let events: Vec<Event> = serde_json::from_value(page["events"].clone())?;
        assert_eq!(
            query("approvals_list", json!({"task": task}))?["approvals"],
            json!([])
        );
        if choice == "deny" {
            assert!(!events.iter().any(|e| e.data.to_string().contains(text)));
        } else {
            assert!(events.iter().any(|e| e.kind == "message.delta"
                && e.data["role"] == "user"
                && e.data["chunk"] == text));
            assert!(events.iter().any(|e| e.kind == "message.delta"
                && e.data["role"] == "agent"
                && e.data["chunk"] == format!("收到：{text}")));
        }
        cursor = page["nextCursor"].as_i64().context("缺少事件游标")?;
        assert_eq!(cursor, events.last().context("缺少事件")?.seq);
    }
    assert_eq!(core.policies()?, policies);
    Ok(())
}

#[test]
fn register_separate_git_dir_on_native_fs_and_plain_folder() -> Result<()> {
    // issue #459：common dir 与 root 分离但都在原生 fs 时照常注册；
    // 普通文件夹没有 common dir，不受这道校验影响。
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("repo");
    fs::create_dir(&root)?;
    let git_dir = temp.path().join("separate.git");
    let separate = format!("--separate-git-dir={}", git_dir.display());
    git(&root, &["init", &separate, "-b", "main"])?;
    let common = git(
        &root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    assert_eq!(
        Path::new(&common).canonicalize()?,
        git_dir.canonicalize()?,
        "common dir 应为 separate git dir 而非 root/.git"
    );
    let core = Core::open(temp.path().join("profile"))?;
    let repo = core.register(&root)?;
    let entry = core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == repo)
        .context("注册后应能查到仓库")?;
    assert!(entry.is_git);

    let plain = temp.path().join("plain");
    fs::create_dir(&plain)?;
    let plain_id = core.register(&plain)?;
    let plain_entry = core
        .repositories()?
        .into_iter()
        .find(|entry| entry.id == plain_id)
        .context("注册后应能查到普通文件夹")?;
    assert!(!plain_entry.is_git);
    Ok(())
}

#[test]
#[ignore = "requires a writable directory under /mnt in WSL; set VELA_TEST_MNT_DIR"]
fn register_rejects_git_common_dir_on_mnt() -> Result<()> {
    // issue #459 的 WSL 实机形态：root 在 Linux 原生 fs、common dir 在
    // /mnt（separate git dir），注册必须拒绝且不落登记行。CI 无可写的
    // /mnt 目录，故 ignore 并由环境变量指定实机可写目录后手动跑。
    let mnt = std::env::var("VELA_TEST_MNT_DIR")
        .context("请设置 VELA_TEST_MNT_DIR 为 /mnt 下可写目录")?;
    let mnt = Path::new(&mnt);
    ensure!(
        mnt.starts_with("/mnt") && mnt.is_dir(),
        "VELA_TEST_MNT_DIR 必须是 /mnt 下已存在的目录：{}",
        mnt.display()
    );
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let git_dir = mnt.join(format!(
        "vela-test-common-dir-{}-{stamp}.git",
        std::process::id()
    ));
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("repo");
    fs::create_dir(&root)?;
    let separate = format!("--separate-git-dir={}", git_dir.display());
    git(&root, &["init", &separate, "-b", "main"])?;
    let core = Core::open(temp.path().join("profile"))?;
    let result = core.register(&root);
    let repositories = core.repositories()?;
    // 先清理 /mnt 下的测试 git dir，再断言，避免断言失败留垃圾。
    let _ = fs::remove_dir_all(&git_dir);
    let error = result.expect_err("common dir 在 /mnt 时注册必须拒绝");
    assert!(
        format!("{error:#}").contains("Git 公共目录不在 Linux 原生文件系统"),
        "{error:#}"
    );
    assert!(repositories.is_empty(), "拒绝注册不得落登记行");
    Ok(())
}
