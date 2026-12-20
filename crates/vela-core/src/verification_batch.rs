//! Explicit, local verification of existing managed worktrees. No model or prompt dispatch.
use crate::{
    append, id, jobs,
    scheduler_model::{Change, Lease, Outcome, Scheduler, SchedulerEvent, Status},
    task_graph::TaskGraphNode,
    Core,
};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use serde_json::json;
use std::{
    sync::{mpsc, Arc},
    thread,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationBatch {
    pub run_id: String,
    pub phase: String,
    pub revision: u64,
    pub steps: Vec<(String, Status)>,
}

struct Batch {
    run: String,
    repo: String,
    hash: String,
    scheduler: Scheduler,
}

impl Batch {
    fn load(core: &Core) -> Result<Option<(Self, String)>> {
        let row = core.db()?.query_row(
            "SELECT run_id,repo_id,config_hash,journal,phase FROM verification_batch WHERE singleton=1",
            [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get::<_,Vec<u8>>(3)?,r.get::<_,String>(4)?)),
        ).optional()?;
        let Some((run, repo, hash, bytes, phase)) = row else {
            return Ok(None);
        };
        let scheduler = if phase == "running" {
            Scheduler::read_checkpoint(&bytes)?
        } else {
            Scheduler::restore(&bytes)?
        };
        Ok(Some((
            Self {
                run,
                repo,
                hash,
                scheduler,
            },
            phase,
        )))
    }

    fn snapshot(&self, phase: String) -> VerificationBatch {
        VerificationBatch {
            run_id: self.run.clone(),
            phase,
            revision: self.scheduler.next_seq(),
            steps: self
                .scheduler
                .plan()
                .iter()
                .map(|node| {
                    (
                        node.id.clone(),
                        self.scheduler.status(&node.id).expect("validated plan"),
                    )
                })
                .collect(),
        }
    }

    // Persist the lease before side effects and its receipt before releasing successors.
    fn save(&self, core: &Core, phase: &str, event: Option<(&Lease, &str, String)>) -> Result<()> {
        let mut db = core.db()?;
        let tx = db.transaction()?;
        tx.execute("INSERT OR REPLACE INTO verification_batch(singleton,run_id,repo_id,config_hash,journal,phase) VALUES(1,?1,?2,?3,?4,?5)",
            params![self.run,self.repo,self.hash,self.scheduler.checkpoint()?,phase])?;
        if let Some((lease, status, reason)) = event {
            append(
                &tx,
                &lease.node,
                "batch.verification",
                json!({
                    "batchId":self.run,"runId":lease.token,"attempt":lease.attempt,"status":status,"reason":reason
                }),
            )?;
        }
        tx.commit()?;
        core.changed();
        Ok(())
    }

    fn apply(&mut self, change: Change) -> Result<()> {
        self.scheduler.apply(SchedulerEvent {
            seq: self.scheduler.next_seq(),
            change,
        })?;
        Ok(())
    }

    fn execute(mut self, core: &Arc<Core>) -> Result<VerificationBatch> {
        {
            let _guard = core.workspace_lock()?;
            let config = core.trusted_config(&self.repo)?;
            ensure!(
                core.repo(&self.repo)?.trusted.as_deref() == Some(&self.hash),
                "仓库配置已变化，请重新选择"
            );
            ensure!(
                config.verify.get("fast").is_some_and(|s| !s.is_empty()),
                "未配置快速验收"
            );
            for node in self.scheduler.plan() {
                let task = core.task(&node.id)?;
                ensure!(
                    task.repo == self.repo
                        && task.slot.is_some()
                        && !task.terminal_open
                        && !core.active()?.contains_key(&node.id),
                    "工作树不可用或任务正在运行"
                );
                core.check_worktree(&task)?;
            }
        }
        thread::scope(|scope| -> Result<()> {
            let (send, receive) = mpsc::channel();
            let mut running = 0;
            loop {
                let ready: Vec<String> = self
                    .scheduler
                    .ready_to_reserve()
                    .into_iter()
                    .map(String::from)
                    .collect();
                for node in ready {
                    let lease = Lease {
                        attempt: self.scheduler.next_attempt(&node)?,
                        node,
                        token: id(),
                    };
                    self.apply(Change::Reserve {
                        lease: lease.clone(),
                    })?;
                    self.save(core, "running", Some((&lease, "reserved", String::new())))?;
                    let reply = send.clone();
                    let (repo, hash) = (self.repo.clone(), self.hash.clone());
                    scope.spawn(move || {
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            jobs::verify_attempt(
                                core.clone(),
                                lease.node.clone(),
                                "fast".into(),
                                lease.token.clone(),
                                Some((&repo, &hash)),
                            )
                        }));
                        let _ = reply.send((lease, result));
                    });
                    running += 1;
                }
                if running == 0 {
                    break;
                }
                let (lease, result) = receive.recv()?;
                running -= 1;
                let (outcome, status, reason) = match result
                    .map_err(|_| anyhow::anyhow!("验收线程异常，结果待核对"))?
                {
                    Ok(true) => (Outcome::Succeeded, "passed", String::new()),
                    Ok(false) => (Outcome::Failed, "failed", "验收未通过或已停止".to_owned()),
                    Err(error) => (Outcome::Failed, "failed", error.to_string()),
                };
                self.apply(Change::Finish {
                    lease: lease.clone(),
                    outcome,
                })?;
                self.save(core, "running", Some((&lease, status, reason)))?;
            }
            Ok(())
        })?;
        self.save(core, "settled", None)?;
        Ok(self.snapshot("settled".into()))
    }
}

impl Core {
    pub fn verification_batch(&self) -> Result<Option<VerificationBatch>> {
        Ok(Batch::load(self)?.map(|(batch, phase)| batch.snapshot(phase)))
    }

    pub fn run_verification_batch(
        self: &Arc<Self>,
        nodes: Vec<TaskGraphNode>,
        parallel: usize,
    ) -> Result<VerificationBatch> {
        let _guard = self
            .verification_batch
            .try_lock()
            .map_err(|_| anyhow::anyhow!("已有批量验收在运行"))?;
        ensure!(
            (2..=5).contains(&nodes.len()) && (1..=3).contains(&parallel),
            "请选择 2–5 个工作树，并发上限为 1–3"
        );
        let scheduler = Scheduler::new(nodes, parallel)?;
        let repo = self.task(&scheduler.plan()[0].id)?.repo;
        let hash = self.repo(&repo)?.trusted.context("仓库未信任")?;
        Batch {
            run: id(),
            repo,
            hash,
            scheduler,
        }
        .execute(self)
    }

    pub fn retry_verification_batch(
        self: &Arc<Self>,
        run: &str,
        revision: u64,
        node: String,
    ) -> Result<VerificationBatch> {
        let _guard = self
            .verification_batch
            .try_lock()
            .map_err(|_| anyhow::anyhow!("已有批量验收在运行"))?;
        let (mut batch, phase) = Batch::load(self)?.context("找不到验收批次")?;
        ensure!(
            phase == "settled" && batch.run == run && batch.scheduler.next_seq() == revision,
            "批次已变化或中断，不能重试"
        );
        batch.apply(Change::Retry { node })?;
        batch.execute(self)
    }
}
