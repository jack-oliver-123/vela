#![cfg(target_os = "linux")]

use anyhow::Result;
use std::{fs, sync::Once};
use vela_core::workspace::git;

fn fixture_env() {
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
}

#[test]
fn local_filter_ssh_and_credential_config_never_execute() -> Result<()> {
    fixture_env();
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    git(root, &["init", "-b", "main"])?;
    git(root, &["config", "user.name", "Vela"])?;
    git(root, &["config", "user.email", "vela@localhost"])?;
    fs::write(root.join("a.txt"), "base\n")?;
    git(root, &["add", "."])?;
    git(root, &["commit", "-m", "base"])?;

    let marker = root.join("config-command-must-not-run");
    let command = format!("touch {}", marker.display());
    for key in [
        "filter.evil.clean",
        "filter.evil.smudge",
        "core.sshCommand",
        "credential.helper",
        "merge.evil.driver",
    ] {
        git(root, &["config", key, &command])?;
    }
    fs::write(root.join(".gitattributes"), "* filter=evil merge=evil\n")?;
    fs::write(root.join("a.txt"), "changed\n")?;
    git(root, &["status", "--porcelain"])?;
    git(root, &["add", "-A"])?;
    git(root, &["rev-parse", "HEAD"])?;
    assert!(!marker.exists(), "repository config command executed");

    // A local include cannot be neutralized with -c, so Git is refused
    // until it is removed; `config` itself stays usable to remove it.
    let included = root.join("included.gitconfig");
    fs::write(&included, "[filter \"evil\"]\n\tclean = touch x\n")?;
    git(
        root,
        &["config", "include.path", &included.display().to_string()],
    )?;
    let error = git(root, &["rev-parse", "HEAD"]).unwrap_err().to_string();
    assert!(error.contains("include"), "{error}");
    git(root, &["config", "--unset", "include.path"])?;
    git(root, &["rev-parse", "HEAD"])?;
    assert!(!marker.exists(), "repository config command executed");
    Ok(())
}

#[test]
fn bare_worktree_config_key_still_neutralizes_worktree_scope() -> Result<()> {
    fixture_env();
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    git(root, &["init", "-b", "main"])?;
    git(root, &["config", "user.name", "Vela"])?;
    git(root, &["config", "user.email", "vela@localhost"])?;
    fs::write(root.join("a.txt"), "base\n")?;
    git(root, &["add", "."])?;
    git(root, &["commit", "-m", "base"])?;

    // Bare `worktreeConfig` (no `= value`) means true to Git, so
    // `.git/config.worktree` is read; its filter must still be neutralized.
    let marker = root.join("worktree-config-command-must-not-run");
    let command = format!("touch {}", marker.display());
    let mut config = fs::read_to_string(root.join(".git").join("config"))?;
    config.push_str("[extensions]\n\tworktreeConfig\n");
    fs::write(root.join(".git").join("config"), config)?;
    fs::write(
        root.join(".git").join("config.worktree"),
        format!("[filter \"evil\"]\n\tclean = {command}\n\tsmudge = {command}\n"),
    )?;
    fs::write(root.join(".gitattributes"), "* filter=evil\n")?;
    fs::write(root.join("a.txt"), "changed\n")?;
    git(root, &["status", "--porcelain"])?;
    git(root, &["add", "-A"])?;
    assert!(!marker.exists(), "worktree config command executed");
    Ok(())
}
