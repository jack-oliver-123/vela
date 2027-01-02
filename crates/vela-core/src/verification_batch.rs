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
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, MutexGuard, TryLockError,
    },
    thread,
};

#[derive(Debug, Serialize)]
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
        let interrupted = phase == "interrupted";
        VerificationBatch {
            run_id: self.run.clone(),
            phase,
            revision: self.scheduler.next_seq(),
            steps: self
                .scheduler
                .plan()
                .iter()
                .map(|node| {
                    let status = self.scheduler.status(&node.id).expect("validated plan");
                    // An interrupted batch has no live executor: a step still
                    // recorded as running has an unknown result, not a live one.
                    let status = if interrupted && status == Status::Running {
                        Status::Unreconciled
                    } else {
                        status
                    };
                    (node.id.clone(), status)
                })
                .collect(),
        }
    }

    // A persisted `running` record with no live executor in this process
    // is stale: the executor returned but its settle write failed, so the
    // record never landed as settled/interrupted. Present and treat it
    // exactly as restart recovery would (interrupted, unknown steps
    // unreconciled) instead of busy. Applying `Restarted` here, in memory
    // only, keeps the revision every caller validates identical to the
    // revision the read side presented; the marker reaches disk with the
    // next save a retry makes. Best effort: if the journal cannot take
    // the marker, snapshot still maps running to unreconciled and the
    // revision stays the stored one, consistently on every path.
    fn normalize_stale_running(&mut self, phase: String, executing: bool) -> String {
        if phase == "running" && !executing {
            if self.scheduler.has_running_lease() {
                let _ = self.apply(Change::Restarted);
            }
            "interrupted".to_owned()
        } else {
            phase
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

    // Nodes this execute() may still reserve, in plan order. A node can only
    // be dispatched while it is pending (Ready/AwaitingDependencies/Blocked)
    // and every ancestor can still succeed during this run: Succeeded
    // ancestors already have, pending ancestors may, but a Failed ancestor
    // that was not explicitly retried, an Unreconciled ancestor, or a
    // pre-existing Running lease never turns into a success here, so their
    // dependents (Blocked, or awaiting that lease) cannot dispatch either.
    // Succeeded and unretried Failed nodes themselves never re-run. Only
    // dispatchable nodes are availability-checked below, so archiving,
    // sleeping, or opening a terminal on a node that will not run again
    // cannot block a local retry; verify_attempt rechecks each node at
    // dispatch time regardless.
    fn dispatchable_nodes(&self) -> Vec<&str> {
        let plan = self.scheduler.plan();
        let status = |id: &str| self.scheduler.status(id).expect("validated plan");
        plan.iter()
            .filter(|node| {
                matches!(
                    status(&node.id),
                    Status::Ready | Status::AwaitingDependencies | Status::Blocked
                )
            })
            .filter(|node| {
                let mut seen = std::collections::HashSet::new();
                let mut stack: Vec<&str> = node.depends_on.iter().map(String::as_str).collect();
                while let Some(ancestor) = stack.pop() {
                    if !seen.insert(ancestor) {
                        continue;
                    }
                    if matches!(
                        status(ancestor),
                        Status::Failed | Status::Unreconciled | Status::Running
                    ) {
                        return false;
                    }
                    if let Some(parent) = plan.iter().find(|parent| parent.id == ancestor) {
                        stack.extend(parent.depends_on.iter().map(String::as_str));
                    }
                }
                true
            })
            .map(|node| node.id.as_str())
            .collect()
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
            for node in self.dispatchable_nodes() {
                let task = core.task(node)?;
                ensure!(
                    task.repo == self.repo
                        && task.slot.is_some()
                        && !task.terminal_open
                        && !core.has_active_turn(node)?,
                    "工作树不可用或任务正在运行"
                );
                core.check_worktree(&task)?;
            }
        }
        let (repo, hash) = (self.repo.clone(), self.hash.clone());
        let worker = |lease: &Lease| {
            jobs::verify_attempt(
                core.clone(),
                lease.node.clone(),
                "fast".into(),
                lease.token.clone(),
                Some((&repo, &hash)),
            )
        };
        let mut save = |batch: &Batch, phase: &str, event: Option<(&Lease, &str, String)>| {
            batch.save(core, phase, event)
        };
        self.drive(&worker, &mut save)
    }

    // Drive reserved steps to completion. Any abnormal exit after a running
    // batch was persisted must settle that record before returning (see
    // `interrupt`): confirmed results stay as they are, steps whose result
    // is unknown become unreconciled, and nothing new is reserved or re-run.
    fn drive<W, S>(&mut self, worker: &W, save: &mut S) -> Result<VerificationBatch>
    where
        W: Fn(&Lease) -> Result<bool> + Sync,
        S: FnMut(&Batch, &str, Option<(&Lease, &str, String)>) -> Result<()>,
    {
        let mut persisted_running = false;
        let mut failure: Option<anyhow::Error> = None;
        thread::scope(|scope| {
            let (send, receive) = mpsc::channel();
            let mut running = 0;
            loop {
                if failure.is_none() {
                    let ready: Vec<String> = self
                        .scheduler
                        .ready_to_reserve()
                        .into_iter()
                        .map(String::from)
                        .collect();
                    if ready.is_empty() && running == 0 && self.scheduler.has_ready_step() {
                        // A ready step exists but no admission slot can take
                        // it (unreconciled steps hold theirs, or the journal
                        // is full) and nothing is running that could free
                        // one. Settling here would silently strand the step
                        // as ready with no way to run it; fail loudly
                        // instead, persisting nothing new when this drive
                        // never wrote a running record.
                        failure = Some(anyhow::anyhow!(
                            "待核对步骤占满了本批次的并发槽位，无法继续验收；请新建批次重新验收"
                        ));
                    }
                    for node in ready {
                        let lease = match self.scheduler.next_attempt(&node) {
                            Ok(attempt) => Lease {
                                attempt,
                                node,
                                token: id(),
                            },
                            Err(error) => {
                                failure = Some(error);
                                break;
                            }
                        };
                        if let Err(error) = self.apply(Change::Reserve {
                            lease: lease.clone(),
                        }) {
                            failure = Some(error);
                            break;
                        }
                        if let Err(error) =
                            save(self, "running", Some((&lease, "reserved", String::new())))
                        {
                            // The worker never started, so this lease is not
                            // an unknown result: roll it back to pending
                            // instead of letting the settle below mark it
                            // unreconciled. If the rollback itself cannot be
                            // recorded, the lease stays running and the
                            // settle treats it as unknown, as before.
                            failure = Some(
                                match self.apply(Change::ReserveRolledBack {
                                    lease: lease.clone(),
                                }) {
                                    Ok(()) => error,
                                    Err(rollback_error) => anyhow::anyhow!(
                                        "{error}；回滚未启动的验收预留也失败：{rollback_error}"
                                    ),
                                },
                            );
                            break;
                        }
                        persisted_running = true;
                        let reply = send.clone();
                        scope.spawn(move || {
                            let result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    worker(&lease)
                                }));
                            let _ = reply.send((lease, result));
                        });
                        running += 1;
                    }
                }
                if running == 0 {
                    break;
                }
                // Drain every started worker even after a failure, so a
                // confirmed result is kept instead of being thrown away.
                let (lease, result) = match receive.recv() {
                    Ok(received) => received,
                    Err(error) => {
                        if failure.is_none() {
                            failure = Some(error.into());
                        }
                        break;
                    }
                };
                running -= 1;
                let (outcome, status, reason) = match result {
                    Ok(Ok(true)) => (Outcome::Succeeded, "passed", String::new()),
                    Ok(Ok(false)) => (Outcome::Failed, "failed", "验收未通过或已停止".to_owned()),
                    Ok(Err(error)) => (Outcome::Failed, "failed", error.to_string()),
                    Err(_) => {
                        // Unknown result: leave the lease running in the
                        // journal so the interrupted settle marks it
                        // unreconciled instead of failed.
                        if failure.is_none() {
                            failure = Some(anyhow::anyhow!("验收线程异常，结果待核对"));
                        }
                        continue;
                    }
                };
                let finished = self
                    .apply(Change::Finish {
                        lease: lease.clone(),
                        outcome,
                    })
                    .and_then(|()| save(self, "running", Some((&lease, status, reason))));
                if let Err(error) = finished {
                    if failure.is_none() {
                        failure = Some(error);
                    }
                }
            }
        });
        let Some(error) = failure else {
            return match save(self, "settled", None) {
                Ok(()) => Ok(self.snapshot("settled".into())),
                Err(error) => Err(self.interrupt(save, persisted_running, error)),
            };
        };
        Err(self.interrupt(save, persisted_running, error))
    }

    // Persist the settle for a batch already recorded as running, then
    // surface the original failure. The phase follows what is actually
    // known, not which write failed: a step whose result is unknown (still
    // running here, or already unreconciled) settles as interrupted, while
    // a batch whose every result is confirmed settles as settled even when
    // the failure was the settled write itself, so a confirmed failed step
    // keeps its manual retry instead of being blocked by one transient
    // write failure. If the settle write also fails, say so loudly; the
    // read side still presents the stale running record as interrupted
    // while no executor is alive (see `verification_batch`).
    fn interrupt<S>(
        &mut self,
        save: &mut S,
        persisted_running: bool,
        error: anyhow::Error,
    ) -> anyhow::Error
    where
        S: FnMut(&Batch, &str, Option<(&Lease, &str, String)>) -> Result<()>,
    {
        if !persisted_running {
            return error;
        }
        if self.scheduler.has_running_lease() {
            if let Err(apply_error) = self.apply(Change::Restarted) {
                return anyhow::anyhow!(
                    "批量验收已中断，未自动重跑：{error}；标记待核对状态也失败：{apply_error}"
                );
            }
        }
        let (phase, label) = if self.scheduler.has_unreconciled_lease() {
            ("interrupted", "中断")
        } else {
            ("settled", "结算")
        };
        match save(self, phase, None) {
            Ok(()) if phase == "interrupted" => {
                anyhow::anyhow!("批量验收已中断，未自动重跑：{error}")
            }
            Ok(()) => anyhow::anyhow!("批量验收已停止，未自动重跑：{error}；已确认结果已保存"),
            Err(save_error) => anyhow::anyhow!(
                "批量验收已停止，未自动重跑：{error}；保存{label}状态也失败，结果待核对：{save_error}"
            ),
        }
    }
}

