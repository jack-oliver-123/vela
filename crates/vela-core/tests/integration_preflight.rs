#![cfg(target_os = "linux")]

use anyhow::Result;
use std::{
    fs,
    sync::{Arc, Once},
};
use vela_core::{bridge::Endpoint, workspace::git, Core, PreflightWorkingTree};

const VALID: &str = r#"version: 1
verify:
  integration:
    - name: build
      run: touch preflight-build-must-not-run
    - name: test
      run: touch preflight-test-must-not-run
"#;

fn fixture(config: &str) -> Result<(tempfile::TempDir, tempfile::TempDir, Arc<Core>, String)> {
    // Both tests share this integration-test process. Initialize before either
    // fixture uses Git, and never restore the environment while either runs.
    static GIT_FIXTURE_ENV: Once = Once::new();
    GIT_FIXTURE_ENV.call_once(|| {
        // Vela clears GIT_CONFIG_* from git children, so isolate the
        // global config through an empty HOME (whitelisted) instead.
        let home =
            std::env::temp_dir().join(format!("vela-git-fixture-home-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("HOME", &home);
        std::env::set_var("XDG_CONFIG_HOME", &home);
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_CONFIG_COUNT", "0");
        std::env::remove_var("GIT_CONFIG_PARAMETERS");
        if std::env::var_os("VELA_NATIVE_HELPER").is_none() {
            std::env::set_var("VELA_NATIVE_HELPER", env!("CARGO_BIN_EXE_vela-wsl"));
        }
    });
    let home = tempfile::tempdir()?;
    let repo = tempfile::tempdir()?;
    let root = repo.path();
    git(root, &["init", "-b", "main"])?;
    git(root, &["config", "user.name", "Vela"])?;
    git(root, &["config", "user.email", "vela@localhost"])?;
    fs::write(root.join(".vela.yaml"), config)?;
    fs::write(root.join("initial.txt"), "initial\n")?;
    git(root, &["add", ".vela.yaml", "initial.txt"])?;
    git(root, &["commit", "-m", "initial"])?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(root)?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let id = core.create_with_engine(&repo_id, "preflight", true, Some("vela-builtin"))?;
    Ok((home, repo, core, id))
}

#[test]
fn reads_target_and_branch_ancestry_without_writing_or_running_verification() -> Result<()> {
    let (_home, repo, core, id) = fixture(VALID)?;
    let task = core.task(&id)?;
    let root = repo.path();
    let endpoint = Endpoint::Local(core.clone());
    let before = endpoint.integration_preflight(&id)?;
    assert_eq!(before.target_branch.as_deref(), Some("main"));
    assert_eq!(before.independent_commits, Some(false));
    assert!(!before.ready);

    let tracked = task.path.join("initial.txt");
    fs::write(&tracked, "independent work\n")?;
    let dirty = endpoint.integration_preflight(&id)?;
    assert!(matches!(dirty.working_tree, PreflightWorkingTree::Dirty));
    assert!(!dirty.ready);
    git(&task.path, &["commit", "-am", "task"])?;
    let source = git(&task.path, &["rev-parse", "HEAD"])?;
    let target = git(root, &["rev-parse", "HEAD"])?;
    let index = std::path::PathBuf::from(git(&task.path, &["rev-parse", "--absolute-git-dir"])?)
        .join("index");
    let index_bytes = fs::read(&index)?;
    let index_time = fs::metadata(&index)?.modified()?;
    let event_count = core.events(&id, 0)?.len();
    let state = core.task(&id)?.state;
    let revision = core.revision();
    let ready = endpoint.integration_preflight(&id)?;
    assert!(ready.ready && ready.verification_configured);
    assert_eq!(ready.worktree_branch, task.branch);
    assert_eq!(ready.target_branch.as_deref(), Some("main"));
    assert_eq!(ready.independent_commits, Some(true));
    assert_eq!(
        serde_json::to_value(&ready)?,
        serde_json::json!({"task":id,"worktreeBranch":task.branch,"targetBranch":"main",
          "workingTree":"clean","independentCommits":true,"verificationConfigured":true,"ready":true})
    );
    assert_eq!(fs::read(&index)?, index_bytes);
    assert_eq!(fs::metadata(index)?.modified()?, index_time);
    assert_eq!(git(&task.path, &["rev-parse", "HEAD"])?, source);
    assert_eq!(git(root, &["rev-parse", "HEAD"])?, target);
    assert_eq!(git(root, &["status", "--porcelain"])?, "");
    assert_eq!(git(&task.path, &["status", "--porcelain"])?, "");
    assert_eq!(fs::read_to_string(&tracked)?, "independent work\n");
    assert_eq!(core.events(&id, 0)?.len(), event_count);
    assert_eq!(core.task(&id)?.state, state);
    assert_eq!(core.revision(), revision);
    for scope in [root, &task.path] {
        for sentinel in [
            "preflight-build-must-not-run",
            "preflight-test-must-not-run",
        ] {
            assert!(!scope.join(sentinel).exists());
        }
    }

    // HEADs still differ after main absorbs the task and advances. Mere SHA
    // inequality must not be presented as an independent task commit.
    git(root, &["merge", "--ff-only", &task.branch])?;
    fs::write(root.join("new-main.txt"), "advanced\n")?;
    git(root, &["add", "new-main.txt"])?;
    git(root, &["commit", "-m", "advance target"])?;
    assert_ne!(git(root, &["rev-parse", "HEAD"])?, source);
    let absorbed = endpoint.integration_preflight(&id)?;
    assert_eq!(absorbed.independent_commits, Some(false));
    assert!(!absorbed.ready);

    git(root, &["checkout", "--detach"])?;
    let detached = endpoint.integration_preflight(&id)?;
    assert_eq!(detached.target_branch, None);
    assert_eq!(detached.independent_commits, None);
    assert!(!detached.ready);
    Ok(())
}

#[test]
fn missing_or_untrusted_config_and_git_filters_never_report_ready_or_reveal_values() -> Result<()> {
    let (_home, repo, core, id) = fixture("version: 1\n")?;
    let task = core.task(&id)?;
    let missing = core.integration_preflight(&id)?;
    assert!(!missing.verification_configured);
    assert!(!missing.ready);

    let marker = repo.path().join("filter-must-not-run");
    git(
        &task.path,
        &[
            "config",
            "filter.fixture.clean",
            &format!("touch {}", marker.display()),
        ],
    )?;
    let changed_path = "odd\n160000 file.txt";
    fs::write(task.path.join(changed_path), "ordinary file\n")?;
    git(&task.path, &["add", "--", changed_path])?;
    let unused = serde_json::to_value(core.integration_preflight(&id)?)?;
    assert_eq!(unused["workingTreeReason"], "filter_configuration");
    assert!(!marker.exists());

    fs::write(task.path.join(".gitattributes"), "* filter=fixture\n")?;
    fs::write(task.path.join(changed_path), "modified tracked file\n")?;
    let head = git(&task.path, &["rev-parse", "HEAD"])?;
    let index = std::path::PathBuf::from(git(&task.path, &["rev-parse", "--absolute-git-dir"])?)
        .join("index");
    let index_bytes = fs::read(&index)?;
    let revision = core.revision();
    let filtered = core.integration_preflight(&id)?;
    assert!(matches!(
        filtered.working_tree,
        PreflightWorkingTree::Unknown
    ));
    assert!(!filtered.ready);
    let report = serde_json::to_value(filtered)?;
    assert_eq!(report["workingTreeReason"], "filter_configuration");
    assert!(!report.to_string().contains("filter-must-not-run"));
    assert!(!marker.exists());
    assert_eq!(fs::read(&index)?, index_bytes);
    assert_eq!(git(&task.path, &["rev-parse", "HEAD"])?, head);
    assert_eq!(core.revision(), revision);

    fs::write(
        repo.path().join(".vela.yaml"),
        "broken TEST_CONFIGURATION_SENTINEL: [",
    )?;
    let error = core.integration_preflight(&id).unwrap_err().to_string();
    assert_eq!(error, "无法确认任务可预检，请检查工作树状态和仓库信任。");
    assert!(!error.contains("TEST_CONFIGURATION_SENTINEL"));
    Ok(())
}

#[test]
fn gitlink_blocks_status_without_reading_submodule() -> Result<()> {
    let (_home, _repo, core, id) = fixture(VALID)?;
    let task = core.task(&id)?;
    let head = git(&task.path, &["rev-parse", "HEAD"])?;
    git(
        &task.path,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{head},module"),
        ],
    )?;
    let result = serde_json::to_value(core.integration_preflight(&id)?)?;
    assert_eq!(result["workingTree"], "unknown");
    assert_eq!(result["workingTreeReason"], "submodule");
    assert_eq!(result["ready"], false);
    Ok(())
}
