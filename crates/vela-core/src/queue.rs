use super::{append, id, Core, Work};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde_json::json;
use std::collections::VecDeque;

struct Prompt {
    id: String,
    text: String,
    dispatching: bool,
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
        work.follow_up(&prompt.id, &prompt.text)?;
        core.event(task, "message.delta", json!({
            "role":"user", "chunk":prompt.text, "turnId":prompt.id, "queueId":prompt.id, "queued":true
        }))?;
        Ok(self.0.pop_front().map(|sent| sent.id))
    }

    pub(super) fn settle(&self, db: &Connection, task: &str, reason: &str) -> Result<()> {
        for prompt in &self.0 {
            let kind = if prompt.dispatching {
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

pub(super) fn recover(db: &Connection, task: &str) -> Result<()> {
    let pending = db.prepare(
        "SELECT json_extract(payload_json,'$.queueId') AS queue_id,
                COALESCE(MAX(json_extract(payload_json,'$.text')), ''), MAX(kind='prompt.dispatching')
         FROM events WHERE task_id=?1 AND kind IN
            ('prompt.queued','prompt.dispatching','message.delta','prompt.cancelled','prompt.delivery_unknown')
            AND json_extract(payload_json,'$.queueId') IS NOT NULL
         GROUP BY queue_id HAVING MAX(kind='prompt.queued')=1
            AND MAX(kind IN ('message.delta','prompt.cancelled','prompt.delivery_unknown'))=0
         ORDER BY MIN(seq)"
    )?.query_map([task], |row| Ok(Prompt {
        id: row.get(0)?, text: row.get(1)?, dispatching: row.get(2)?,
    }))?.collect::<rusqlite::Result<VecDeque<_>>>()?;
    FollowUps(pending).settle(db, task, "进程中断")
}
