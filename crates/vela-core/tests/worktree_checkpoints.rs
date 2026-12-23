#![cfg(target_os = "linux")]

use anyhow::Result;
use std::{fs, sync::Arc};
use vela_core::{workspace::git, Core};

fn workspace_for(
    managed: bool,
) -> Result<(tempfile::TempDir, tempfile::TempDir, Arc<Core>, String)> {
    if std::env::var_os("VELA_NATIVE_HELPER").is_none() {
        std::env::set_var("VELA_NATIVE_HELPER", env!("CARGO_BIN_EXE_vela-wsl"));
    }
    let home = tempfile::tempdir()?;
    let repo = tempfile::tempdir()?;
    let root = repo.path();
    git(root, &["init", "-b", "main"])?;
    git(root, &["config", "user.name", "Vela"])?;
    git(root, &["config", "user.email", "vela@localhost"])?;
    fs::write(root.join("tracked.txt"), "root\n")?;
    fs::write(root.join(".gitignore"), "ignored/\n")?;
    git(root, &["add", "tracked.txt", ".gitignore"])?;
    git(root, &["commit", "-m", "initial"])?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(root)?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let task = core.create_with_engine(&repo_id, "checkpoint", managed, Some("vela-builtin"))?;
    Ok((home, repo, core, task))
}

fn workspace() -> Result<(tempfile::TempDir, tempfile::TempDir, Arc<Core>, String)> {
    workspace_for(true)
}

#[test]
fn local_checkpoint_rejects_other_or_detached_head_without_touching_files_or_index() -> Result<()> {
    let (_home, repo, core, id) = workspace_for(false)?;
    let root = repo.path();
    assert!(!core.task(&id)?.managed);
    assert_eq!(core.task(&id)?.branch, "main");
    let file = root.join("tracked.txt");
    fs::write(&file, "checkpoint\n")?;
    let target = core.checkpoint(&id, false)?;
    git(root, &["restore", "tracked.txt"])?;
    git(root, &["switch", "-c", "other"])?;
    for detached in [false, true] {
        if detached {
            git(root, &["reset", "--hard", "HEAD"])?;
            git(root, &["switch", "--detach"])?;
        }
        fs::write(&file, "staged on different HEAD\n")?;
        git(root, &["add", "tracked.txt"])?;
        fs::write(&file, "unstaged on different HEAD\n")?;
        let head = git(root, &["rev-parse", "HEAD"])?;
        let index = fs::read(root.join(".git/index"))?;
        let before = core.events(&id, 0)?.len();
        let refs = git(root, &["for-each-ref", "refs/vela/checkpoints/"])?;
        let result = core.checkpoint(&id, true);
        assert!(
            result.is_err(),
            "unexpected restore on a different HEAD: {result:?}"
        );
        assert_eq!(fs::read_to_string(&file)?, "unstaged on different HEAD\n");
        assert_eq!(fs::read(root.join(".git/index"))?, index);
        assert_eq!(git(root, &["rev-parse", "HEAD"])?, head);
        assert_eq!(
            git(root, &["for-each-ref", "refs/vela/checkpoints/"])?,
            refs
        );
        assert_eq!(core.events(&id, 0)?.len(), before);
    }
    git(root, &["reset", "--hard", "HEAD"])?;
    git(root, &["switch", "main"])?;
    let safety = core.checkpoint(&id, true)?;
    assert_ne!(target, safety);
    assert_eq!(fs::read_to_string(file)?, "checkpoint\n");
    Ok(())
}

