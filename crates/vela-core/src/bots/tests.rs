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

use crate::{Active, FollowUpDelivery, Work};

struct AcceptingWork;

impl Work for AcceptingWork {
    fn accepts_follow_up(&self) -> bool {
        true
    }
    fn accepts_steer(&self) -> bool {
        true
    }
    fn follow_up(&mut self, _turn: &str, _text: &str) -> Result<FollowUpDelivery> {
        Ok(FollowUpDelivery::Confirmed)
    }
    fn steer(&mut self, _request: &str, _text: &str) -> Result<()> {
        Ok(())
    }
    fn cancel(&mut self) {}
    fn join(self) {}
}

fn insert_active(core: &Core, task: &str) {
    core.active().unwrap().insert(
        task.into(),
        Active {
            turn: "turn-1".into(),
            work: Some(Box::new(AcceptingWork)),
            ..Default::default()
        },
    );
}

fn remove_active(core: &Core, task: &str) {
    core.active().unwrap().remove(task);
}

#[test]
fn disabled_bot_rejects_prompt_steer_queue_until_reenabled() -> Result<()> {
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Katsu", "实现", None, "ask")?;
    let task = core.bot_chat(&bot.id, &repo)?;

    core.bot_update(&bot.id, &bot.name, &bot.role, None, "ask", false)?;
    let error = core.prompt(&task, "继续").unwrap_err().to_string();
    assert!(error.contains("BOT_DISABLED"), "{error}");
    assert!(error.contains("已停用"), "{error}");
    insert_active(&core, &task);
    assert!(core
        .steer(&task, "插话")
        .unwrap_err()
        .to_string()
        .contains("BOT_DISABLED"));
    assert!(core
        .queue(&task, "排队")
        .unwrap_err()
        .to_string()
        .contains("BOT_DISABLED"));
    remove_active(&core, &task);

    // 重新启用立即恢复派发（prompt_task 只校验不真正启动引擎）。
    core.bot_update(&bot.id, &bot.name, &bot.role, None, "ask", true)?;
    assert!(core.prompt_task(&task, "继续").is_ok());
    insert_active(&core, &task);
    core.steer(&task, "插话")?;
    core.queue(&task, "排队")?;
    remove_active(&core, &task);

    // 普通任务不受 Bot 状态影响。
    let ordinary = core.create(&repo, "普通任务", false)?;
    assert!(core.prompt_task(&ordinary, "继续").is_ok());
    insert_active(&core, &ordinary);
    core.steer(&ordinary, "插话")?;
    core.queue(&ordinary, "排队")?;
    remove_active(&core, &ordinary);
    Ok(())
}

#[test]
fn deleted_bot_rejects_dispatch_and_memory_never_falls_back() -> Result<()> {
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Matcha", "编排", None, "ask")?;
    let task = core.bot_chat(&bot.id, &repo)?;
    fs::create_dir_all(home.path().join("memory"))?;
    fs::write(home.path().join("memory/INDEX.md"), "共享机密关键字")?;
    core.set_memory(&task, true)?;
    core.bot_save_memory(&bot.id, &repo, "", "稳定事实：用 pnpm")?;
    assert!(core
        .memory_context(&task, "t1", "稳定事实")?
        .contains("稳定事实"));

    // 删除时正在运行的轮次一并停止。
    insert_active(&core, &task);
    core.bot_delete(&bot.id)?;
    assert!(!core.has_active_turn(&task)?);
    assert!(core.bot_tasks()?.is_empty());
    assert!(core.task(&task).is_ok());

    let error = core.prompt(&task, "继续").unwrap_err().to_string();
    assert!(error.contains("BOT_DELETED"), "{error}");
    assert!(error.contains("已删除"), "{error}");
    insert_active(&core, &task);
    assert!(core
        .steer(&task, "插话")
        .unwrap_err()
        .to_string()
        .contains("BOT_DELETED"));
    assert!(core
        .queue(&task, "排队")
        .unwrap_err()
        .to_string()
        .contains("BOT_DELETED"));
    remove_active(&core, &task);
    // 不回退个人共享记忆，也不注入已删除 Bot 的记忆。
    assert_eq!(core.memory_context(&task, "t2", "共享机密")?, "");
    assert_eq!(core.memory_context(&task, "t2", "稳定事实")?, "");

    // 重启后墓碑标记仍在，拒绝与隔离不失效。
    drop(core);
    let core = Core::open(home.path().to_owned())?;
    assert!(core
        .prompt(&task, "继续")
        .unwrap_err()
        .to_string()
        .contains("BOT_DELETED"));
    assert_eq!(core.memory_context(&task, "t3", "共享机密")?, "");
    Ok(())
}