// Marks a live executor for the read side. Cleared on drop, including when
// the executor unwinds, so a stale persisted `running` record is never
// mistaken for work still in progress in this process.
struct Executing<'a>(&'a AtomicBool);

impl<'a> Executing<'a> {
    fn new(flag: &'a AtomicBool) -> Self {
        flag.store(true, Ordering::SeqCst);
        Self(flag)
    }
}

impl Drop for Executing<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

// The batch mutex guards no data: batch state lives in the persisted
// journal, which each run loads or replaces, and the executing flag above
// is cleared on unwind. A panic while holding it therefore leaves nothing
// inconsistent behind, so a poisoned lock is recovered instead of being
// misreported as a batch still running for the rest of the process. Only
// WouldBlock means another executor actually holds the lock. The poison
// flag itself is never cleared, so every later acquisition recovers the
// same way.
fn lock_verification_batch(mutex: &Mutex<()>) -> Result<MutexGuard<'_, ()>> {
    match mutex.try_lock() {
        Ok(guard) => Ok(guard),
        Err(TryLockError::WouldBlock) => Err(anyhow::anyhow!("已有批量验收在运行")),
        Err(TryLockError::Poisoned(poisoned)) => Ok(poisoned.into_inner()),
    }
}

impl Core {
    pub fn verification_batch(&self) -> Result<Option<VerificationBatch>> {
        Ok(Batch::load(self)?.map(|(mut batch, phase)| {
            // The executor normally settles an abnormal exit as interrupted
            // before returning; if even that write failed, the stale
            // running record is presented as interrupted (see
            // `normalize_stale_running`) so the page can offer a retry or
            // a new batch without a restart. A record left by a previous
            // process is settled at startup in lib.rs.
            let phase = batch.normalize_stale_running(
                phase,
                self.verification_batch_executing.load(Ordering::SeqCst),
            );
            batch.snapshot(phase)
        }))
    }