#[test]
fn checkpoint_restore_saves_previous_files_and_rejects_an_outdated_commit_preview() -> Result<()> {
    let (_home, repo, core, id) = workspace()?;
    let task = core.task(&id)?;
    let git_task = |args: &[&str]| git(&task.path, args);
    let head = git_task(&["rev-parse", "HEAD"])?;
    let tracked = task.path.join("tracked.txt");
    let untracked = task.path.join("later.txt");
    let ignored_dir = task.path.join("ignored");
    fs::create_dir(&ignored_dir)?;
    let ignored = ignored_dir.join("notes.txt");
    fs::write(&tracked, "checkpoint\n")?;
    let baseline = core.checkpoint(&id, false)?;
    fs::write(&tracked, "new edits\n")?;
    fs::write(&untracked, "untracked content\n")?;
    fs::write(&ignored, "private local cache\n")?;

    let safety = core.checkpoint(&id, true)?;
    assert_ne!(baseline, safety);
    assert_eq!(fs::read_to_string(&tracked)?, "checkpoint\n");
    assert!(!untracked.exists(), "a restore applies the recorded tree");
    assert_eq!(
        git_task(&["show", &format!("{safety}:later.txt")])?,
        "untracked content",
        "the automatic safety checkpoint keeps recoverable untracked content"
    );
    assert_eq!(fs::read_to_string(&ignored)?, "private local cache\n");

    core.checkpoint(&id, true)?;
    assert_eq!(fs::read_to_string(&tracked)?, "new edits\n");
    assert_eq!(fs::read_to_string(&untracked)?, "untracked content\n");
    assert_eq!(fs::read_to_string(&ignored)?, "private local cache\n");
    assert_eq!(git_task(&["rev-parse", "HEAD"])?, head);
    assert_eq!(git(repo.path(), &["status", "--porcelain"])?, "");

    let stale = core.preview_commit(&id)?;
    assert!(stale.diff.contains("untracked content"));
    fs::write(&tracked, "different content after preview\n")?;
    let status = git_task(&["status", "--porcelain"])?;
    let stale_error = core.commit(&stale, "must not commit").unwrap_err();
    assert!(stale_error.to_string().contains("变更已更新"));
    assert_eq!(git_task(&["rev-parse", "HEAD"])?, head);
    assert_eq!(git_task(&["status", "--porcelain"])?, status);
    assert_eq!(
        fs::read_to_string(&tracked)?,
        "different content after preview\n"
    );
    assert_eq!(fs::read_to_string(&untracked)?, "untracked content\n");

    let current = core.preview_commit(&id)?;
    let committed = core.commit(&current, "reviewed fixture commit")?;
    assert_eq!(git_task(&["rev-parse", "HEAD"])?, committed);
    assert_ne!(committed, head);
    assert_eq!(
        git_task(&["show", "HEAD:tracked.txt"])?,
        "different content after preview"
    );
    assert_eq!(git_task(&["show", "HEAD:later.txt"])?, "untracked content");
    assert_eq!(fs::read_to_string(&ignored)?, "private local cache\n");
    assert_eq!(git(repo.path(), &["rev-parse", "HEAD"])?, head);
    Ok(())
}

#[test]
fn detached_managed_worktree_cannot_be_restored() -> Result<()> {
    let (_home, _repo, core, id) = workspace()?;
    let task = core.task(&id)?;
    let file = task.path.join("tracked.txt");
    fs::write(&file, "recorded\n")?;
    core.checkpoint(&id, false)?;
    git(&task.path, &["checkout", "--detach"])?;
    fs::write(&file, "different branch edits\n")?;
    let before = core.events(&id, 0)?.len();

    let result = core.checkpoint(&id, true);
    assert!(
        result.is_err(),
        "restore touched an unexpected branch: {result:?}"
    );
    assert_eq!(fs::read_to_string(&file)?, "different branch edits\n");
    assert_eq!(core.events(&id, 0)?.len(), before);
    Ok(())
}

#[test]
fn restore_rejects_an_ignored_file_that_the_saved_tree_would_replace() -> Result<()> {
    let (_home, _repo, core, id) = workspace()?;
    let task = core.task(&id)?;
    let ignore_file = task.path.join(".gitignore");
    let ignored_dir = task.path.join("ignored");
    fs::create_dir(&ignored_dir)?;
    let file = ignored_dir.join("local.txt");
    fs::write(&ignore_file, "")?;
    fs::write(&file, "old checkpoint data\n")?;
    core.checkpoint(&id, false)?;

    fs::write(&ignore_file, "ignored/\n")?;
    fs::write(&file, "new ignored local data\n")?;
    assert_eq!(
        git(&task.path, &["check-ignore", "ignored/local.txt"])?,
        "ignored/local.txt"
    );
    let before = core.events(&id, 0)?.len();
    let error = core.checkpoint(&id, true).unwrap_err();
    assert!(error.to_string().contains("ignored/local.txt"));
    assert_eq!(fs::read_to_string(&file)?, "new ignored local data\n");
    assert_eq!(fs::read_to_string(&ignore_file)?, "ignored/\n");
    assert_eq!(
        core.events(&id, 0)?.len(),
        before,
        "rejection must not move the latest checkpoint"
    );
    // Removing the obstacle leaves the original target available for retry.
    fs::remove_file(&file)?;
    core.checkpoint(&id, true)?;
    assert_eq!(fs::read_to_string(&file)?, "old checkpoint data\n");
    Ok(())
}

#[test]
fn checkpoint_keeps_files_already_tracked_even_if_they_match_new_ignore_rules() -> Result<()> {
    let (_home, _repo, core, id) = workspace()?;
    let task = core.task(&id)?;
    fs::write(task.path.join(".gitignore"), "tracked.txt\n")?;
    fs::write(task.path.join("tracked.txt"), "new tracked data\n")?;
    let reference = core.checkpoint(&id, false)?;
    assert_eq!(
        git(&task.path, &["show", &format!("{reference}:tracked.txt")])?,
        "new tracked data"
    );
    Ok(())
}

