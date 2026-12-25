use super::{append, id, Core, FollowUpDelivery, Work};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde_json::json;
use std::collections::VecDeque;

struct Prompt {
    id: String,
    text: String,
    dispatching: bool,
    /** Transmission to the adapter succeeded; only the event write failed (#207). */
    transmitted: bool,
}

#[derive(Default)]
pub(super) struct FollowUps(VecDeque<Prompt>);

impl FollowUps {
    pub(super) fn push(&mut self, core: &Core, task: &str, text: &str) -> Result<()> {
        let id = id();
        core.event(task, "prompt.queued", json!({"queueId":id,"text":text}))?;
        self.0.push_back(Prompt {
            id,
            text: text.into(),
            dispatching: false,
            transmitted: false,
        });
        Ok(())
    }

    pub(super) fn dispatch(
        &mut self,
        core: &Core,
        task: &str,
        work: Option<&mut (dyn Work + 'static)>,
    ) -> Result<Option<String>> {
        let Some(prompt) = self.0.front_mut() else {
            return Ok(None);
        };
        let work = work.context("任务未运行")?;
        ensure!(!prompt.dispatching, "上一条追问交接尚未确认，禁止重发");
        core.event(
            task,
            "prompt.dispatching",
            json!({"queueId":prompt.id,"text":prompt.text}),
        )?;
        prompt.dispatching = true;
        let (id, text) = (prompt.id.clone(), prompt.text.clone());
        // Only a synchronously confirmed handoff may be recorded as sent.
        // A pending handoff stays at the front in the dispatching state:
        // the worker confirms real transmission through `confirm`, and any
        // settle before that reports delivery-unknown instead of a sent
        // user message the engine may never have received.
        if work.follow_up(&id, &text)? == FollowUpDelivery::Confirmed {
            let transmitted = record_prompt_delivery(core, task, &id, &text).is_ok();
            if transmitted {
                self.0.pop_front();
            } else {
                // The adapter already received the prompt; keep the queue
                // entry as transmitted so settlement never calls it unknown.
                prompt.transmitted = true;
            }
        }
        Ok(Some(id))
    }

    /// Record a dispatching prompt as sent once the engine worker confirms
    /// the prompt was actually transmitted. Idempotent: a prompt that was
    /// already confirmed or settled (cancelled / delivery-unknown) is not
    /// in the queue anymore, so a late confirmation writes nothing.
    pub(super) fn confirm(&mut self, core: &Core, task: &str, turn: &str) -> Result<()> {
        let Some(prompt) = self
            .0
            .front()
            .filter(|prompt| prompt.dispatching && prompt.id == turn)
        else {
            return Ok(());
        };
        let (id, text) = (prompt.id.clone(), prompt.text.clone());
        if record_prompt_delivery(core, task, &id, &text).is_ok() {
            self.0.pop_front();
        } else if let Some(front) = self.0.front_mut() {
            front.transmitted = true;
        }
        Ok(())
    }

    pub(super) fn settle(&self, db: &Connection, task: &str, reason: &str) -> Result<()> {
        for prompt in &self.0 {
            // `dispatching` means the handoff never confirmed transmission,
            // so the engine may never have received it (delivery-unknown).
            // `transmitted` means the adapter definitely received it and only
            // the confirmation event write failed (issue #207): that is a
            // different fact and must not be reported as unknown.
            let kind = if prompt.transmitted {
                "prompt.delivery_unconfirmed"
            } else if prompt.dispatching {
                "prompt.delivery_unknown"
            } else {
                "prompt.cancelled"
            };
            append(
                db,
                task,
                kind,
                json!({"queueId":prompt.id,"text":prompt.text,"reason":reason}),
            )?;
        }
        Ok(())
    }
}

/// A prompt confirmed as transmitted but whose `message.delta` write failed
/// must remain reconciled on restart instead of being re-sent or reported as
/// sent (issue #207).
pub(super) fn reconcile_unconfirmed(db: &Connection, task: &str) -> Result<()> {
    let pending = db
        .prepare(
            "SELECT json_extract(payload_json,'$.queueId') AS queue_id,
                COALESCE(MAX(json_extract(payload_json,'$.text')), '')
         FROM events WHERE task_id=?1 AND kind IN
            ('prompt.queued','prompt.dispatching','prompt.delivery_unconfirmed','message.delta')
            AND json_extract(payload_json,'$.queueId') IS NOT NULL
         GROUP BY queue_id HAVING MAX(kind='prompt.queued')=1
            AND MAX(kind='prompt.delivery_unconfirmed')=1
            AND MAX(kind='prompt.delivery_unknown')=0
            AND MAX(kind='message.delta')=0
         ORDER BY MIN(seq)",
        )?
        .query_map([task], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (queue_id, text) in pending {
        append(
            db,
            task,
            "message.delta",
            json!({"role":"user", "chunk":text, "turnId":queue_id, "queueId":queue_id, "queued":true, "reconciled":true}),
        )?;
    }
    Ok(())
}

fn record_prompt_delivery(core: &Core, task: &str, id: &str, text: &str) -> Result<()> {
    core.event(
        task,
        "message.delta",
        json!({"role":"user", "chunk":text, "turnId":id, "queueId":id, "queued":true}),
    )
}

pub(super) fn recover(db: &Connection, task: &str) -> Result<()> {
    let pending = db.prepare(
        "SELECT json_extract(payload_json,'$.queueId') AS queue_id,
                COALESCE(MAX(json_extract(payload_json,'$.text')), ''), MAX(kind='prompt.dispatching')
         FROM events WHERE task_id=?1 AND kind IN
            ('prompt.queued','prompt.dispatching','message.delta','prompt.cancelled','prompt.delivery_unknown','prompt.delivery_unconfirmed')
            AND json_extract(payload_json,'$.queueId') IS NOT NULL
         GROUP BY queue_id HAVING MAX(kind='prompt.queued')=1
            AND MAX(kind IN ('message.delta','prompt.cancelled','prompt.delivery_unknown','prompt.delivery_unconfirmed'))=0
         ORDER BY MIN(seq)"
    )?.query_map([task], |row| Ok(Prompt {
        id: row.get(0)?, text: row.get(1)?, dispatching: row.get(2)?,
        transmitted: false,
    }))?.collect::<rusqlite::Result<VecDeque<_>>>()?;
    FollowUps(pending).settle(db, task, "进程中断")
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    #[test]
    fn reopens_queue_journal_without_resending_or_crossing_task_boundaries() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("queue-test.sqlite");
        let open = || -> Result<Connection> {
            let db = Connection::open(&path)?;
            db.execute_batch(include_str!("../sql/001_init.sql"))?;
            Ok(db)
        };
        let cursor = {
            let mut db = open()?;
            let tx = db.transaction()?;
            tx.execute(
                "INSERT INTO repositories(id,name,root_path,env_kind,created_at) VALUES('repo','fixture','fixture','windows',0)",
                [],
            )?;
            for task in ["alpha", "beta"] {
                tx.execute(
                    "INSERT INTO tasks(id,repo_id,mode,exec_mode,sandbox_tier,engine_id,title,state,created_at,updated_at)
                     VALUES(?1,'repo','vela','local','readOnly','fixture',?1,'WORKING',0,0)",
                    [task],
                )?;
                tx.execute(
                    "INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES('session-'||?1,?1,'fixture',0)",
                    [task],
                )?;
            }
            for (task, id, kind, text) in [
                ("alpha", "confirmed", "prompt.queued", "Alpha 已确认"),
                ("alpha", "confirmed", "prompt.dispatching", "Alpha 已确认"),
                ("alpha", "confirmed", "message.delta", "Alpha 已确认"),
                ("alpha", "closed", "prompt.queued", "Alpha 之前已取消"),
                ("alpha", "closed", "prompt.cancelled", "Alpha 之前已取消"),
                ("alpha", "handoff", "prompt.queued", "Alpha 已交接"),
                ("alpha", "shared", "prompt.queued", "Alpha 未派出"),
                ("alpha", "handoff", "prompt.dispatching", "Alpha 已交接"),
                ("beta", "shared", "prompt.queued", "Beta 已确认"),
                ("beta", "shared", "prompt.dispatching", "Beta 已确认"),
                ("beta", "shared", "message.delta", "Beta 已确认"),
                ("beta", "handoff", "prompt.queued", "Beta 未派出"),
            ] {
                let data = match kind {
                    "message.delta" => {
                        json!({"queueId":id,"turnId":id,"role":"user","chunk":text,"queued":true})
                    }
                    "prompt.cancelled" => json!({"queueId":id,"text":text,"reason":"已停止"}),
                    _ => json!({"queueId":id,"text":text}),
                };
                append(&tx, task, kind, data)?;
            }
            let cursor: i64 = tx.query_row("SELECT MAX(seq) FROM events", [], |row| row.get(0))?;
            tx.commit()?;
            cursor
        };

        // Execute the same queue recovery used at startup, with the production
        // schema and a fresh connection on every pass, but no running Agent.
        for _ in 0..2 {
            let mut db = open()?;
            let tx = db.transaction()?;
            recover(&tx, "alpha")?;
            tx.commit()?;
            let alpha = Core::query_events(&db, "alpha", cursor, -1)?;
            assert_eq!(alpha.len(), 2);
            assert_eq!(alpha[0].kind, "prompt.delivery_unknown");
            assert_eq!(
                alpha[0].data,
                json!({"queueId":"handoff","text":"Alpha 已交接","reason":"进程中断"})
            );
            assert_eq!(alpha[1].kind, "prompt.cancelled");
            assert_eq!(
                alpha[1].data,
                json!({"queueId":"shared","text":"Alpha 未派出","reason":"进程中断"})
            );
            assert!(Core::query_events(&db, "beta", cursor, -1)?.is_empty());
        }
        let db = open()?;
        recover(&db, "beta")?;
        let beta = Core::query_events(&db, "beta", cursor, -1)?;
        assert_eq!(beta.len(), 1);
        assert_eq!(beta[0].kind, "prompt.cancelled");
        assert_eq!(
            beta[0].data,
            json!({"queueId":"handoff","text":"Beta 未派出","reason":"进程中断"})
        );
        Ok(())
    }

    #[test]
    fn transmitted_prompt_with_failed_event_write_is_reconciled_not_reported_unknown() -> Result<()>
    {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("queue-confirm-failure.sqlite");
        let open = || -> Result<Connection> {
            let db = Connection::open(&path)?;
            db.execute_batch(include_str!("../sql/001_init.sql"))?;
            Ok(db)
        };
        let cursor = {
            let mut db = open()?;
            let tx = db.transaction()?;
            tx.execute(
                "INSERT INTO repositories(id,name,root_path,env_kind,created_at) VALUES('repo','fixture','fixture','windows',0)",
                [],
            )?;
            tx.execute(
                "INSERT INTO tasks(id,repo_id,mode,exec_mode,sandbox_tier,engine_id,title,state,created_at,updated_at)
                 VALUES('task','repo','vela','local','readOnly','fixture','确认失败','WORKING',0,0)",
                [],
            )?;
            tx.execute(
                "INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES('session-task','task','fixture',0)",
                [],
            )?;
            append(
                &tx,
                "task",
                "prompt.queued",
                json!({"queueId":"q1","text":"已送达"}),
            )?;
            append(
                &tx,
                "task",
                "prompt.dispatching",
                json!({"queueId":"q1","text":"已送达"}),
            )?;
            let cursor: i64 = tx.query_row("SELECT MAX(seq) FROM events", [], |row| row.get(0))?;
            tx.commit()?;
            cursor
        };
        {
            let mut db = open()?;
            let tx = db.transaction()?;
            FollowUps(VecDeque::from([Prompt {
                id: "q1".into(),
                text: "已送达".into(),
                dispatching: true,
                transmitted: true,
            }]))
            .settle(&tx, "task", "进程中断")?;
            reconcile_unconfirmed(&tx, "task")?;
            tx.commit()?;
        }
        {
            let db = open()?;
            reconcile_unconfirmed(&db, "task")?;
            let events = Core::query_events(&db, "task", cursor, -1)?;
            assert_eq!(events.len(), 2);
            assert_eq!(events[0].kind, "prompt.delivery_unconfirmed");
            assert_eq!(events[1].kind, "message.delta");
            assert_eq!(events[1].data["chunk"], "已送达");
            assert_eq!(events[1].data["reconciled"], true);
            reconcile_unconfirmed(&db, "task")?;
            assert_eq!(Core::query_events(&db, "task", cursor, -1)?.len(), 2);
        }
        Ok(())
    }
}