    pub fn run_verification_batch(
        self: &Arc<Self>,
        mut nodes: Vec<TaskGraphNode>,
        parallel: usize,
    ) -> Result<VerificationBatch> {
        let _guard = lock_verification_batch(&self.verification_batch)?;
        ensure!(
            (2..=5).contains(&nodes.len()) && (1..=3).contains(&parallel),
            "请选择 2–5 个工作树，并发上限为 1–3"
        );
        // Node titles are copied from task titles, which have no length cap;
        // the batch itself only looks steps up by id. Cap the copies here so
        // a long-titled task is not permanently barred from batch
        // verification. The persisted journal then also stays within the
        // title limit that restore revalidates.
        for node in &mut nodes {
            node.normalize_title();
        }
        let scheduler = Scheduler::new(nodes, parallel)?;
        let repo = self.task(&scheduler.plan()[0].id)?.repo;
        let hash = self.repo(&repo)?.trusted.context("仓库未信任")?;
        let _executing = Executing::new(&self.verification_batch_executing);
        Batch {
            run: id(),
            repo,
            hash,
            scheduler,
        }
        .execute(self)
    }

    /// Nodes a retry of `node` may dispatch, in plan order: the retried
    /// node plus every still-pending node that becomes reachable once it
    /// succeeds (downstream dependents and any other pending node the
    /// executor would also pick up). Approval details list exactly these
    /// nodes' commands so retry approval is not blind to downstream work
    /// (issue #466). Validates the same run/revision/node state the retry
    /// itself requires, without persisting anything.
    pub(crate) fn verification_batch_retry_nodes(
        &self,
        run: &str,
        revision: u64,
        node: &str,
    ) -> Result<Vec<String>> {
        let (mut batch, phase) = Batch::load(self)?.context("找不到验收批次")?;
        // Same stale-running normalization as the read side, so the
        // approval precheck accepts exactly the interrupted state and
        // revision the user was shown (issue #507). A live executor keeps
        // phase `running` and is refused below.
        let phase = batch.normalize_stale_running(
            phase,
            self.verification_batch_executing.load(Ordering::SeqCst),
        );
        ensure!(
            (phase == "settled" || phase == "interrupted")
                && batch.run == run
                && batch.scheduler.next_seq() == revision,
            "批次已变化或正在运行，不能重试"
        );
        ensure!(
            batch.scheduler.admission_slots() > 0,
            "待核对步骤占满了本批次的并发槽位，无法重试；请新建批次重新验收"
        );
        batch.apply(Change::Retry {
            node: node.to_owned(),
        })?;
        Ok(batch
            .dispatchable_nodes()
            .into_iter()
            .map(str::to_owned)
            .collect())
    }

