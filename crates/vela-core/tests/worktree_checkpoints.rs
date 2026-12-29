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

#[test]
fn checkpoint_restore_preserves_staged_only_content_in_safety_snapshot() -> Result<()> {
    // issue #363: a staged version differing from the worktree (MM)
    // used to be lost when restore reset the real index, because the
    // safety snapshot only captured worktree content.
    let (_home, _repo, core, id) = workspace()?;
    let task = core.task(&id)?;
    let git_task = |args: &[&str]| git(&task.path, args);
    let tracked = task.path.join("tracked.txt");
    fs::write(&tracked, "checkpoint\n")?;
    core.checkpoint(&id, false)?;

    fs::write(&tracked, "staged version\n")?;
    git_task(&["add", "tracked.txt"])?;
    fs::write(&tracked, "worktree version\n")?;
    let staged_new = task.path.join("staged-only.txt");
    fs::write(&staged_new, "staged new file\n")?;
    git_task(&["add", "staged-only.txt"])?;
    fs::write(&staged_new, "worktree new file\n")?;
    let status = git_task(&["status", "--porcelain"])?;
    assert!(status.contains("MM tracked.txt"), "{status}");
    assert!(status.contains("AM staged-only.txt"), "{status}");

    let safety = core.checkpoint(&id, true)?;
    assert_eq!(fs::read_to_string(&tracked)?, "checkpoint\n");
    assert!(!staged_new.exists(), "a restore applies the recorded tree");
    assert_eq!(
        git_task(&["show", ":tracked.txt"])?,
        "root",
        "restore clears the pre-restore staging from the real index"
    );
    assert_eq!(
        git_task(&["show", &format!("{safety}^2:tracked.txt")])?,
        "staged version",
        "the safety snapshot records the staged index tree"
    );
    assert_eq!(
        git_task(&["show", &format!("{safety}^2:staged-only.txt")])?,
        "staged new file"
    );

    // Restoring the safety snapshot brings back both the worktree
    // content and the exact staged state.
    core.checkpoint(&id, true)?;
    assert_eq!(fs::read_to_string(&tracked)?, "worktree version\n");
    assert_eq!(fs::read_to_string(&staged_new)?, "worktree new file\n");
    assert_eq!(git_task(&["show", ":tracked.txt"])?, "staged version");
    assert_eq!(git_task(&["show", ":staged-only.txt"])?, "staged new file");
    let status = git_task(&["status", "--porcelain"])?;
    assert!(status.contains("MM tracked.txt"), "{status}");
    assert!(status.contains("AM staged-only.txt"), "{status}");
    Ok(())
}

#[test]
fn staged_protected_content_never_enters_checkpoint() -> Result<()> {
    // issue #363 with #120: recording the staged index must not make
    // a staged protected blob reachable from the checkpoint ref.
    let (_home, _repo, core, id) = workspace()?;
    let task = core.task(&id)?;
    let git_task = |args: &[&str]| git(&task.path, args);
    let tracked = task.path.join("tracked.txt");
    let env_file = task.path.join(".env");
    fs::write(&tracked, "checkpoint\n")?;
    core.checkpoint(&id, false)?;

    fs::write(&env_file, "TOKEN=staged-secret\n")?;
    git_task(&["add", ".env"])?;
    let staged_oid = git_task(&["rev-parse", ":.env"])?;
    fs::write(&env_file, "TOKEN=worktree-secret\n")?;
    fs::write(&tracked, "staged version\n")?;
    git_task(&["add", "tracked.txt"])?;
    fs::write(&tracked, "worktree version\n")?;

    let safety = core.checkpoint(&id, true)?;
    assert_eq!(fs::read_to_string(&tracked)?, "checkpoint\n");
    assert_eq!(
        fs::read_to_string(&env_file)?,
        "TOKEN=worktree-secret\n",
        "restore preserves the current protected worktree file"
    );
    let objects = git_task(&["rev-list", "--objects", &safety])?;
    assert!(
        !objects.contains(&staged_oid),
        "staged protected blob must not be reachable from the checkpoint: {objects}"
    );
    let index_names = git_task(&["ls-tree", "-r", "--name-only", &format!("{safety}^2")])?;
    assert!(
        !index_names.lines().any(|name| name == ".env"),
        "{index_names}"
    );

    core.checkpoint(&id, true)?;
    assert_eq!(fs::read_to_string(&tracked)?, "worktree version\n");
    assert_eq!(git_task(&["show", ":tracked.txt"])?, "staged version");
    assert_eq!(
        git_task(&["ls-files", ".env"])?,
        "",
        "the staged protected entry is not restored into the index"
    );
    assert_eq!(fs::read_to_string(&env_file)?, "TOKEN=worktree-secret\n");
    Ok(())
}