#[test]
fn post_commit_git_index_merge_never_discards_concurrent_staging() -> Result<()> {
    for overlaps in [false, true] {
        let (_home, _repo, core, id) = workspace()?;
        let task = core.task(&id)?;
        let git_task = |args: &[&str]| git(&task.path, args);
        let head = git_task(&["rev-parse", "HEAD"])?;
        fs::write(task.path.join("tracked.txt"), "reviewed content\n")?;
        let preview = serde_json::to_value(core.preview_commit(&id)?)?;
        let tree = preview["tree"].as_str().unwrap();
        let candidate = git_task(&["commit-tree", tree, "-p", &head, "-m", "reviewed fixture"])?;

        let file = if overlaps {
            "tracked.txt"
        } else {
            "manual.txt"
        };
        fs::write(task.path.join(file), "concurrently staged content\n")?;
        git_task(&["add", file])?;
        // Simulate external staging between Vela's preview validation and
        // post-commit index update, using only this disposable worktree.
        git_task(&[
            "update-ref",
            &format!("refs/heads/{}", task.branch),
            &candidate,
            &head,
        ])?;
        let result = git_task(&["read-tree", "-i", "-m", &head, tree]);
        assert_eq!(result.is_err(), overlaps, "{result:?}");
        assert_eq!(
            git_task(&["show", &format!(":{file}")])?,
            "concurrently staged content"
        );
        assert_eq!(
            fs::read_to_string(task.path.join(file))?,
            "concurrently staged content\n"
        );
    }
    Ok(())
}

#[test]
fn diff_and_checkpoint_never_carry_protected_content() -> Result<()> {
    let (_home, _repo, core, id) = workspace()?;
    let task = core.task(&id)?;
    let tracked = task.path.join("tracked.txt");
    let env_file = task.path.join(".env");
    fs::create_dir(task.path.join("sub"))?;
    let pem = task.path.join("sub").join("server.pem");
    fs::write(&tracked, "checkpoint\n")?;
    fs::write(&env_file, "TOKEN=secret-one\n")?;
    fs::write(&pem, "key-material\n")?;
    fs::write(task.path.join(".vela.yaml"), "hooks: secret-hook\n")?;

    // Model-facing diff hides protected and repository-config content but
    // still shows ordinary changes and names what was hidden.
    let diff = core.diff(&id)?;
    assert!(diff.contains("+checkpoint"), "{diff}");
    assert!(!diff.contains("secret-one"), "{diff}");
    assert!(!diff.contains("key-material"), "{diff}");
    assert!(!diff.contains("secret-hook"), "{diff}");
    assert!(diff.contains(".env"), "{diff}");
    assert!(diff.contains("sub/server.pem"), "{diff}");

    // Checkpoint refs must not retain protected content.
    let reference = core.checkpoint(&id, false)?;
    let names = git(&task.path, &["ls-tree", "-r", "--name-only", &reference])?;
    assert!(!names.lines().any(|name| name == ".env"), "{names}");
    assert!(
        !names.lines().any(|name| name == "sub/server.pem"),
        "{names}"
    );
    assert_eq!(
        git(&task.path, &["show", &format!("{reference}:tracked.txt")])?,
        "checkpoint"
    );

    // Restore reverts ordinary files but preserves current protected
    // files: a modified .env keeps its new value and a deleted .pem is
    // not resurrected from the checkpoint.
    fs::write(&tracked, "later\n")?;
    fs::write(&env_file, "TOKEN=secret-two\n")?;
    fs::remove_file(&pem)?;
    let safety = core.checkpoint(&id, true)?;
    assert_eq!(fs::read_to_string(&tracked)?, "checkpoint\n");
    assert_eq!(fs::read_to_string(&env_file)?, "TOKEN=secret-two\n");
    assert!(!pem.exists(), "deleted protected file must stay deleted");
    let safety_names = git(&task.path, &["ls-tree", "-r", "--name-only", &safety])?;
    assert!(
        !safety_names.lines().any(|name| name == ".env"),
        "{safety_names}"
    );
    Ok(())
}

#[test]
fn checkpoint_retry_never_overwrites_unregistered_orphan_ref() -> Result<()> {
    // issue #137: a snapshot whose DB registration failed leaves an
    // unregistered ref; the retry must use a fresh unique ref and leave
    // the orphan untouched instead of overwriting it.
    let (_home, _repo, core, id) = workspace()?;
    let task = core.task(&id)?;
    let orphan = format!("refs/vela/checkpoints/{id}/1");
    let head = git(&task.path, &["rev-parse", "HEAD"])?;
    git(&task.path, &["update-ref", &orphan, &head])?;
    fs::write(task.path.join("tracked.txt"), "retry\n")?;
    let reference = core.checkpoint(&id, false)?;
    assert_ne!(reference, orphan);
    assert_eq!(git(&task.path, &["rev-parse", &orphan])?, head);
    assert_eq!(
        git(&task.path, &["show", &format!("{reference}:tracked.txt")])?,
        "retry"
    );
    let second = core.checkpoint(&id, false)?;
    assert_ne!(second, reference);
    Ok(())
}