    pub fn retry_verification_batch(
        self: &Arc<Self>,
        run: &str,
        revision: u64,
        node: String,
    ) -> Result<VerificationBatch> {
        let _guard = lock_verification_batch(&self.verification_batch)?;
        let (mut batch, phase) = Batch::load(self)?.context("找不到验收批次")?;
        // Holding the batch lock already excludes a live executor in this
        // process; normalize a stale running record (settle write failed
        // after the executor returned) the same way the read side
        // presented it, so its confirmed failures stay retryable in this
        // process instead of only after a restart (issue #507). The
        // `Restarted` marker applied here reaches disk with the retry's
        // first save.
        let phase = batch.normalize_stale_running(
            phase,
            self.verification_batch_executing.load(Ordering::SeqCst),
        );
        // A confirmed failed step stays manually retryable even when the
        // batch settled as interrupted because another step's result is
        // unknown: `Change::Retry` only accepts a failed step, the revision
        // check pins the state the user saw, and dispatchable-node
        // selection never re-runs an unreconciled step or its dependents.
        ensure!(
            (phase == "settled" || phase == "interrupted")
                && batch.run == run
                && batch.scheduler.next_seq() == revision,
            "批次已变化或正在运行，不能重试"
        );
        // An unreconciled step keeps occupying its admission slot, so at
        // parallel=1 a retry could never dispatch: applying `Retry` anyway
        // would consume the confirmed failure into a ready step with no
        // recovery path in this batch, while reporting success. Refuse
        // before applying anything, leaving the failed step and revision
        // untouched so the state the user saw stays retryable in a new
        // batch.
        ensure!(
            batch.scheduler.admission_slots() > 0,
            "待核对步骤占满了本批次的并发槽位，无法重试；请新建批次重新验收"
        );
        batch.apply(Change::Retry { node })?;
        let _executing = Executing::new(&self.verification_batch_executing);
        batch.execute(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    // a -> b, plus independent c. With parallel=2, a and c are reserved first.
    fn batch() -> Batch {
        let plan: Vec<TaskGraphNode> = serde_json::from_value(json!([
            {"id":"a","title":"a","role":"","dependsOn":[]},
            {"id":"b","title":"b","role":"","dependsOn":["a"]},
            {"id":"c","title":"c","role":"","dependsOn":[]}
        ]))
        .unwrap();
        Batch {
            run: "run".into(),
            repo: "repo".into(),
            hash: "hash".into(),
            scheduler: Scheduler::new(plan, 2).unwrap(),
        }
    }

    type Saves = Rc<RefCell<Vec<(String, Option<(String, String)>, Vec<(String, Status)>)>>>;

    #[allow(clippy::type_complexity)]
    fn recording(
        saves: &Saves,
    ) -> impl FnMut(&Batch, &str, Option<(&Lease, &str, String)>) -> Result<()> {
        let saves = saves.clone();
        move |batch, phase, event| {
            saves.borrow_mut().push((
                phase.to_owned(),
                event.map(|(lease, status, _)| (lease.node.clone(), status.to_owned())),
                batch.snapshot(phase.to_owned()).steps,
            ));
            Ok(())
        }
    }

    fn reserved(saves: &Saves) -> Vec<String> {
        let mut nodes: Vec<String> = saves
            .borrow()
            .iter()
            .filter_map(|(_, event, _)| event.clone())
            .filter(|(_, status)| status == "reserved")
            .map(|(node, _)| node)
            .collect();
        nodes.sort();
        nodes
    }

    fn steps(saves: &Saves) -> Vec<(String, Status)> {
        saves.borrow().last().unwrap().2.clone()
    }

    fn lease(node: &str) -> Lease {
        Lease {
            node: node.into(),
            attempt: 1,
            token: format!("lease-{node}"),
        }
    }

    fn finish(batch: &mut Batch, node: &str, outcome: Outcome) -> Result<()> {
        batch.apply(Change::Reserve { lease: lease(node) })?;
        batch.apply(Change::Finish {
            lease: lease(node),
            outcome,
        })
    }

    #[test]
    fn precheck_only_covers_nodes_that_may_still_dispatch() -> Result<()> {
        // Fresh batch: every node may still run.
        assert_eq!(batch().dispatchable_nodes(), ["a", "b", "c"]);

        // Retry after a succeeded: a never re-runs, so its availability
        // (archived, asleep, terminal open) must not block retrying c;
        // b became ready once a succeeded and is still checked.
        let mut retried = batch();
        finish(&mut retried, "a", Outcome::Succeeded)?;
        finish(&mut retried, "c", Outcome::Failed)?;
        retried.apply(Change::Retry { node: "c".into() })?;
        assert_eq!(retried.dispatchable_nodes(), ["b", "c"]);

        // An unretried failure and its blocked dependent cannot dispatch
        // during this run either; only the retried node is checked.
        let mut blocked = batch();
        finish(&mut blocked, "a", Outcome::Failed)?;
        finish(&mut blocked, "c", Outcome::Failed)?;
        blocked.apply(Change::Retry { node: "c".into() })?;
        assert_eq!(blocked.dispatchable_nodes(), ["c"]);

        // Unreconciled steps and their dependents are not re-run; the
        // independent ready step still is.
        let mut unreconciled = batch();
        unreconciled.apply(Change::Reserve { lease: lease("a") })?;
        unreconciled.apply(Change::Restarted)?;
        assert_eq!(unreconciled.dispatchable_nodes(), ["c"]);

        // A dependent awaiting a pre-existing running lease cannot dispatch
        // in this run; the independent ready step still can.
        let mut running = batch();
        running.apply(Change::Reserve { lease: lease("a") })?;
        assert_eq!(running.dispatchable_nodes(), ["c"]);
        Ok(())
    }

    #[test]
    fn retry_nodes_include_downstream_that_will_dispatch() -> Result<()> {
        // a -> b plus independent c: a failed, c already succeeded.
        // Retrying a may dispatch a and then its downstream b, but never
        // the succeeded c; the approval detail must list exactly a and b
        // (issue #466).
        let home = tempfile::tempdir()?;
        let core = Core::open(home.path().to_owned())?;
        let mut settled = batch();
        finish(&mut settled, "a", Outcome::Failed)?;
        finish(&mut settled, "c", Outcome::Succeeded)?;
        let revision = settled.scheduler.next_seq();
        settled.save(&core, "settled", None)?;
        assert_eq!(
            core.verification_batch_retry_nodes("run", revision, "a")?,
            ["a", "b"]
        );
        // A stale revision is refused before approval, not after it.
        assert!(core
            .verification_batch_retry_nodes("run", revision + 1, "a")
            .is_err());
        Ok(())
    }

    #[test]
    fn stale_running_retry_nodes_match_the_presented_interrupted_state() -> Result<()> {
        // Settle write failed after the executor returned: the record is
        // still stored as running, c's failure is confirmed, and a's
        // result is unknown. The read side presents interrupted with the
        // restart marker counted into the revision; the approval precheck
        // must accept that exact state instead of refusing it as running
        // (issue #507).
        let home = tempfile::tempdir()?;
        let core = Core::open(home.path().to_owned())?;
        let mut stale = batch();
        finish(&mut stale, "c", Outcome::Failed)?;
        stale.apply(Change::Reserve { lease: lease("a") })?;
        stale.save(&core, "running", None)?;
        let presented = core.verification_batch()?.unwrap();
        assert_eq!(presented.phase, "interrupted");
        assert_eq!(
            core.verification_batch_retry_nodes("run", presented.revision, "c")?,
            ["c"]
        );
        // The stored revision without the restart marker is not what the
        // user saw, and a live executor still refuses the retry.
        assert!(core
            .verification_batch_retry_nodes("run", presented.revision - 1, "c")
            .is_err());
        core.verification_batch_executing
            .store(true, Ordering::SeqCst);
        assert!(core
            .verification_batch_retry_nodes("run", presented.revision, "c")
            .is_err());
        core.verification_batch_executing
            .store(false, Ordering::SeqCst);

        // No running lease (every result confirmed, only the settled
        // write failed): the presented revision is the stored one, and
        // retrying the confirmed failure reaches its downstream step.
        let mut settled = batch();
        finish(&mut settled, "a", Outcome::Failed)?;
        finish(&mut settled, "c", Outcome::Succeeded)?;
        settled.save(&core, "running", None)?;
        let presented = core.verification_batch()?.unwrap();
        assert_eq!(presented.phase, "interrupted");
        assert_eq!(
            core.verification_batch_retry_nodes("run", presented.revision, "a")?,
            ["a", "b"]
        );
        Ok(())
    }

    #[test]
    fn worker_panic_settles_interrupted_and_keeps_confirmed_results() {
        let saves: Saves = Rc::default();
        let mut save = recording(&saves);
        let worker = |lease: &Lease| -> Result<bool> {
            if lease.node == "a" {
                panic!("worker boom");
            }
            Ok(true)
        };
        let error = batch().drive(&worker, &mut save).unwrap_err();
        assert!(error.to_string().contains("结果待核对"), "{error}");
        assert_eq!(saves.borrow().last().unwrap().0, "interrupted");
        assert_eq!(
            steps(&saves),
            [
                ("a".into(), Status::Unreconciled),
                ("b".into(), Status::Blocked),
                ("c".into(), Status::Succeeded),
            ]
        );
        // The dependent step was never reserved after the abnormal exit.
        assert_eq!(reserved(&saves), ["a", "c"]);
    }

    #[test]
    fn one_result_write_failure_settles_without_rerunning() {
        let saves: Saves = Rc::default();
        let recorded = saves.clone();
        let mut failed_once = false;
        let mut save = move |batch: &Batch,
                             phase: &str,
                             event: Option<(&Lease, &str, String)>|
              -> Result<()> {
            let passed = event
                .as_ref()
                .is_some_and(|(_, status, _)| *status == "passed");
            recorded.borrow_mut().push((
                phase.to_owned(),
                event.map(|(lease, status, _)| (lease.node.clone(), status.to_owned())),
                batch.snapshot(phase.to_owned()).steps,
            ));
            if !failed_once && passed {
                failed_once = true;
                return Err(anyhow::anyhow!("结果写入失败"));
            }
            Ok(())
        };
        let worker = |_: &Lease| -> Result<bool> { Ok(true) };
        let error = batch().drive(&worker, &mut save).unwrap_err();
        assert!(error.to_string().contains("结果写入失败"), "{error}");
        // Every result is confirmed, so the batch settles as settled (a
        // confirmed failure would keep its manual retry), not interrupted.
        assert_eq!(saves.borrow().last().unwrap().0, "settled");
        // Both confirmed results are kept in the settle; the dependent
        // step was not started after the write failure.
        assert_eq!(
            steps(&saves),
            [
                ("a".into(), Status::Succeeded),
                ("b".into(), Status::Ready),
                ("c".into(), Status::Succeeded),
            ]
        );
        assert_eq!(reserved(&saves), ["a", "c"]);
    }

    #[test]
    fn unwritable_database_still_reports_the_interrupted_settle_failure() {
        let saves: Saves = Rc::default();
        let recorded = saves.clone();
        let mut save = move |batch: &Batch,
                             phase: &str,
                             event: Option<(&Lease, &str, String)>|
              -> Result<()> {
            let passed = event
                .as_ref()
                .is_some_and(|(_, status, _)| *status == "passed");
            recorded.borrow_mut().push((
                phase.to_owned(),
                event.map(|(lease, status, _)| (lease.node.clone(), status.to_owned())),
                batch.snapshot(phase.to_owned()).steps,
            ));
            if phase == "settled" || passed {
                return Err(anyhow::anyhow!("数据库不可写"));
            }
            Ok(())
        };
        let worker = |_: &Lease| -> Result<bool> { Ok(true) };
        let error = batch().drive(&worker, &mut save).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("保存结算状态也失败"), "{message}");
        assert!(message.contains("结果待核对"), "{message}");
        assert_eq!(saves.borrow().last().unwrap().0, "settled");
    }

    #[test]
    fn reserve_write_failure_rolls_back_the_unstarted_step_and_keeps_retry() -> Result<()> {
        let saves: Saves = Rc::default();
        let recorded = saves.clone();
        let mut save = move |batch: &Batch,
                             phase: &str,
                             event: Option<(&Lease, &str, String)>|
              -> Result<()> {
            // Persisting c's reservation fails, so its worker never starts.
            // The failed write records nothing, like a rolled-back
            // transaction.
            if event
                .as_ref()
                .is_some_and(|(lease, status, _)| lease.node == "c" && *status == "reserved")
            {
                return Err(anyhow::anyhow!("预留写入失败"));
            }
            recorded.borrow_mut().push((
                phase.to_owned(),
                event.map(|(lease, status, _)| (lease.node.clone(), status.to_owned())),
                batch.snapshot(phase.to_owned()).steps,
            ));
            Ok(())
        };
        let worker = |lease: &Lease| -> Result<bool> { Ok(lease.node != "a") };
        let mut batch = batch();
        let error = batch.drive(&worker, &mut save).unwrap_err();
        assert!(error.to_string().contains("预留写入失败"), "{error}");
        // a's confirmed failure is kept and c is ready again, not
        // unreconciled: it never ran. With no unknown result the batch
        // settles as settled.
        assert_eq!(saves.borrow().last().unwrap().0, "settled");
        assert_eq!(
            steps(&saves),
            [
                ("a".into(), Status::Failed),
                ("b".into(), Status::Blocked),
                ("c".into(), Status::Ready),
            ]
        );
        assert_eq!(reserved(&saves), ["a"]);
        // The confirmed failure is still manually retryable, and the
        // rolled-back step runs in the same retry.
        batch.apply(Change::Retry { node: "a".into() })?;
        let saves: Saves = Rc::default();
        let mut save = recording(&saves);
        let worker = |_: &Lease| -> Result<bool> { Ok(true) };
        let done = batch.drive(&worker, &mut save)?;
        assert_eq!(done.phase, "settled");
        assert!(done
            .steps
            .iter()
            .all(|(_, status)| *status == Status::Succeeded));
        Ok(())
    }

    #[test]
    fn settled_write_failure_retries_the_settled_write_and_keeps_retry() -> Result<()> {
        let saves: Saves = Rc::default();
        let recorded = saves.clone();
        let mut failed_once = false;
        let mut save = move |batch: &Batch,
                             phase: &str,
                             event: Option<(&Lease, &str, String)>|
              -> Result<()> {
            recorded.borrow_mut().push((
                phase.to_owned(),
                event.map(|(lease, status, _)| (lease.node.clone(), status.to_owned())),
                batch.snapshot(phase.to_owned()).steps,
            ));
            if !failed_once && phase == "settled" {
                failed_once = true;
                return Err(anyhow::anyhow!("结算写入失败"));
            }
            Ok(())
        };
        let worker = |lease: &Lease| -> Result<bool> { Ok(lease.node != "a") };
        let mut batch = batch();
        let error = batch.drive(&worker, &mut save).unwrap_err();
        assert!(error.to_string().contains("结算写入失败"), "{error}");
        // Every step already confirmed its result when the settled write
        // failed, so the settle retries writing settled instead of marking
        // the batch interrupted.
        assert_eq!(
            saves
                .borrow()
                .iter()
                .filter(|(phase, _, _)| phase == "settled")
                .count(),
            2
        );
        assert_eq!(saves.borrow().last().unwrap().0, "settled");
        assert_eq!(
            steps(&saves),
            [
                ("a".into(), Status::Failed),
                ("b".into(), Status::Blocked),
                ("c".into(), Status::Succeeded),
            ]
        );
        // The confirmed failure kept its manual retry.
        batch.apply(Change::Retry { node: "a".into() })?;
        let saves: Saves = Rc::default();
        let mut save = recording(&saves);
        let worker = |_: &Lease| -> Result<bool> { Ok(true) };
        let done = batch.drive(&worker, &mut save)?;
        assert_eq!(done.phase, "settled");
        assert!(done
            .steps
            .iter()
            .all(|(_, status)| *status == Status::Succeeded));
        Ok(())
    }

    #[test]
    fn ready_step_starved_by_unreconciled_slot_fails_loudly_without_persisting() -> Result<()> {
        // parallel=1: c's failure is confirmed, then a is reserved and the
        // process dies, leaving a unreconciled holding the only slot.
        let plan: Vec<TaskGraphNode> = serde_json::from_value(json!([
            {"id":"a","title":"a","role":"","dependsOn":[]},
            {"id":"b","title":"b","role":"","dependsOn":["a"]},
            {"id":"c","title":"c","role":"","dependsOn":[]}
        ]))
        .unwrap();
        let mut batch = Batch {
            run: "run".into(),
            repo: "repo".into(),
            hash: "hash".into(),
            scheduler: Scheduler::new(plan, 1).unwrap(),
        };
        finish(&mut batch, "c", Outcome::Failed)?;
        batch.apply(Change::Reserve { lease: lease("a") })?;
        batch.apply(Change::Restarted)?;
        batch.apply(Change::Retry { node: "c".into() })?;
        let saves: Saves = Rc::default();
        let mut save = recording(&saves);
        let worker = |_: &Lease| -> Result<bool> { panic!("starved step must not dispatch") };
        let error = batch.drive(&worker, &mut save).unwrap_err();
        assert!(error.to_string().contains("占满"), "{error}");
        // Nothing was persisted, so the stored record still shows c as the
        // confirmed failure instead of a stranded ready step.
        assert!(saves.borrow().is_empty());
        Ok(())
    }

    #[test]
    fn stale_running_record_reads_as_interrupted_until_an_executor_is_live() -> Result<()> {
        let home = tempfile::tempdir()?;
        let core = Core::open(home.path().into())?;
        let mut stale = batch();
        stale.apply(Change::Reserve {
            lease: Lease {
                node: "a".into(),
                attempt: 1,
                token: "lease-a".into(),
            },
        })?;
        core.db()?.execute(
            "INSERT INTO verification_batch(singleton,run_id,repo_id,config_hash,phase,journal)
             VALUES(1,'run','repo','hash','running',?1)",
            params![stale.scheduler.checkpoint()?],
        )?;
        // No executor in this process: not busy, unknown step unreconciled.
        let read = core.verification_batch()?.unwrap();
        assert_eq!(read.phase, "interrupted");
        assert_eq!(
            read.steps,
            [
                ("a".into(), Status::Unreconciled),
                ("b".into(), Status::Blocked),
                ("c".into(), Status::Ready),
            ]
        );
        // A live executor keeps the running presentation.
        core.verification_batch_executing
            .store(true, Ordering::SeqCst);
        let live = core.verification_batch()?.unwrap();
        assert_eq!(live.phase, "running");
        assert_eq!(live.steps[0].1, Status::Running);
        core.verification_batch_executing
            .store(false, Ordering::SeqCst);
        drop(core);
        // Restart recovery settles the same record without re-running a step,
        // presenting the same revision the stale read already showed.
        let core = Core::open(home.path().into())?;
        let recovered = core.verification_batch()?.unwrap();
        assert_eq!(recovered.phase, "interrupted");
        assert_eq!(recovered.steps, read.steps);
        assert_eq!(recovered.revision, read.revision);
        Ok(())
    }

    #[test]
    fn poisoned_batch_lock_recovers_instead_of_reporting_a_running_batch() {
        let mutex = Arc::new(Mutex::new(()));
        // A panic while holding the lock poisons it, as an executor panic
        // during execute() would.
        let held = mutex.clone();
        let panicked = thread::spawn(move || {
            let _guard = held.lock().unwrap();
            panic!("executor boom");
        })
        .join();
        assert!(panicked.is_err());
        assert!(mutex.is_poisoned());

        // Recovery acquires the lock; it does not claim a batch is running.
        let guard = lock_verification_batch(&mutex).unwrap();
        // While that recovered guard is held, a concurrent attempt still
        // gets the running-batch error.
        let error = lock_verification_batch(&mutex).unwrap_err();
        assert_eq!(error.to_string(), "已有批量验收在运行");
        drop(guard);
        // The poison flag is never cleared, so the next run recovers again
        // instead of failing for the rest of the process.
        drop(lock_verification_batch(&mutex).unwrap());
    }
}
