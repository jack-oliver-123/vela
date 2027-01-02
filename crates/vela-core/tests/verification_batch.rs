use anyhow::Result;
use serde_json::json;
use std::{fs, sync::Arc};
use vela_core::{scheduler_model::Status, task_graph::TaskGraphNode, workspace::git, Core};

fn graph(ids: &[String]) -> Vec<TaskGraphNode> {
    serde_json::from_value(json!([
        {"id":ids[0],"title":"first","role":"","dependsOn":[]},
        {"id":ids[1],"title":"second","role":"","dependsOn":[ids[0]]},
        {"id":ids[2],"title":"separate","role":"","dependsOn":[]}
    ]))
    .unwrap()
}

fn count(core: &Arc<Core>, id: &str) -> usize {
    core.events(id, 0)
        .unwrap()
        .iter()
        .filter(|e| e.kind == "batch.verification" && e.data["status"] == "reserved")
        .count()
}

#[test]
fn fast_verification_isolates_failure_retries_and_restart() -> Result<()> {
    #[cfg(target_os = "linux")]
    std::env::set_var("VELA_NATIVE_HELPER", env!("CARGO_BIN_EXE_vela-wsl"));
    #[cfg(windows)]
    std::env::set_var(
        "VELA_NATIVE_HELPER",
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            })
            .join("vela-native.exe"),
    );
    let home = tempfile::tempdir()?;
    let repo = tempfile::tempdir()?;
    let root = repo.path();
    git(root, &["init", "-b", "main"])?;
    git(root, &["config", "user.name", "Vela"])?;
    git(root, &["config", "user.email", "vela@localhost"])?;
    let command = if cfg!(windows) {
        "if exist fail.txt (exit /b 1) else (echo success)"
    } else {
        "test ! -f fail.txt"
    };
    fs::write(
        root.join(".vela.yaml"),
        format!("version: 1\nverify:\n  fast:\n    - name: smoke\n      run: '{command}'\n"),
    )?;
    git(root, &["add", "."])?;
    git(root, &["commit", "-m", "base"])?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(root)?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let ids = (0..3)
        .map(|i| core.create(&repo_id, &format!("work {i}"), true))
        .collect::<Result<Vec<_>>>()?;
    let marker = core.task(&ids[0])?.path.join("fail.txt");
    fs::write(&marker, "fail")?;
    assert!(core.run_verification_batch(graph(&ids), 4).is_err());
    let mut cycle = ids.clone();
    cycle[1] = cycle[0].clone();
    assert!(core.run_verification_batch(graph(&cycle), 2).is_err());
    assert_eq!(count(&core, &ids[0]), 0);
    let first = core.run_verification_batch(graph(&ids), 2)?;
    assert_eq!(first.steps[0].1, Status::Failed);
    assert_eq!(first.steps[1].1, Status::Blocked);
    assert_eq!(first.steps[2].1, Status::Succeeded);
    assert_eq!(count(&core, &ids[1]), 0);
    assert!(core
        .retry_verification_batch(&first.run_id, first.revision, ids[2].clone())
        .is_err());
    fs::remove_file(marker)?;
    let done = core.retry_verification_batch(&first.run_id, first.revision, ids[0].clone())?;
    assert!(done
        .steps
        .iter()
        .all(|(_, status)| *status == Status::Succeeded));
    assert_eq!(
        ids.iter().map(|id| count(&core, id)).collect::<Vec<_>>(),
        [2, 1, 1]
    );
    assert!(core
        .retry_verification_batch(&first.run_id, first.revision, ids[0].clone())
        .is_err());
    // Simulate a crash after reserving a node but before recording a
    // result, with the independent node's failure already confirmed.
    let mut interrupted_plan = vela_core::scheduler_model::Scheduler::new(graph(&ids), 2)?;
    use vela_core::scheduler_model::{Change, Lease, Outcome, SchedulerEvent};
    let confirmed = Lease {
        node: ids[2].clone(),
        attempt: 1,
        token: "confirmed".into(),
    };
    interrupted_plan.apply(SchedulerEvent {
        seq: 1,
        change: Change::Reserve {
            lease: confirmed.clone(),
        },
    })?;
    interrupted_plan.apply(SchedulerEvent {
        seq: 2,
        change: Change::Finish {
            lease: confirmed,
            outcome: Outcome::Failed,
        },
    })?;
    interrupted_plan.apply(SchedulerEvent {
        seq: 3,
        change: Change::Reserve {
            lease: Lease {
                node: ids[0].clone(),
                attempt: 1,
                token: "interrupted".into(),
            },
        },
    })?;
    drop(core);
    let db = rusqlite::Connection::open(home.path().join("native.db"))?;
    db.execute(
        "UPDATE verification_batch SET phase='running',journal=?1",
        [interrupted_plan.checkpoint()?],
    )?;
    drop(db);
    let core = Core::open(home.path().into())?;
    let interrupted = core.verification_batch()?.unwrap();
    assert_eq!(interrupted.phase, "interrupted");
    assert_eq!(interrupted.steps[0].1, Status::Unreconciled);
    assert_eq!(interrupted.steps[1].1, Status::Blocked);
    assert_eq!(interrupted.steps[2].1, Status::Failed);
    // The unreconciled step itself cannot retry, but the confirmed failure
    // can, without re-running the unknown step or its dependent.
    assert!(core
        .retry_verification_batch(&interrupted.run_id, interrupted.revision, ids[0].clone())
        .is_err());
    for id in &ids {
        assert_eq!(count(&core, id), if id == &ids[0] { 2 } else { 1 });
    }
    let retried =
        core.retry_verification_batch(&interrupted.run_id, interrupted.revision, ids[2].clone())?;
    assert_eq!(retried.phase, "settled");
    assert_eq!(retried.steps[0].1, Status::Unreconciled);
    assert_eq!(retried.steps[1].1, Status::Blocked);
    assert_eq!(retried.steps[2].1, Status::Succeeded);
    assert_eq!(
        ids.iter().map(|id| count(&core, id)).collect::<Vec<_>>(),
        [2, 1, 2]
    );

    // Same crash at parallel=1: the unreconciled step holds the only
    // admission slot, so retrying the confirmed failure must fail loudly
    // instead of consuming it into a ready step that can never dispatch,
    // and must leave the persisted failure and revision untouched.
    let mut starved_plan = vela_core::scheduler_model::Scheduler::new(graph(&ids), 1)?;
    starved_plan.apply(SchedulerEvent {
        seq: 1,
        change: Change::Reserve {
            lease: Lease {
                node: ids[2].clone(),
                attempt: 1,
                token: "starved-failed".into(),
            },
        },
    })?;
    starved_plan.apply(SchedulerEvent {
        seq: 2,
        change: Change::Finish {
            lease: Lease {
                node: ids[2].clone(),
                attempt: 1,
                token: "starved-failed".into(),
            },
            outcome: Outcome::Failed,
        },
    })?;
    starved_plan.apply(SchedulerEvent {
        seq: 3,
        change: Change::Reserve {
            lease: Lease {
                node: ids[0].clone(),
                attempt: 1,
                token: "starved-running".into(),
            },
        },
    })?;
    drop(core);
    let db = rusqlite::Connection::open(home.path().join("native.db"))?;
    db.execute(
        "UPDATE verification_batch SET phase='running',journal=?1",
        [starved_plan.checkpoint()?],
    )?;
    drop(db);
    let core = Core::open(home.path().into())?;
    let starved = core.verification_batch()?.unwrap();
    assert_eq!(starved.phase, "interrupted");
    assert_eq!(starved.steps[2].1, Status::Failed);
    let error = core
        .retry_verification_batch(&starved.run_id, starved.revision, ids[2].clone())
        .unwrap_err();
    assert!(error.to_string().contains("占满"), "{error}");
    let unchanged = core.verification_batch()?.unwrap();
    assert_eq!(unchanged.phase, "interrupted");
    assert_eq!(unchanged.revision, starved.revision);
    assert_eq!(unchanged.steps[0].1, Status::Unreconciled);
    assert_eq!(unchanged.steps[2].1, Status::Failed);
    assert_eq!(
        ids.iter().map(|id| count(&core, id)).collect::<Vec<_>>(),
        [2, 1, 2]
    );

    // Same stale record without a restart: the executor returned but
    // its settle write failed, leaving phase='running' in this process.
    // The presented interrupted state must be retryable as shown, not
    // refused as still running (issue #507).
    let db = rusqlite::Connection::open(home.path().join("native.db"))?;
    db.execute(
        "UPDATE verification_batch SET phase='running',journal=?1",
        [interrupted_plan.checkpoint()?],
    )?;
    drop(db);
    let stale = core.verification_batch()?.unwrap();
    assert_eq!(stale.phase, "interrupted");
    assert_eq!(stale.steps[0].1, Status::Unreconciled);
    assert_eq!(stale.steps[2].1, Status::Failed);
    let retried = core.retry_verification_batch(&stale.run_id, stale.revision, ids[2].clone())?;
    assert_eq!(retried.phase, "settled");
    assert_eq!(retried.steps[0].1, Status::Unreconciled);
    assert_eq!(retried.steps[1].1, Status::Blocked);
    assert_eq!(retried.steps[2].1, Status::Succeeded);
    assert_eq!(
        ids.iter().map(|id| count(&core, id)).collect::<Vec<_>>(),
        [2, 1, 3]
    );

    // Simultaneous pending hooks consume slots and require distinct decisions.
    fs::create_dir_all(root.join(".vela/hooks"))?;
    fs::write(root.join(".vela/hooks/PreTaskExec"), "echo approved")?;
    assert!(core.run_verification_batch(graph(&ids), 2).is_err());
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let plan = graph(&ids);
    let runner = core.clone();
    let batch = std::thread::spawn(move || runner.run_verification_batch(plan, 2));
    let pending = |key: &str| -> Result<String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if let Some(event) = core
                .events(key, 0)?
                .iter()
                .find(|event| event.kind == "permission.request")
            {
                return Ok(event.data["reqId"].as_str().unwrap().to_owned());
            }
            anyhow::ensure!(
                std::time::Instant::now() < deadline,
                "hook approval timed out"
            );
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    };
    let left = pending(&ids[0])?;
    let other = pending(&ids[2])?;
    assert_ne!(left, other);
    // Hook command text must not land in persisted events (the model can
    // read them back via vela_events); only its hash is in the target and
    // the raw command is exposed via the in-memory approval preview
    // (issue #251).
    let request = core
        .events(&ids[0], 0)?
        .into_iter()
        .find(|event| event.kind == "permission.request")
        .unwrap();
    let target = request.data["target"].as_str().unwrap();
    assert!(
        target.starts_with("hook:PreTaskExec:sha256:"),
        "unexpected hook target: {target}"
    );
    assert!(request.data["detail"].get("preview").is_none());
    assert_eq!(
        core.pending_approval(&ids[0])?.unwrap().detail.unwrap()["preview"],
        "echo approved"
    );
    assert!(core.run_verification_batch(graph(&ids), 2).is_err());
    assert_eq!(core.verification_batch()?.unwrap().phase, "running");
    core.decide(&other, "allow_session")?;
    core.decide(&left, "deny")?;
    let result = batch.join().unwrap()?;
    assert_eq!(result.steps[0].1, Status::Failed);
    assert_eq!(result.steps[1].1, Status::Blocked);
    assert_eq!(result.steps[2].1, Status::Succeeded);
    assert_eq!(count(&core, &ids[1]), 1);
    // Neither the permission request nor the session grant event may carry
    // the hook command text.
    for id in [&ids[0], &ids[2]] {
        for event in core.events(id, 0)? {
            assert!(
                !event.data.to_string().contains("echo approved"),
                "hook command leaked into {} event: {}",
                event.kind,
                event.data
            );
        }
    }
    for id in &ids {
        core.archive(id)?;
    }
    Ok(())
}

