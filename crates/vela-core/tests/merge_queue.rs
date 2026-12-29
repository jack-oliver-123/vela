use anyhow::{Context, Result};
use std::{
    fs,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use vela_core::{workspace::git, Core};

fn native_helper() {
    if std::env::var_os("VELA_NATIVE_HELPER").is_some() {
        return;
    }
    #[cfg(target_os = "linux")]
    std::env::set_var("VELA_NATIVE_HELPER", env!("CARGO_BIN_EXE_vela-wsl"));
    #[cfg(windows)]
    {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let release = manifest.join("../../target/release/vela-native.exe");
        let debug = manifest.join("../../target/debug/vela-native.exe");
        let helper = if release.is_file() { release } else { debug };
        assert!(
            helper.is_file(),
            "请先构建 vela-native：{}",
            helper.display()
        );
        std::env::set_var("VELA_NATIVE_HELPER", helper);
    }
}

fn fixture() -> Result<(tempfile::TempDir, tempfile::TempDir, Arc<Core>)> {
    native_helper();
    let home = tempfile::tempdir()?;
    let repo = tempfile::tempdir()?;
    let root = repo.path();
    git(root, &["init", "-b", "main"])?;
    git(root, &["config", "user.name", "Vela"])?;
    git(root, &["config", "user.email", "vela@localhost"])?;
    fs::write(root.join("base.txt"), "base\n")?;
    git(root, &["add", "base.txt"])?;
    git(root, &["commit", "-m", "initial"])?;

    let core = Core::open(home.path().to_path_buf())?;
    let repo_id = core.register(root)?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    Ok((home, repo, core))
}

fn commit_all(path: &std::path::Path, message: &str) -> Result<String> {
    git(path, &["add", "-A"])?;
    git(path, &["commit", "-m", message])?;
    git(path, &["rev-parse", "HEAD"])
}

fn wait_finished(core: &Core, task: &str) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(event) = core
            .events(task, 0)?
            .into_iter()
            .rev()
            .find(|event| event.kind == "merge_queue.finished")
        {
            return Ok(event.data["report"]
                .as_str()
                .context("merge_queue.finished 缺少 report")?
                .to_owned());
        }
        assert!(Instant::now() < deadline, "等待 merge_queue.finished 超时");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn snapshot_reports_statuses_stats_and_queue_membership() -> Result<()> {
    let (_home, repo, core) = fixture()?;
    let root = repo.path();
    let repo_id = core.register(root)?;

    let clean = core.create(&repo_id, "干净分支", true)?;
    let conflict = core.create(&repo_id, "冲突分支", true)?;
    let clean_path = core.task(&clean)?.path;
    let conflict_path = core.task(&conflict)?.path;

    fs::write(clean_path.join("clean.txt"), "line1\nline2\nline3\n")?;
    let clean_head = commit_all(&clean_path, "add clean file")?;
    fs::write(conflict_path.join("base.txt"), "from branch\n")?;
    let conflict_head = commit_all(&conflict_path, "change base on branch")?;
    fs::write(root.join("base.txt"), "from main\n")?;
    let main_head = commit_all(root, "change base on main")?;

    let before = core.merge_queue(&repo_id)?;
    assert_eq!(before.target, "main");
    assert_eq!(before.target_head, main_head);
    assert_eq!(before.target_commits.len(), 2);
    assert_eq!(before.target_commits[0].subject, "initial");
    assert_eq!(before.target_commits[1].subject, "change base on main");
    assert!(before.merging.is_none());
    assert_eq!(before.entries.len(), 2);

    let clean_entry = before
        .entries
        .iter()
        .find(|entry| entry.task.as_deref() == Some(clean.as_str()))
        .context("缺少干净分支")?;
    assert!(clean_entry.active);
    assert_eq!(clean_entry.title.as_deref(), Some("干净分支"));
    assert_eq!(clean_entry.head, clean_head);
    assert_eq!(clean_entry.status, "ready");
    assert_eq!(clean_entry.commit_count, 1);
    assert_eq!((clean_entry.additions, clean_entry.deletions), (3, 0));
    assert_eq!(clean_entry.commits.len(), 1);
    assert_eq!(clean_entry.commits[0].subject, "add clean file");
    assert_eq!(clean_entry.base_index, 0);
    assert_eq!(clean_entry.position, None);
    assert!(clean_entry.lane >= 1);

    let conflict_entry = before
        .entries
        .iter()
        .find(|entry| entry.task.as_deref() == Some(conflict.as_str()))
        .context("缺少冲突分支")?;
    assert_eq!(conflict_entry.head, conflict_head);
    assert_eq!(conflict_entry.status, "conflicts");
    assert_eq!(conflict_entry.conflict_files, ["base.txt"]);
    assert_eq!((conflict_entry.additions, conflict_entry.deletions), (1, 1));
    assert_eq!(conflict_entry.commit_count, 1);
    assert_eq!(conflict_entry.base_index, 0);

    core.merge_queue_enqueue(&clean)?;
    core.merge_queue_enqueue(&conflict)?;
    // 幂等入队：重复调用不改变位置。
    core.merge_queue_enqueue(&clean)?;

    let queued = core.merge_queue(&repo_id)?;
    let clean_queued = queued
        .entries
        .iter()
        .find(|entry| entry.task.as_deref() == Some(clean.as_str()))
        .unwrap();
    let conflict_queued = queued
        .entries
        .iter()
        .find(|entry| entry.task.as_deref() == Some(conflict.as_str()))
        .unwrap();
    assert_eq!(clean_queued.status, "queued");
    assert_eq!(clean_queued.position, Some(1));
    assert_eq!(conflict_queued.status, "conflicts");
    assert_eq!(conflict_queued.position, Some(2));
    assert_ne!(clean_queued.lane, conflict_queued.lane);

    core.merge_queue_dequeue(&conflict)?;
    let after = core.merge_queue(&repo_id)?;
    let conflict_after = after
        .entries
        .iter()
        .find(|entry| entry.task.as_deref() == Some(conflict.as_str()))
        .unwrap();
    assert_eq!(conflict_after.position, None);
    assert_eq!(conflict_after.status, "conflicts");
    assert_eq!(
        after
            .entries
            .iter()
            .find(|entry| entry.task.as_deref() == Some(clean.as_str()))
            .unwrap()
            .position,
        Some(1)
    );
    assert!(core
        .events(&clean, 0)?
        .iter()
        .any(|event| event.kind == "merge_queue.enqueued"));
    assert!(core
        .events(&conflict, 0)?
        .iter()
        .any(|event| event.kind == "merge_queue.dequeued"));
    Ok(())
}

#[test]
fn run_stops_on_conflict_without_bypassing_approval() -> Result<()> {
    let (_home, repo, core) = fixture()?;
    let root = repo.path();
    let repo_id = core.register(root)?;
    let clean = core.create(&repo_id, "干净分支", true)?;
    let conflict = core.create(&repo_id, "冲突分支", true)?;
    let clean_path = core.task(&clean)?.path;
    let conflict_path = core.task(&conflict)?.path;

    fs::write(clean_path.join("clean.txt"), "clean\n")?;
    commit_all(&clean_path, "add clean file")?;
    fs::write(conflict_path.join("base.txt"), "from branch\n")?;
    commit_all(&conflict_path, "change base on branch")?;
    fs::write(root.join("base.txt"), "from main\n")?;
    commit_all(root, "change base on main")?;

    // 冲突分支排在最前：无需审批就能触发冲突停点，后续分支不再处理。
    core.merge_queue_enqueue(&conflict)?;
    core.merge_queue_enqueue(&clean)?;
    core.merge_queue_run(&repo_id)?;
    let report = wait_finished(&core, &conflict)?;
    assert!(report.contains("冲突"), "{report}");
    assert!(core
        .events(&conflict, 0)?
        .iter()
        .any(|event| event.kind == "merge_queue.conflict"));
    assert_eq!(core.task(&conflict)?.state, "NEEDS_YOU");
    // 未获批准，main 与干净分支均未被合并，干净分支也没有审批请求。
    assert_eq!(fs::read_to_string(root.join("base.txt"))?, "from main\n");
    assert!(!root.join("clean.txt").exists());
    assert!(!core
        .events(&clean, 0)?
        .iter()
        .any(|event| event.kind == "permission.request"));
    let after = core.merge_queue(&repo_id)?;
    assert!(after.merging.is_none());
    assert_eq!(after.message.as_deref(), Some(report.as_str()));
    assert_eq!(
        after
            .entries
            .iter()
            .find(|entry| entry.task.as_deref() == Some(clean.as_str()))
            .unwrap()
            .position,
        Some(2)
    );
    Ok(())
}

#[test]
fn run_merges_approved_branch_with_explicit_approval() -> Result<()> {
    let (_home, repo, core) = fixture()?;
    let root = repo.path();
    let repo_id = core.register(root)?;
    let clean = core.create(&repo_id, "干净分支", true)?;
    let clean_path = core.task(&clean)?.path;
    let branch = core.task(&clean)?.branch;
    fs::write(clean_path.join("clean.txt"), "line1\nline2\n")?;
    let branch_head = commit_all(&clean_path, "add clean file")?;
    core.merge_queue_enqueue(&clean)?;
    let original_head = git(root, &["rev-parse", "HEAD"])?;

    let approver = core.clone();
    let approver_task = clean.clone();
    let approver_branch = branch.clone();
    let approver_head = original_head.clone();
    let handle = std::thread::spawn(move || -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(approval) = approver.pending_approval(&approver_task)? {
                assert!(approval.target.starts_with(&format!(
                    "merge-queue:{approver_branch} → main@{approver_head}：合并 + build + test"
                )));
                approver.decide(&approval.request, "allow_once")?;
                return Ok(());
            }
            assert!(Instant::now() < deadline, "等待审批超时");
            std::thread::sleep(Duration::from_millis(20));
        }
    });

    core.merge_queue_run(&repo_id)?;
    let report = wait_finished(&core, &clean)?;
    handle.join().unwrap()?;
    assert!(report.contains("已合并到 main"), "{report}");
    assert_eq!(
        fs::read_to_string(root.join("clean.txt"))?.replace("\r\n", "\n"),
        "line1\nline2\n"
    );
    let new_head = git(root, &["rev-parse", "HEAD"])?;
    assert_ne!(new_head, original_head);
    assert_eq!(git(root, &["rev-parse", "HEAD^1"])?, original_head);
    assert_eq!(git(root, &["rev-parse", "HEAD^2"])?, branch_head);

    let merged = core
        .events(&clean, 0)?
        .into_iter()
        .find(|event| event.kind == "merge_queue.merged")
        .context("缺少 merge_queue.merged 事件")?;
    assert_eq!(merged.data["branch"], branch);
    assert_eq!(merged.data["commit"], new_head);
    assert_eq!(merged.data["target"], "main");
    assert_eq!(core.task(&clean)?.state, "READY_FOR_REVIEW");

    let after = core.merge_queue(&repo_id)?;
    assert!(after.merging.is_none());
    assert_eq!(after.message.as_deref(), Some(report.as_str()));
    let entry = after
        .entries
        .iter()
        .find(|entry| entry.branch == branch)
        .unwrap();
    assert_eq!(entry.status, "merged");
    assert_eq!(entry.position, None);
    // 临时合并区已清理，任务分支与任务工作树均保留。
    assert_eq!(git(root, &["worktree", "list"])?.lines().count(), 2);
    git(root, &["rev-parse", "--verify", &branch])?;
    assert!(clean_path.join("clean.txt").is_file());
    Ok(())
}
