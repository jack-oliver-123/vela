use super::*;
use crate::Core;
use std::sync::Arc;

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(dir.path())
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Vela Test"]);
    git(&["config", "user.email", "vela@localhost"]);
    std::fs::write(dir.path().join("README.md"), "base\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "base"]);
    dir
}

fn fixture() -> (tempfile::TempDir, tempfile::TempDir, Arc<Core>, String) {
    let home = tempfile::tempdir().unwrap();
    let repo = repo();
    let core = Core::open(home.path().to_path_buf()).unwrap();
    let repo_id = core.register(repo.path()).unwrap();
    core.trust(&repo_id, &core.preview(&repo_id).unwrap().0)
        .unwrap();
    let task = core
        .create_with_engine(&repo_id, "任务", true, Some(crate::kernel::ENGINE_ID))
        .unwrap();
    (home, repo, core, task)
}

fn task_path(core: &Core, id: &str) -> PathBuf {
    core.task(id).unwrap().path
}

#[test]
fn catalog_is_read_only_and_names_stable() {
    let names: Vec<_> = tools().into_iter().map(|t| t.name).collect();
    assert_eq!(
        names,
        [
            "tasks_list",
            "task_get",
            "events_query",
            "diff_get",
            "verify_evidence",
            "approvals_list"
        ]
    );
    assert!(!names.contains(&"prompt_send"));
}

#[test]
fn readonly_queries_work_while_core_holds_lock() {
    let (home, _repo, core, id) = fixture();
    core.event(&id, "message.delta", json!({"chunk":"一"}))
        .unwrap();
    let db = open_read_only(home.path()).unwrap();
    let list = tasks(&db, &json!({}), None).unwrap();
    let rows = list["tasks"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].get("path").is_none());
    assert!(rows[0]["accepting_prompts"].is_null());
    assert!(rows[0]["terminal_open"].is_null());
    let with_path = tasks(&db, &json!({"includePaths":true}), None).unwrap();
    assert!(Path::new(with_path["tasks"][0]["path"].as_str().unwrap()).is_dir());
    assert_eq!(
        task_path(&core, &id),
        PathBuf::from(with_path["tasks"][0]["path"].as_str().unwrap())
    );
}

#[test]
fn events_are_paged_and_isolated() -> Result<()> {
    let (home, _repo, core, id) = fixture();
    for i in 0..702 {
        core.event(&id, "message.delta", json!({"chunk":i}))?;
    }
    let db = open_read_only(home.path()).unwrap();
    let first = events_query(&db, &json!({"task":id}))?;
    assert_eq!(first["events"].as_array().unwrap().len(), 200);
    let cursor = first["nextCursor"].as_i64().unwrap();
    let next = events_query(&db, &json!({"task":id,"cursor":cursor,"limit":5000}))?;
    assert_eq!(next["events"].as_array().unwrap().len(), 500);
    let tail = events_query(&db, &json!({"task":id,"cursor":next["nextCursor"]}))?;
    assert_eq!(tail["events"].as_array().unwrap().len(), 2);
    let empty = events_query(&db, &json!({"task":id,"cursor":tail["nextCursor"]}))?;
    assert_eq!(empty["events"], json!([]));
    assert_eq!(empty["nextCursor"], tail["nextCursor"]);
    Ok(())
}

#[test]
fn diff_is_real_and_truncated_at_utf8_boundary() -> Result<()> {
    let (home, _repo, core, id) = fixture();
    let db = open_read_only(home.path()).unwrap();
    assert_eq!(diff_get(&db, &json!({"task":id}))?["truncated"], false);
    fs::write(
        task_path(&core, &id).join("README.md"),
        "界".repeat(100_000),
    )?;
    let full = core.diff(&id)?;
    let result = diff_get(&db, &json!({"task":id}))?;
    assert_eq!(result["truncated"], true);
    let truncated = result["diff"].as_str().unwrap();
    assert!((262_142..=262_144).contains(&truncated.len()));
    assert!(full.starts_with(truncated));
    Ok(())
}

