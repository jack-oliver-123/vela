#![cfg(target_os = "linux")]

use anyhow::Result;
use std::fs;
use vela_core::{workspace::git, Core};

#[test]
fn sleeping_worktree_survives_reopen_and_wake_rechecks_ownership_and_trust() -> Result<()> {
    // Normal Linux runs use the real helper. A constrained test harness can
    // inject a Git-only helper; this test does not validate process supervision.
    if std::env::var_os("VELA_NATIVE_HELPER").is_none() {
        std::env::set_var("VELA_NATIVE_HELPER", env!("CARGO_BIN_EXE_vela-wsl"));
    }
    let home = tempfile::tempdir()?;
    let repo = tempfile::tempdir()?;
    let root = repo.path();
    let config = "version: 1\nisolation:\n  ports:\n    WEB_PORT: { base: 18512 }\n";
    git(root, &["init", "-b", "main"])?;
    git(root, &["config", "user.name", "Vela"])?;
    git(root, &["config", "user.email", "vela@localhost"])?;
    fs::write(root.join(".vela.yaml"), config)?;
    git(root, &["add", ".vela.yaml"])?;
    git(root, &["commit", "-m", "initial"])?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(root)?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let first = core.create_with_engine(&repo_id, "first", true, Some("vela-builtin"))?;
    let before = core.task(&first)?;
    fs::write(before.path.join("keep.txt"), "retained\n")?;
    core.sleep(&first)?;
    let sleep_cursor = core.events(&first, 0)?.last().unwrap().seq;
    drop(core);

    let core = Core::open(home.path().into())?;
    let sleeping = core.task(&first)?;
    assert_eq!(sleeping.state, "SLEEPING_DONE");
    assert_eq!(sleeping.path, before.path);
    assert!(sleeping.slot.is_none() && sleeping.ports.is_empty());
    assert_eq!(
        fs::read_to_string(sleeping.path.join("keep.txt"))?,
        "retained\n"
    );
    assert!(core.events(&first, sleep_cursor)?.is_empty());
    let other = core.create_with_engine(&repo_id, "other", true, Some("vela-builtin"))?;
    let other_before = core.task(&other)?;
    assert_eq!(
        other_before.slot, before.slot,
        "sleep must release its slot"
    );

    git(&sleeping.path, &["checkout", "--detach"])?;
    assert!(
        core.wake(&first).is_err(),
        "detached worktree must not wake"
    );
    assert!(core.task(&first)?.slot.is_none());
    git(&sleeping.path, &["checkout", &sleeping.branch])?;
    fs::write(root.join(".vela.yaml"), "version: 1\n")?;
    assert!(
        core.wake(&first).is_err(),
        "changed trust hash must not wake"
    );
    assert!(core.task(&first)?.slot.is_none());
    assert!(core.events(&first, sleep_cursor)?.is_empty());
    fs::write(root.join(".vela.yaml"), config)?;

    core.wake(&first)?;
    let woke = core.task(&first)?;
    assert_eq!(woke.state, "READY_FOR_REVIEW");
    assert_eq!(woke.path, before.path);
    assert!(woke.slot.is_some() && woke.slot != other_before.slot);
    assert!(woke.ports.contains_key("WEB_PORT"));
    assert!(woke
        .ports
        .values()
        .all(|port| !other_before.ports.values().any(|other| other == port)));
    assert_eq!(core.task(&other)?.slot, other_before.slot);
    assert_eq!(
        fs::read_to_string(woke.path.join("keep.txt"))?,
        "retained\n"
    );
    let later = core.events(&first, sleep_cursor)?;
    assert_eq!(
        later.len(),
        1,
        "wake only changes task state, it sends no prompt"
    );
    assert_eq!(later[0].kind, "task.state_changed");
    assert_eq!(later[0].data["nextState"], "READY_FOR_REVIEW");
    assert!(core.wake(&first).is_err(), "already awake");
    Ok(())
}
