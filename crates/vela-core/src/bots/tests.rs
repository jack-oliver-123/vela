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
fn bot_task_memory_writes_stay_in_bot_scope() -> Result<()> {
    // issue #477：memory_suggest 候选确认与 save_memory 对 Bot
    // 任务都只写 Bot 作用域，个人/项目共享记忆不被写入。
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Matcha", "编排", None, "ask")?;
    let task = core.bot_chat(&bot.id, &repo)?;
    core.set_memory(&task, true)?;
    let bot_location = format!("bots/{}/projects/{repo}/memory/INDEX.md", bot.id);
    let shared_personal = home.path().join("memory/INDEX.md");
    let shared_project = home.path().join(format!("projects/{repo}/memory/INDEX.md"));

    // save_memory 的「个人层」对 Bot 任务也落 Bot 作用域。
    core.save_memory(&task, false, "", "Bot 私有事实\n")?;
    assert_eq!(
        fs::read_to_string(home.path().join(&bot_location))?,
        "Bot 私有事实\n"
    );
    assert!(!shared_personal.exists());
    assert!(!shared_project.exists());
    // 读侧基线与写侧目标一致：两种 project 取值同一 Bot 文件。
    assert_eq!(core.memory(&task, false)?, "Bot 私有事实\n");
    assert_eq!(core.memory(&task, true)?, "Bot 私有事实\n");
    assert_eq!(core.memory_status(&task, false)?.location, bot_location);
    assert_eq!(core.memory_status(&task, true)?.location, bot_location);

    // 候选确认（选「个人」）同样只追加到 Bot 作用域；确认前
    // Bot 被停用也不改道共享记忆，用户显式确认仍落 Bot 文件。
    insert_active(&core, &task);
    core.suggest_memory(&task, "turn-1", "候选事实")?;
    remove_active(&core, &task);
    core.bot_update(&bot.id, &bot.name, &bot.role, None, "ask", false)?;
    core.resolve_memory_candidate(
        &task,
        "turn-1",
        Some(crate::MemorySave {
            project: false,
            expected: "Bot 私有事实\n".into(),
            text: "候选事实".into(),
        }),
    )?;
    assert_eq!(
        fs::read_to_string(home.path().join(&bot_location))?,
        "Bot 私有事实\n候选事实"
    );
    assert!(!shared_personal.exists());
    assert!(!shared_project.exists());
    core.bot_update(&bot.id, &bot.name, &bot.role, None, "ask", true)?;

    // 普通任务仍写共享记忆，且不影响 Bot 文件。
    let ordinary = core.create(&repo, "普通任务", false)?;
    core.set_memory(&ordinary, true)?;
    core.save_memory(&ordinary, false, "", "共享事实\n")?;
    assert_eq!(fs::read_to_string(&shared_personal)?, "共享事实\n");
    assert_eq!(
        fs::read_to_string(home.path().join(&bot_location))?,
        "Bot 私有事实\n候选事实"
    );

    // 「仅讨论」Bot 不产生记忆候选（派发层拒绝的落点兜底）。
    let discuss = core.bot_create("Katsu", "复核", None, "discuss")?;
    let discuss_task = core.bot_chat(&discuss.id, &repo)?;
    core.set_memory(&discuss_task, true)?;
    insert_active(&core, &discuss_task);
    let error = core
        .suggest_memory(&discuss_task, "turn-1", "不该产生")
        .unwrap_err()
        .to_string();
    assert!(error.contains("BOT_DISCUSS_READONLY"), "{error}");
    remove_active(&core, &discuss_task);
    Ok(())
}

