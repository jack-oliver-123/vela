#![cfg(target_os = "linux")]

use anyhow::Result;
use vela_core::{bridge::Endpoint, Core};

#[test]
fn selected_local_base_creates_an_isolated_git_worktree() -> Result<()> {
    if std::env::var_os("VELA_NATIVE_HELPER").is_none() {
        std::env::set_var("VELA_NATIVE_HELPER", env!("CARGO_BIN_EXE_vela-wsl"));
    }
    let home = tempfile::tempdir()?;
    let repo = tempfile::tempdir()?;
    let git = |args: &[&str]| vela_core::workspace::git(repo.path(), args);
    git(&["init", "-b", "main"])?;
    git(&["config", "user.name", "Vela"])?;
    git(&["config", "user.email", "vela@localhost"])?;
    std::fs::write(repo.path().join("README.md"), "base\n")?;
    git(&["add", "README.md"])?;
    git(&["commit", "-m", "initial"])?;
    let old = git(&["rev-parse", "HEAD"])?;
    git(&["branch", "release/v1"])?;
    git(&["tag", "only-a-tag"])?;
    git(&["update-ref", "refs/remotes/origin/remote-only", &old])?;
    git(&[
        "symbolic-ref",
        "refs/heads/remote-alias",
        "refs/remotes/origin/remote-only",
    ])?;
    std::fs::write(repo.path().join("README.md"), "main revision\n")?;
    git(&["commit", "-am", "advance main"])?;
    let head = git(&["rev-parse", "HEAD"])?;
    std::fs::write(repo.path().join("README.md"), "dirty checkout\n")?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(repo.path())?;

    let endpoint = Endpoint::Local(core.clone());
    assert_eq!(
        endpoint.local_branch_refs(&repo_id)?,
        ["refs/heads/main", "refs/heads/release/v1"]
    );
    assert!(core
        .create_at_branch(
            &repo_id,
            "不信任",
            true,
            Some("vela-builtin"),
            "refs/heads/release/v1"
        )
        .is_err());
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    for bad in [
        "--all",
        "release/v1",
        "refs/tags/only-a-tag",
        "refs/remotes/origin/remote-only",
        "refs/heads/release/v1^{commit}",
        "refs/heads/missing",
        "refs/heads/remote-alias",
    ] {
        assert!(
            core.create_at_branch(&repo_id, "无效", true, Some("vela-builtin"), bad)
                .is_err(),
            "{bad}"
        );
    }
    assert!(core
        .create_at_branch(
            &repo_id,
            "本地",
            false,
            Some("vela-builtin"),
            "refs/heads/release/v1"
        )
        .is_err());
    assert!(core.tasks()?.is_empty());

    let task_id = endpoint.create_at_branch(
        &repo_id,
        "隔离发布分支",
        true,
        Some("vela-builtin"),
        "refs/heads/release/v1",
    )?;
    let task = core.task(&task_id)?;
    assert_eq!(task.base, old);
    assert_eq!(
        vela_core::workspace::git(&task.path, &["rev-parse", "HEAD"])?,
        old
    );
    assert_eq!(
        std::fs::read_to_string(task.path.join("README.md"))?,
        "base\n"
    );
    assert_eq!(git(&["branch", "--show-current"])?, "main");
    assert_eq!(git(&["rev-parse", "HEAD"])?, head);
    assert_eq!(
        std::fs::read_to_string(repo.path().join("README.md"))?,
        "dirty checkout\n"
    );
    let default = core.create_with_engine(&repo_id, "默认分支", true, Some("vela-builtin"))?;
    assert_eq!(core.task(&default)?.base, head);
    Ok(())
}