#[test]
fn restore_rejects_unmerged_index_without_touching_anything() -> Result<()> {
    // issue #363: conflict stages cannot be recorded in a snapshot,
    // so restore must refuse instead of clearing them.
    let (_home, _repo, core, id) = workspace()?;
    let task = core.task(&id)?;
    let git_task = |args: &[&str]| git(&task.path, args);
    let tracked = task.path.join("tracked.txt");
    fs::write(&tracked, "checkpoint\n")?;
    core.checkpoint(&id, false)?;
    fs::write(&tracked, "worktree version\n")?;

    let head_blob = git_task(&["rev-parse", "HEAD:tracked.txt"])?;
    let index_info = format!(
        "100644 {head_blob} 1\ttracked.txt\n100644 {head_blob} 2\ttracked.txt\n100644 {head_blob} 3\ttracked.txt\n"
    );
    let mut child = std::process::Command::new("git")
        .args(["update-index", "--index-info"])
        .current_dir(&task.path)
        .stdin(std::process::Stdio::piped())
        .spawn()?;
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(index_info.as_bytes())?;
    assert!(child.wait()?.success());
    assert!(!git_task(&["ls-files", "-u"])?.is_empty());

    let before = core.events(&id, 0)?.len();
    let error = core.checkpoint(&id, true).unwrap_err();
    assert!(error.to_string().contains("未合并"), "{error}");
    assert_eq!(fs::read_to_string(&tracked)?, "worktree version\n");
    assert!(
        !git_task(&["ls-files", "-u"])?.is_empty(),
        "conflict stages must survive the rejected restore"
    );
    assert_eq!(
        core.events(&id, 0)?.len(),
        before,
        "rejection must not move the latest checkpoint"
    );
    Ok(())
}

#[test]
fn checkpoint_with_staged_gitlink_and_protected_file_succeeds() -> Result<()> {
    // PR #483 review: a staged gitlink (submodule) differing from
    // HEAD and the worktree snapshot entered the protected-copy
    // check, where cat-file on an oid that lives only in the
    // submodule repository failed and refused the whole checkpoint
    // whenever a protected source existed.
    let (_home, _repo, core, id) = workspace()?;
    let task = core.task(&id)?;
    let git_task = |args: &[&str]| git(&task.path, args);
    fs::write(task.path.join(".env"), "TOKEN=secret\n")?;
    fs::write(task.path.join("tracked.txt"), "staged version\n")?;
    git_task(&["add", "tracked.txt"])?;
    fs::write(task.path.join("tracked.txt"), "worktree version\n")?;
    let gitlink = "1".repeat(40);
    git_task(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{gitlink},submod"),
    ])?;

    let reference = core.checkpoint(&id, false)?;
    assert_eq!(
        git_task(&["show", &format!("{reference}^2:tracked.txt")])?,
        "staged version"
    );
    let staged = git_task(&["ls-tree", &format!("{reference}^2"), "submod"])?;
    assert!(
        staged.starts_with(&format!("160000 commit {gitlink}")),
        "{staged}"
    );
    Ok(())
}