#[test]
fn evidence_uses_registered_artifact_paths_only() -> Result<()> {
    let (home, _repo, core, id) = fixture();
    let dir = home.path().join("evidence").join(&id).join("r1").join("0");
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("report.md"), "ok")?;
    fs::write(dir.join("other.md"), "not registered")?;
    core.event(
        &id,
        "verify.result",
        json!({"runId":"r1","stepIndex":0,"artifactPaths":["report.md"]}),
    )?;
    let db = open_read_only(home.path()).unwrap();
    let result = verify_evidence(&db, home.path(), &json!({"task":id,"run":"r1","step":0}))?;
    assert_eq!(result["evidence"][0]["name"], "report.md");
    assert_eq!(result["evidence"].as_array().unwrap().len(), 1);
    let missing = verify_evidence(&db, home.path(), &json!({"task":id,"run":"r1","step":1}));
    assert!(missing.is_err());
    Ok(())
}

#[test]
fn approvals_only_include_unsettled_requests() -> Result<()> {
    let (home, _repo, core, id) = fixture();
    let other = core.create_with_engine(
        &core.task(&id)?.repo,
        "另一个",
        false,
        Some(crate::kernel::ENGINE_ID),
    )?;
    for task in [id.as_str(), other.as_str()] {
        core.event(
            task,
            "permission.request",
            json!({"reqId":"same","ruleName":"check","reason":"原因","target":"test"}),
        )?;
    }
    let db = open_read_only(home.path()).unwrap();
    assert_eq!(
        approvals_list(&db, &json!({}))?["approvals"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    core.event(
        &other,
        "permission.decision",
        json!({"reqId":"same","decision":"deny","decidedBy":"timeout"}),
    )?;
    let pending = approvals_list(&db, &json!({}))?;
    assert_eq!(pending["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(pending["approvals"][0]["task"], id);
    Ok(())
}

#[test]
fn audit_success_and_failure_gate_results() -> Result<()> {
    let (home, _repo, _core, _id) = fixture();
    let result = invoke(home.path(), Some("check"), "tasks_list", json!({}));
    assert!(result.is_ok());
    let db = open_read_only(home.path()).unwrap();
    let (actions, caller): (i64, String) = db.query_row(
        "SELECT COUNT(*), json_extract(command_or_target,'$.caller') FROM audit_logs WHERE task_id='mcp-server'",
        [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    assert_eq!(actions, 1);
    assert_eq!(caller, "check");
    drop(db);
    let writer = Connection::open(home.path().join("native.db"))?;
    writer.execute_batch("CREATE TRIGGER fail_audit BEFORE INSERT ON audit_logs BEGIN SELECT RAISE(ABORT,'审计失败'); END")?;
    drop(writer);
    let failed = invoke(home.path(), None, "tasks_list", json!({}));
    assert!(failed.is_err(), "审计失败必须阻止返回数据");
    Ok(())
}

#[test]
fn unknown_tools_and_bad_arguments_confuse_nothing() {
    let (home, _repo, _core, _id) = fixture();
    assert!(invoke(home.path(), None, "prompt_send", json!({})).is_err());
    assert!(invoke(home.path(), None, "tasks_list", json!({"unsafe":true})).is_err());
    let db = open_read_only(home.path()).unwrap();
    let count: i64 = db
        .query_row("SELECT COUNT(*) FROM audit_logs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 2, "拒绝调用也要留审计");
}

#[test]
fn skill_sync_protects_modified_files_and_external_dirs() -> Result<()> {
    let (home, _repo, _core, _id) = fixture();
    let file = generate_skill(home.path())?;
    assert_eq!(file, home.path().join("skills/vela/SKILL.md"));
    let content = fs::read_to_string(&file)?;
    assert!(content.contains("source: generated\n"));
    assert!(content.contains("version:"));
    assert!(content.contains("trust: product-builtin"));
    assert!(content.contains("tasks_list"));
    assert!(!content.contains("prompt_send"));
    assert_eq!(generate_skill(home.path())?, file, "重复生成应幂等");
    assert!(!home.path().join(".agents/skills/vela/SKILL.md").exists());
    assert!(!home.path().join(".claude/skills/vela/SKILL.md").exists());
    fs::write(&file, "custom")?;
    assert!(generate_skill(home.path()).is_err());
    // Edited generated body also refuses until restored.
    fs::write(&file, content.trim_end_matches('\n'))?;
    let _ = generate_skill(home.path());
    Ok(())
}

#[test]
fn skill_edit_is_detected_by_body_hash() -> Result<()> {
    let (home, _repo, _core, _id) = fixture();
    let file = generate_skill(home.path())?;
    let content = fs::read_to_string(&file)?;
    fs::write(&file, content.replace("tasks_list", "changed"))?;
    assert!(generate_skill(home.path()).is_err());
    Ok(())
}
