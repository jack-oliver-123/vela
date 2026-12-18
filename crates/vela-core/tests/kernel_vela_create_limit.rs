#![cfg(target_os = "linux")]

//! Turn-level proof that `vela_create` is not capped by the bounded
//! per-turn tool-call limit (8): the model fixture emits ten
//! `vela_create` calls inside a single turn and all ten must succeed
//! with paired, observable tool events. No cap of any kind is added
//! (user decision); this guards the registry exemption end to end.
//! The Windows kernel test suite covers the same fixture turn through
//! the desktop executable; here the `vela-wsl` binary serves the same
//! `--model-fixture` protocol.

use anyhow::{ensure, Result};
use std::{
    collections::HashSet,
    fs,
    thread,
    time::{Duration, Instant},
};
use vela_core::{
    kernel::{ENGINE_ID, MODEL_ARGS_ENV, MODEL_COMMAND_ENV},
    workspace::git,
    Core,
};

#[test]
fn ten_vela_create_calls_in_one_turn_all_succeed() -> Result<()> {
    if std::env::var_os("VELA_NATIVE_HELPER").is_none() {
        std::env::set_var("VELA_NATIVE_HELPER", env!("CARGO_BIN_EXE_vela-wsl"));
    }
    std::env::set_var(MODEL_COMMAND_ENV, env!("CARGO_BIN_EXE_vela-wsl"));
    std::env::set_var(MODEL_ARGS_ENV, r#"["--model-fixture","中文 参数"]"#);

    let home = tempfile::tempdir()?;
    let repo = tempfile::tempdir()?;
    let root = repo.path();
    git(root, &["init", "-b", "main"])?;
    git(root, &["config", "user.name", "Vela"])?;
    git(root, &["config", "user.email", "vela@localhost"])?;
    fs::write(root.join("README.md"), "base\n")?;
    git(root, &["add", "."])?;
    git(root, &["commit", "-m", "base"])?;

    let core = Core::open(home.path().into())?;
    let repo_id = core.register(root)?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let task = core.create_with_engine(&repo_id, "对话", false, Some(ENGINE_ID))?;

    core.prompt(&task, "批量创建十个")?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let current = core.task(&task)?;
        if current.state == "READY_FOR_REVIEW" {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "任务未完成：{}",
            current.state
        );
        thread::sleep(Duration::from_millis(20));
    }

    let created: Vec<_> = core
        .tasks()?
        .into_iter()
        .filter(|entry| entry.title.starts_with("批量任务 "))
        .collect();
    assert_eq!(created.len(), 10, "十次 vela_create 应全部成功");
    assert!(created.iter().all(|entry| entry.managed));
    let titles: HashSet<&str> = created.iter().map(|entry| entry.title.as_str()).collect();
    assert_eq!(titles.len(), 10);

    let events = core.events(&task, 0)?;
    let calls: HashSet<&str> = events
        .iter()
        .filter(|event| event.kind == "tool.call" && event.data["name"] == "vela_create")
        .filter_map(|event| event.data["callId"].as_str())
        .collect();
    let results: HashSet<&str> = events
        .iter()
        .filter(|event| event.kind == "tool.result" && event.data["status"] == "completed")
        .filter_map(|event| event.data["callId"].as_str())
        .collect();
    assert_eq!(calls.len(), 10, "应有十条 vela_create tool.call 事件");
    assert_eq!(calls, results, "每次 create 都应有配对的 completed 结果");
    Ok(())
}
