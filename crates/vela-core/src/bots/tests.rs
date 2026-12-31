use super::*;
use anyhow::Result;
use std::fs;

fn plain_dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
fn bot_names_are_globally_unique_and_ids_safe() -> Result<()> {
    let home = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let first = core.bot_create("  Matcha ", "编排", Some("claude"), "ask")?;
    assert_eq!(first.name, "Matcha");
    assert_eq!(first.role, "编排");
    assert_eq!(first.model.as_deref(), Some("claude"));
    assert!(first.enabled);
    let rev = core.revision();
    assert!(core.bot_create("Matcha", "重复", None, "discuss").is_err());
    assert_eq!(core.bots()?.len(), 1);
    assert!(core
        .bot_update(&first.id, "Matcha", "", None, "discuss", true)
        .is_ok());
    assert!(core.bot_create(" ", "空名", None, "ask").is_err());
    assert!(core
        .bot_create("x".repeat(41).as_str(), "过长", None, "ask")
        .is_err());
    assert!(core.bot_create("Bad", "权限", None, "auto").is_err());
    assert!(core.bot_chat("../etc", "").is_err());
    assert!(core.bot_delete("..").is_err());
    assert!(core.revision() > rev);
    Ok(())
}

#[test]
fn disabled_bot_rejects_bot_chat_and_keeps_history() -> Result<()> {
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Katsu", "实现", None, "ask")?;
    let task = core.bot_chat(&bot.id, &repo)?;
    assert_eq!(core.task(&task)?.state, "WORKING");
    assert!(!core.task(&task)?.managed);
    let event = core
        .events(&task, 0)?
        .into_iter()
        .find(|event| event.kind == "bot.session")
        .expect("缺少 bot.session 事件");
    assert_eq!(event.data["botId"], bot.id);
    assert_eq!(event.data["taskId"], task);
    assert_eq!(event.data["repoId"], repo);
    let updated = core.bot_update(&bot.id, &bot.name, &bot.role, None, "ask", false)?;
    assert!(!updated.enabled);
    assert!(core.bot_chat(&bot.id, &repo).is_err());
    assert!(core.task(&task).is_ok());
    Ok(())
}

#[test]
fn same_bot_and_repo_reuses_unarchived_chat_task() -> Result<()> {
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Daifuku", "复核", None, "discuss")?;
    let first = core.bot_chat(&bot.id, &repo)?;
    let second = core.bot_chat(&bot.id, &repo)?;
    assert_eq!(first, second);
    assert_eq!(core.bot_tasks()?.len(), 1);
    assert_eq!(
        core.events(&first, 0)?
            .into_iter()
            .filter(|event| event.kind == "bot.session")
            .count(),
        1
    );
    // 独立会话目录同样复用，且 managed=false。
    let other = core.bot_create("Gyoza", "验证", None, "ask")?;
    let session = core.session_workspace("notes")?;
    let a = core.bot_chat(&other.id, &session)?;
    assert_eq!(a, core.bot_chat(&other.id, &session)?);
    assert!(!core.task(&a)?.managed);
    Ok(())
}

#[test]
fn deleting_bot_keeps_historical_tasks_and_memory() -> Result<()> {
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Matcha", "编排", None, "ask")?;
    let task = core.bot_chat(&bot.id, &repo)?;
    core.bot_save_memory(&bot.id, &repo, "", "稳定事实：用 pnpm")?;
    core.bot_delete(&bot.id)?;
    assert!(core.bots()?.is_empty());
    assert!(core.bot_tasks()?.is_empty());
    assert!(core.task(&task).is_ok());
    let path = home
        .path()
        .join(format!("bots/{}/projects/{repo}/memory/INDEX.md", bot.id));
    assert_eq!(fs::read_to_string(path)?, "稳定事实：用 pnpm");
    Ok(())
}

#[test]
fn bot_memory_is_scoped_and_capped_at_16_kib() -> Result<()> {
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Matcha", "编排", None, "ask")?;
    let other = core.bot_create("Katsu", "实现", None, "ask")?;
    let task = core.bot_chat(&bot.id, &repo)?;

    let expected = format!("bots/{}/projects/{repo}/memory/INDEX.md", bot.id);
    assert_eq!(core.bot_memory_status(&bot.id, &repo)?.location, expected);
    assert_eq!(core.bot_memory_status(&other.id, &repo)?.bytes, 0);
    assert_eq!(core.bot_memory(&bot.id, &repo)?, "");

    // 个人共享记忆不会注入 Bot 任务。
    fs::create_dir_all(home.path().join("memory"))?;
    fs::write(home.path().join("memory/INDEX.md"), "共享机密关键字")?;
    core.set_memory(&task, true)?;
    assert_eq!(core.memory_context(&task, "t1", "共享机密")?, "");
    assert_eq!(core.memory_context(&task, "t1", "稳定事实")?, "");

    core.bot_save_memory(&bot.id, &repo, "", "稳定事实：用 pnpm")?;
    assert!(core
        .memory_context(&task, "t2", "稳定事实")?
        .contains(&expected));
    assert!(core.bot_memory(&other.id, &repo)?.is_empty());
    assert!(core
        .bot_save_memory(&bot.id, &repo, "过期", "覆盖")
        .is_err());

    let oversized = "a".repeat(16 * 1024 + 1);
    assert!(core
        .bot_save_memory(&bot.id, &repo, "稳定事实：用 pnpm", &oversized)
        .is_err());
    assert_eq!(core.bot_memory(&bot.id, &repo)?, "稳定事实：用 pnpm");
    assert!(core.bot_delete("../escape").is_err());
    Ok(())
}

#[test]
fn global_deny_overrides_bot_permission_mode() -> Result<()> {
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Daifuku", "复核", None, "ask")?;
    let task = core.bot_chat(&bot.id, &repo)?;
    let rule = core.set_policy("bot:prompt:*", "Deny", "禁止 Bot 对话")?;
    let error = core.prompt(&task, "请执行").unwrap_err().to_string();
    assert!(error.contains("Deny"));
    assert!(error.contains(&rule));
    assert!(error.contains("禁止 Bot 对话"));
    let grants: i64 = core
        .db()?
        .query_row("SELECT count(*) FROM session_grants", [], |row| row.get(0))?;
    assert_eq!(grants, 0);
    assert!(core
        .events(&task, 0)?
        .into_iter()
        .all(|event| event.kind != "message.delta"));
    core.remove_policy(&rule)?;
    Ok(())
}