#[test]
fn disabling_bot_stops_active_turn_queue_steer_and_pending_approval() -> Result<()> {
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Daifuku", "复核", None, "ask")?;
    let task = core.bot_chat(&bot.id, &repo)?;
    insert_active(&core, &task);
    core.queue(&task, "排队追问")?;
    core.steer(&task, "插话")?;
    let answer = core.request_approval(
        &task,
        Some("turn-1"),
        "req-476",
        "acp:edit:note.txt",
        true,
    )?;

    core.bot_update(&bot.id, &bot.name, &bot.role, None, "ask", false)?;

    assert!(!core.has_active_turn(&task)?);
    // interrupt 结算待审批：决定落库为 deny（下方断言），
    // 等待方通道关闭被释放（与用户 stop 同语义，各等待方
    // 均把关闭按拒绝/取消处理）。
    assert!(answer.blocking_recv().is_err());
    assert!(core.decide("req-476", "allow_once").is_err());
    let events = core.events(&task, 0)?;
    assert!(events.iter().any(|event| {
        event.kind == "prompt.cancelled" && event.data["text"] == "排队追问"
    }));
    assert!(events
        .iter()
        .any(|event| event.kind == "prompt.steer_rejected"));
    let decision = events
        .iter()
        .find(|event| {
            event.kind == "permission.decision" && event.data["reqId"] == "req-476"
        })
        .expect("缺少 permission.decision");
    assert_eq!(decision.data["decision"], "deny");
    assert!(decision.data["note"]
        .as_str()
        .is_some_and(|note| note.contains("Bot 已停用")));
    Ok(())
}

#[test]
fn approval_and_queued_dispatch_recheck_bot_state() -> Result<()> {
    // 防御纵深：直接改库停用模拟 interrupt 失败/竞态，审批
    // 入口、裁决层与排队追问派发仍须拒绝（issue #476）。
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Gyoza", "验证", None, "ask")?;
    let task = core.bot_chat(&bot.id, &repo)?;
    insert_active(&core, &task);
    core.queue(&task, "排队追问")?;
    let answer = core.request_approval(
        &task,
        Some("turn-1"),
        "req-before",
        "acp:edit:note.txt",
        true,
    )?;
    core.db()?
        .execute("UPDATE bots SET enabled=0 WHERE id=?1", [&bot.id])?;

    // 待审期间停用：批准与会话授权都强制拒绝，不落授权。
    core.decide("req-before", "allow_session")?;
    assert_eq!(answer.blocking_recv().as_deref(), Ok("deny"));
    let grants: i64 = core
        .db()?
        .query_row("SELECT count(*) FROM session_grants", [], |row| row.get(0))?;
    assert_eq!(grants, 0);

    // 停用后新审批请求直接拒绝并透传规则名。
    let answer = core.request_approval(
        &task,
        Some("turn-1"),
        "req-after",
        "acp:read:note.txt",
        false,
    )?;
    assert_eq!(answer.blocking_recv().as_deref(), Ok("deny"));

    // 排队追问结算时复查：取消而非派发，本轮收尾。
    assert_eq!(core.complete(&task, "turn-1")?, None);
    assert!(!core.has_active_turn(&task)?);
    let events = core.events(&task, 0)?;
    assert!(events.iter().any(|event| {
        event.kind == "prompt.cancelled"
            && event.data["text"] == "排队追问"
            && event.data["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("BOT_DISABLED"))
    }));
    assert!(!events.iter().any(|event| {
        event.kind == "message.delta" && event.data["chunk"] == "排队追问"
    }));
    for request in ["req-before", "req-after"] {
        let decision = events
            .iter()
            .find(|event| {
                event.kind == "permission.decision" && event.data["reqId"] == request
            })
            .expect("缺少 permission.decision");
        assert_eq!(decision.data["rule"], "BOT_DISABLED");
    }
    Ok(())
}

#[test]
fn stock_deleted_bot_task_backfilled_from_session_event() -> Result<()> {
    // 存量：本修复前删除 Bot 直接删映射；重启时据
    // bot.session 事件回填墓碑（issue #476）。
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Matcha", "编排", None, "ask")?;
    let task = core.bot_chat(&bot.id, &repo)?;
    fs::create_dir_all(home.path().join("memory"))?;
    fs::write(home.path().join("memory/INDEX.md"), "共享机密关键字")?;
    core.set_memory(&task, true)?;
    {
        let db = core.db()?;
        db.execute("DELETE FROM bot_tasks WHERE bot_id=?1", [&bot.id])?;
        db.execute("DELETE FROM bots WHERE id=?1", [&bot.id])?;
    }
    drop(core);

    let core = Core::open(home.path().to_owned())?;
    assert!(core
        .prompt(&task, "继续")
        .unwrap_err()
        .to_string()
        .contains("BOT_DELETED"));
    assert_eq!(core.memory_context(&task, "t1", "共享机密")?, "");
    Ok(())
}