#[test]
fn deleted_bot_task_memory_writes_are_refused_not_shared() -> Result<()> {
    // issue #477：候选提出后 Bot 被删除，确认保存必须拒绝，
    // 不能把 Bot 私聊事实写进个人/项目共享记忆。
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Matcha", "编排", None, "ask")?;
    let task = core.bot_chat(&bot.id, &repo)?;
    core.set_memory(&task, true)?;
    core.save_memory(&task, true, "", "Bot 旧事实\n")?;
    insert_active(&core, &task);
    core.suggest_memory(&task, "turn-1", "删除前候选")?;
    remove_active(&core, &task);

    core.bot_delete(&bot.id)?;
    let error = core
        .resolve_memory_candidate(
            &task,
            "turn-1",
            Some(crate::MemorySave {
                project: true,
                expected: "Bot 旧事实\n".into(),
                text: "删除前候选".into(),
            }),
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("已删除"), "{error}");
    // 候选保留可忽略，共享记忆与 Bot 文件都未被改动。
    assert_eq!(
        core.memory_candidate(&task, "turn-1")?,
        Some("删除前候选".into())
    );
    assert!(!home.path().join("memory/INDEX.md").exists());
    assert!(!home
        .path()
        .join(format!("projects/{repo}/memory/INDEX.md"))
        .exists());
    assert_eq!(
        fs::read_to_string(
            home.path()
                .join(format!("bots/{}/projects/{repo}/memory/INDEX.md", bot.id))
        )?,
        "Bot 旧事实\n"
    );
    core.resolve_memory_candidate(&task, "turn-1", None)?;

    // 直接保存与按任务读记忆同样拒绝，不回退共享层。
    assert!(core
        .save_memory(&task, false, "", "泄漏")
        .unwrap_err()
        .to_string()
        .contains("已删除"));
    assert!(core.memory_status(&task, false).is_err());
    assert!(core.memory(&task, true).is_err());
    insert_active(&core, &task);
    assert!(core
        .suggest_memory(&task, "turn-1", "删除后候选")
        .unwrap_err()
        .to_string()
        .contains("BOT_DELETED"));
    remove_active(&core, &task);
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
            prompt_turn: true,
            ..Default::default()
        },
    );
}