#[test]
fn retry_ignores_archived_succeeded_node() -> Result<()> {
    #[cfg(target_os = "linux")]
    std::env::set_var("VELA_NATIVE_HELPER", env!("CARGO_BIN_EXE_vela-wsl"));
    #[cfg(windows)]
    std::env::set_var(
        "VELA_NATIVE_HELPER",
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            })
            .join("vela-native.exe"),
    );
    let home = tempfile::tempdir()?;
    let repo = tempfile::tempdir()?;
    let root = repo.path();
    git(root, &["init", "-b", "main"])?;
    git(root, &["config", "user.name", "Vela"])?;
    git(root, &["config", "user.email", "vela@localhost"])?;
    let command = if cfg!(windows) {
        "if exist fail.txt (exit /b 1) else (echo success)"
    } else {
        "test ! -f fail.txt"
    };
    fs::write(
        root.join(".vela.yaml"),
        format!("version: 1\nverify:\n  fast:\n    - name: smoke\n      run: '{command}'\n"),
    )?;
    git(root, &["add", "."])?;
    git(root, &["commit", "-m", "base"])?;
    let core = Core::open(home.path().into())?;
    let repo_id = core.register(root)?;
    core.trust(&repo_id, &core.preview(&repo_id)?.0)?;
    let ids = (0..2)
        .map(|i| core.create(&repo_id, &format!("work {i}"), true))
        .collect::<Result<Vec<_>>>()?;
    let plan: Vec<TaskGraphNode> = serde_json::from_value(json!([
        {"id":ids[0],"title":"first","role":"","dependsOn":[]},
        {"id":ids[1],"title":"separate","role":"","dependsOn":[]}
    ]))
    .unwrap();
    let marker = core.task(&ids[0])?.path.join("fail.txt");
    fs::write(&marker, "fail")?;
    let first = core.run_verification_batch(plan, 2)?;
    assert_eq!(first.steps[0].1, Status::Failed);
    assert_eq!(first.steps[1].1, Status::Succeeded);
    // Archiving the already-succeeded task must not block retrying the
    // failed one: the succeeded node never re-runs.
    core.archive(&ids[1])?;
    fs::remove_file(marker)?;
    let done = core.retry_verification_batch(&first.run_id, first.revision, ids[0].clone())?;
    assert!(done
        .steps
        .iter()
        .all(|(_, status)| *status == Status::Succeeded));
    assert_eq!(
        ids.iter().map(|id| count(&core, id)).collect::<Vec<_>>(),
        [2, 1]
    );
    Ok(())
}
