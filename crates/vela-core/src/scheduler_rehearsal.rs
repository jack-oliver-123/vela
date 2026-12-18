//! User-facing offline rehearsal. No Core, Endpoint, executor, process or repository access.
use crate::scheduler_model::{Change, Lease, Scheduler, SchedulerEvent, Status};
use crate::task_graph::TaskGraphNode;
use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerRecoveryPreview {
    interrupted_node: String,
    before_restart: Vec<NodeSnapshot>,
    after_restart: Vec<NodeSnapshot>,
    ready_after_restart: Vec<String>,
}

#[derive(Debug, Serialize)]
struct NodeSnapshot {
    id: String,
    status: Status,
}

/// Simulate one interruption in a new disposable database. No caller-supplied paths or events.
pub fn preview_scheduler_recovery(nodes: Vec<TaskGraphNode>) -> Result<SchedulerRecoveryPreview> {
    let ids: Vec<_> = nodes.iter().map(|node| node.id.clone()).collect();
    let mut scheduler = Scheduler::new(nodes, 2)?;
    let interrupted_node = scheduler
        .ready_to_reserve()
        .first()
        .context("离线演练至少需要一个任务")?
        .to_string();
    scheduler.apply(SchedulerEvent {
        seq: scheduler.next_seq(),
        change: Change::Reserve {
            lease: Lease {
                node: interrupted_node.clone(),
                attempt: 1,
                token: "rehearsal-only".into(),
            },
        },
    })?;
    let snapshot = |scheduler: &Scheduler| {
        ids.iter()
            .map(|id| {
                Ok(NodeSnapshot {
                    id: id.clone(),
                    status: scheduler.status(id).context("演练步骤不存在")?,
                })
            })
            .collect::<Result<Vec<_>>>()
    };
    let before_restart = snapshot(&scheduler)?;

    let directory = tempfile::tempdir().context("无法创建隔离演练目录")?;
    let path = directory.path().join("rehearsal.sqlite");
    {
        let mut database = Connection::open(&path).context("无法打开隔离演练数据库")?;
        let transaction = database.transaction()?;
        transaction.execute_batch(
            "CREATE TABLE rehearsal_checkpoint (id INTEGER PRIMARY KEY, journal BLOB NOT NULL);",
        )?;
        transaction.execute(
            "INSERT INTO rehearsal_checkpoint VALUES (1, ?1)",
            params![scheduler.checkpoint()?],
        )?;
        transaction.commit()?;
    }
    drop(scheduler);
    let bytes: Vec<u8> = {
        let database =
            Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .context("无法重新打开隔离演练数据库")?;
        database.query_row(
            "SELECT journal FROM rehearsal_checkpoint WHERE id = 1",
            [],
            |row| row.get(0),
        )?
    };
    let restored = Scheduler::restore(&bytes).context("无法恢复离线演练记录")?;
    let after_restart = snapshot(&restored)?;
    let ready_after_restart = restored
        .ready_to_reserve()
        .into_iter()
        .map(str::to_owned)
        .collect();
    Ok(SchedulerRecoveryPreview {
        interrupted_node,
        before_restart,
        after_restart,
        ready_after_restart,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roundtrip_marks_interrupted_and_blocks_dependents_without_claiming_another_task() {
        let plan = serde_json::from_value(json!([
            {"id":"root", "title":"开发", "role":"", "dependsOn":[]},
            {"id":"verify", "title":"验收", "role":"", "dependsOn":["root"]},
            {"id":"transitive", "title":"合并", "role":"", "dependsOn":["verify"]},
            {"id":"separate", "title":"独立文档", "role":"", "dependsOn":[]},
            {"id":"also-free", "title":"独立设计", "role":"", "dependsOn":[]}
        ]))
        .unwrap();
        let result = preview_scheduler_recovery(plan).unwrap();
        let wire = serde_json::to_value(result).unwrap();
        assert_eq!(wire["interruptedNode"], "root");
        assert_eq!(wire["beforeRestart"][0]["status"], "running");
        assert_eq!(wire["beforeRestart"][1]["status"], "awaiting_dependencies");
        assert_eq!(wire["afterRestart"][0]["status"], "unreconciled");
        assert_eq!(wire["afterRestart"][1]["status"], "blocked");
        assert_eq!(wire["afterRestart"][2]["status"], "blocked");
        assert_eq!(wire["afterRestart"][3]["status"], "ready");
        assert_eq!(wire["readyAfterRestart"], json!(["separate"]));
        assert!(wire.get("token").is_none());
    }

    #[test]
    fn invalid_or_empty_plans_do_not_produce_a_rehearsal() {
        assert!(preview_scheduler_recovery(vec![]).is_err());
        let cycle = serde_json::from_value(json!([
            {"id":"one", "title":"第一步", "role":"", "dependsOn":["two"]},
            {"id":"two", "title":"第二步", "role":"", "dependsOn":["one"]}
        ]))
        .unwrap();
        assert!(preview_scheduler_recovery(cycle).is_err());
    }
}