/// verify/review/merge 系统回合占位（prompt_turn=false）。
fn insert_system_active(core: &Core, task: &str) {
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
    let answer =
        core.request_approval(&task, Some("turn-1"), "req-476", "acp:edit:note.txt", true)?;

    core.bot_update(&bot.id, &bot.name, &bot.role, None, "ask", false)?;

    assert!(!core.has_active_turn(&task)?);
    // interrupt 结算待审批：决定落库为 deny（下方断言），
    // 等待方通道关闭被释放（与用户 stop 同语义，各等待方
    // 均把关闭按拒绝/取消处理）。
    assert!(answer.blocking_recv().is_err());
    assert!(core.decide("req-476", "allow_once").is_err());
    let events = core.events(&task, 0)?;
    assert!(events
        .iter()
        .any(|event| { event.kind == "prompt.cancelled" && event.data["text"] == "排队追问" }));
    assert!(events
        .iter()
        .any(|event| event.kind == "prompt.steer_rejected"));
    let decision = events
        .iter()
        .find(|event| event.kind == "permission.decision" && event.data["reqId"] == "req-476")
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

    // 停用后新 agent 写操作审批直接拒绝并透传规则名。
    let answer = core.request_approval(
        &task,
        Some("turn-1"),
        "req-after",
        "acp:edit:note.txt",
        true,
    )?;
    assert_eq!(answer.blocking_recv().as_deref(), Ok("deny"));

    // 只读审批（verify/review/merge 口径）豁免停用：入口不
    // 自动拒绝，裁决层批准照常交付（issue #476）。
    let answer = core.request_approval(
        &task,
        Some("turn-1"),
        "req-readonly",
        "review:发送 Diff",
        false,
    )?;
    core.decide("req-readonly", "allow_once")?;
    assert_eq!(answer.blocking_recv().as_deref(), Ok("allow_once"));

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
    assert!(!events
        .iter()
        .any(|event| { event.kind == "message.delta" && event.data["chunk"] == "排队追问" }));
    for request in ["req-before", "req-after"] {
        let decision = events
            .iter()
            .find(|event| event.kind == "permission.decision" && event.data["reqId"] == request)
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

#[test]
fn disable_and_delete_wait_for_workspace_lock_like_prompt_dispatch() -> Result<()> {
    // P2-1 回归（issue #476）：prompt 派发全程持
    // workspace_lock 从现查到占位；停用/删除落库必须持同一把
    // 锁，否则现查通过后、占位前停用落库且 stop 空转，派发
    // 仍能在已停用/已删除 Bot 上跑完整轮次。持锁期间停用与
    // 删除都不得落库，放锁后才完成。
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Katsu", "实现", None, "ask")?;
    let _task = core.bot_chat(&bot.id, &repo)?;

    let guard = core.workspace_lock()?;
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let updater = {
        let core = core.clone();
        let bot = bot.clone();
        std::thread::spawn(move || {
            let result = core.bot_update(&bot.id, &bot.name, &bot.role, None, "ask", false);
            let _ = done_tx.send(result.map(|bot| bot.enabled));
        })
    };
    assert!(
        done_rx
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "持 workspace_lock 时停用不应落库"
    );
    assert!(core.bots()?[0].enabled);
    drop(guard);
    assert!(matches!(
        done_rx.recv_timeout(std::time::Duration::from_secs(10))?,
        Ok(false)
    ));
    updater.join().unwrap();

    let guard = core.workspace_lock()?;
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let deleter = {
        let core = core.clone();
        let id = bot.id.clone();
        std::thread::spawn(move || {
            let _ = done_tx.send(core.bot_delete(&id).map_err(|error| error.to_string()));
        })
    };
    assert!(
        done_rx
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "持 workspace_lock 时删除不应落库"
    );
    assert_eq!(core.bots()?.len(), 1);
    drop(guard);
    assert_eq!(
        done_rx.recv_timeout(std::time::Duration::from_secs(10))?,
        Ok(())
    );
    deleter.join().unwrap();
    assert!(core.bots()?.is_empty());
    Ok(())
}

#[test]
fn system_turn_and_readonly_approval_survive_disable_and_delete() -> Result<()> {
    // P2-2 回归（issue #476）：verify/review/merge 系统回合
    // 不被停用/删除 interrupt，其只读审批（agent_mutation=
    // false）入口与裁决层均可批准，历史分支仍可审查/交付/
    // 合并；agent 写操作审批仍被拒，prompt 仍被拒。
    let home = plain_dir();
    let work = plain_dir();
    let core = Core::open(home.path().to_owned())?;
    let repo = core.register(work.path())?;
    let bot = core.bot_create("Daifuku", "复核", None, "ask")?;
    let task = core.bot_chat(&bot.id, &repo)?;

    insert_system_active(&core, &task);
    let answer = core.request_approval(
        &task,
        Some("turn-1"),
        "req-review",
        "review:发送 Diff",
        false,
    )?;
    core.bot_update(&bot.id, &bot.name, &bot.role, None, "ask", false)?;
    assert!(core.has_active_turn(&task)?, "系统回合不应被停用打断");
    core.decide("req-review", "allow_once")?;
    assert_eq!(answer.blocking_recv().as_deref(), Ok("allow_once"));

    // 停用后新只读审批仍可批准，写操作审批仍拒绝。
    let answer = core.request_approval(
        &task,
        Some("turn-1"),
        "req-merge",
        "merge_queue:合并分支",
        false,
    )?;
    core.decide("req-merge", "allow_once")?;
    assert_eq!(answer.blocking_recv().as_deref(), Ok("allow_once"));
    let answer = core.request_approval(
        &task,
        Some("turn-1"),
        "req-write",
        "acp:edit:note.txt",
        true,
    )?;
    assert_eq!(answer.blocking_recv().as_deref(), Ok("deny"));
    remove_active(&core, &task);

    // 删除同样不打断系统回合，只读审批仍可批准。
    core.bot_update(&bot.id, &bot.name, &bot.role, None, "ask", true)?;
    insert_system_active(&core, &task);
    let answer =
        core.request_approval(&task, Some("turn-1"), "req-verify", "hook:验收钩子", false)?;
    core.bot_delete(&bot.id)?;
    assert!(core.has_active_turn(&task)?, "系统回合不应被删除打断");
    core.decide("req-verify", "allow_once")?;
    assert_eq!(answer.blocking_recv().as_deref(), Ok("allow_once"));
    remove_active(&core, &task);
    assert!(core
        .prompt(&task, "继续")
        .unwrap_err()
        .to_string()
        .contains("BOT_DELETED"));
    Ok(())
}
