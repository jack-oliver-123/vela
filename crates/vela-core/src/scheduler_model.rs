//! Offline scheduling model. It cannot launch tasks, approve work or use a production database.
//!
//! A reservation is only bookkeeping. Its lease identifies an attempt, not a permission.
//! A caller must reconcile reservations against a trusted executor, which this model does not provide.
//! Lease tokens are unique only within this journal. A production adapter would also need a
//! persisted run namespace, transactional writes, and trustworthy receipts for external effects.
use crate::task_graph::{preview_task_graph, TaskGraphNode};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const JOURNAL_VERSION: u8 = 1;
const MAX_PARALLEL: usize = 16;
const MAX_EVENTS: usize = 4096;
// One recovery-only marker preserves compatibility with version-one journals
// that already used the full event budget while a lease was running.
const MAX_DURABLE_EVENTS: usize = MAX_EVENTS + 1;
// At these caps, validated IDs/tokens keep even the largest event below 320
// JSON bytes, and the bounded plan below 256 KiB. The recovery marker fits
// under the same byte limit even if the incoming checkpoint used JSON padding.
pub const MAX_JOURNAL_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lease {
    pub node: String,
    pub attempt: u32,
    pub token: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Change {
    Reserve { lease: Lease },
    // The caller proved the reserved attempt never started (for example,
    // persisting the reservation failed before dispatch), so the step goes
    // back to pending instead of unknown. The attempt number stays consumed:
    // the reservation was recorded, only its execution never happened.
    ReserveRolledBack { lease: Lease },
    Finish { lease: Lease, outcome: Outcome },
    Retry { node: String },
    Restarted,
    // A live adapter must supply independently confirmed evidence of the exact attempt's
    // result. Merely finding no process is not proof that no external work occurred.
    ReconcileFinished { lease: Lease, outcome: Outcome },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchedulerEvent {
    pub seq: u64,
    pub change: Change,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Apply {
    Applied,
    Duplicate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    AwaitingDependencies,
    Ready,
    Blocked,
    Running,
    Unreconciled,
    Failed,
    Succeeded,
}

#[derive(Clone, Debug)]
enum Phase {
    Pending,
    Running(Lease),
    Unreconciled(Lease),
    Failed,
    Succeeded,
}

#[derive(Clone, Debug)]
struct NodeState {
    attempt: u32,
    phase: Phase,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Journal {
    schema_version: u8,
    plan: Vec<TaskGraphNode>,
    max_parallel: usize,
    events: Vec<SchedulerEvent>,
}

pub struct Scheduler {
    journal: Journal,
    index: HashMap<String, usize>,
    topology: Vec<usize>,
    nodes: Vec<NodeState>,
    used_tokens: HashSet<String>,
}

impl Scheduler {
    pub fn new(plan: Vec<TaskGraphNode>, max_parallel: usize) -> Result<Self> {
        ensure!(
            (1..=MAX_PARALLEL).contains(&max_parallel),
            "最大并发必须为 1–{MAX_PARALLEL}"
        );
        let topology = preview_task_graph(&plan)?;
        let index: HashMap<_, _> = plan
            .iter()
            .enumerate()
            .map(|(idx, node)| (node.id.clone(), idx))
            .collect();
        let topology = topology
            .layers
            .into_iter()
            .flatten()
            .map(|id| index[&id])
            .collect();
        let nodes = vec![
            NodeState {
                attempt: 0,
                phase: Phase::Pending
            };
            plan.len()
        ];
        Ok(Self {
            journal: Journal {
                schema_version: JOURNAL_VERSION,
                plan,
                max_parallel,
                events: Vec::new(),
            },
            index,
            topology,
            nodes,
            used_tokens: HashSet::new(),
        })
    }

    pub fn next_seq(&self) -> u64 {
        self.journal.events.len() as u64 + 1
    }

    pub fn checkpoint(&self) -> Result<Vec<u8>> {
        let bytes = serde_json::to_vec(&self.journal)?;
        ensure!(bytes.len() <= MAX_JOURNAL_BYTES, "调度日志超出大小上限");
        Ok(bytes)
    }

    /// Revalidate durable data and fail closed before returning any reservable nodes.
    /// If reservations were active, the resulting journal includes a restart boundary;
    /// a future adapter must persist it before accepting additional work.
    pub fn restore(bytes: &[u8]) -> Result<Self> {
        let mut restored = Self::read_checkpoint(bytes)?;
        if restored.has_running_lease() {
            restored.apply_event(
                SchedulerEvent {
                    seq: restored.next_seq(),
                    change: Change::Restarted,
                },
                true,
            )?;
        }
        Ok(restored)
    }

    pub(crate) fn plan(&self) -> &[TaskGraphNode] {
        &self.journal.plan
    }

    pub(crate) fn next_attempt(&self, node: &str) -> Result<u32> {
        self.nodes[self.node(node)?]
            .attempt
            .checked_add(1)
            .context("尝试编号超限")
    }

    pub(crate) fn read_checkpoint(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= MAX_JOURNAL_BYTES, "调度日志超出大小上限");
        let journal: Journal = serde_json::from_slice(bytes)?;
        ensure!(
            journal.schema_version == JOURNAL_VERSION,
            "不支持的调度日志版本"
        );
        ensure!(
            journal.events.len() <= MAX_DURABLE_EVENTS,
            "调度日志事件过多"
        );
        let mut restored = Self::new(journal.plan, journal.max_parallel)?;
        for event in journal.events {
            // Durable history is canonical, unlike transient delivery which may duplicate.
            ensure!(event.seq == restored.next_seq(), "持久日志事件顺序无效");
            restored.apply_event(event, true)?;
        }
        Ok(restored)
    }

    pub fn status(&self, id: &str) -> Option<Status> {
        self.index
            .get(id)
            .map(|&position| self.statuses()[position])
    }

    // Each outstanding attempt needs one settling event (finish or reserve
    // rollback). New attempts need two events (reserve and settling), plus
    // one shared restart marker for all running work.
    pub(crate) fn admission_slots(&self) -> usize {
        let occupied = self.occupied();
        let remaining = MAX_EVENTS.saturating_sub(self.journal.events.len() + occupied + 1);
        (remaining / 2).min(self.journal.max_parallel.saturating_sub(occupied))
    }

    /// IDs that could be reserved next, bounded by execution and journal capacity.
    pub fn ready_to_reserve(&self) -> Vec<&str> {
        let slots = self.admission_slots();
        self.journal
            .plan
            .iter()
            .zip(self.statuses())
            .filter_map(|(node, status)| (status == Status::Ready).then_some(node.id.as_str()))
            .take(slots)
            .collect()
    }

    pub fn apply(&mut self, event: SchedulerEvent) -> Result<Apply> {
        self.apply_event(event, false)
    }

    fn apply_event(&mut self, event: SchedulerEvent, recovering: bool) -> Result<Apply> {
        let next = self.next_seq();
        if (1..next).contains(&event.seq) && self.journal.events[(event.seq - 1) as usize] == event
        {
            return Ok(Apply::Duplicate);
        }
        ensure!(event.seq == next, "调度事件过期或不连续");
        let count = self.journal.events.len();
        let recovery_marker = recovering
            && count == MAX_EVENTS
            && matches!(&event.change, Change::Restarted)
            && self.has_running_lease();
        ensure!(count < MAX_EVENTS || recovery_marker, "调度日志事件过多");
        match &event.change {
            Change::Reserve { lease } => {
                let idx = self.node(&lease.node)?;
                ensure!(self.statuses()[idx] == Status::Ready, "步骤还不能开始");
                ensure!(self.occupied() < self.journal.max_parallel, "调度并发已满");
                ensure!(
                    self.nodes[idx].attempt.checked_add(1) == Some(lease.attempt),
                    "尝试编号不匹配"
                );
                ensure!(
                    (1..=64).contains(&lease.token.len())
                        && lease
                            .token
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                        && !self.used_tokens.contains(&lease.token),
                    "关联令牌无效或已使用"
                );
                // Existing v1 histories may predate the admission rules.
                ensure!(
                    recovering || self.admission_slots() > 0,
                    "调度日志剩余空间不足"
                );
                let state = &mut self.nodes[idx];
                state.attempt = lease.attempt;
                state.phase = Phase::Running(lease.clone());
                self.used_tokens.insert(lease.token.clone());
            }
            Change::ReserveRolledBack { lease } => {
                let idx = self.node(&lease.node)?;
                let state = &mut self.nodes[idx];
                ensure!(
                    matches!(&state.phase, Phase::Running(active) if active == lease),
                    "未找到匹配的运行中尝试"
                );
                state.phase = Phase::Pending;
            }
            Change::Finish { lease, outcome } => {
                let idx = self.node(&lease.node)?;
                let state = &mut self.nodes[idx];
                ensure!(
                    matches!(&state.phase, Phase::Running(active) if active == lease),
                    "未找到匹配的运行中尝试"
                );
                state.phase = match outcome {
                    Outcome::Succeeded => Phase::Succeeded,
                    Outcome::Failed => Phase::Failed,
                };
            }
            Change::Retry { node } => {
                let idx = self.node(node)?;
                ensure!(
                    matches!(self.nodes[idx].phase, Phase::Failed),
                    "仅失败步骤可以显式重试"
                );
                ensure!(
                    recovering || count + self.occupied() + 4 <= MAX_EVENTS,
                    "调度日志不足以重试并记录结果"
                );
                self.nodes[idx].phase = Phase::Pending;
            }
            Change::Restarted => {
                ensure!(recovering || self.has_running_lease(), "无需记录重复重启");
                for state in &mut self.nodes {
                    if let Phase::Running(lease) = &state.phase {
                        state.phase = Phase::Unreconciled(lease.clone());
                    }
                }
            }
            Change::ReconcileFinished { lease, outcome } => {
                let idx = self.node(&lease.node)?;
                let state = &mut self.nodes[idx];
                ensure!(
                    matches!(&state.phase, Phase::Unreconciled(active) if active == lease),
                    "未找到匹配的待对账尝试"
                );
                state.phase = match outcome {
                    Outcome::Succeeded => Phase::Succeeded,
                    Outcome::Failed => Phase::Failed,
                };
            }
        }
        self.journal.events.push(event);
        Ok(Apply::Applied)
    }

    pub(crate) fn has_running_lease(&self) -> bool {
        self.nodes
            .iter()
            .any(|node| matches!(node.phase, Phase::Running(_)))
    }

    pub(crate) fn has_ready_step(&self) -> bool {
        self.statuses().contains(&Status::Ready)
    }

    pub(crate) fn has_unreconciled_lease(&self) -> bool {
        self.nodes
            .iter()
            .any(|node| matches!(node.phase, Phase::Unreconciled(_)))
    }

    fn node(&self, id: &str) -> Result<usize> {
        self.index
            .get(id)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("步骤不存在"))
    }

    fn occupied(&self) -> usize {
        self.nodes
            .iter()
            .filter(|node| matches!(node.phase, Phase::Running(_) | Phase::Unreconciled(_)))
            .count()
    }

    fn statuses(&self) -> Vec<Status> {
        let mut result = vec![Status::AwaitingDependencies; self.nodes.len()];
        for &idx in &self.topology {
            result[idx] = match self.nodes[idx].phase {
                Phase::Running(_) => Status::Running,
                Phase::Unreconciled(_) => Status::Unreconciled,
                Phase::Failed => Status::Failed,
                Phase::Succeeded => Status::Succeeded,
                Phase::Pending => {
                    let mut parents = self.journal.plan[idx]
                        .depends_on
                        .iter()
                        .map(|parent| result[self.index[parent]]);
                    if parents.clone().any(|status| {
                        matches!(
                            status,
                            Status::Blocked | Status::Failed | Status::Unreconciled
                        )
                    }) {
                        Status::Blocked
                    } else if parents.all(|status| status == Status::Succeeded) {
                        Status::Ready
                    } else {
                        Status::AwaitingDependencies
                    }
                }
            };
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{params, Connection};
    use serde_json::{json, Value};

    fn plan_with_edges(edges: &[(&str, &[&str])]) -> Vec<TaskGraphNode> {
        serde_json::from_value(Value::Array(
            edges
                .iter()
                .map(|(id, depends_on)| {
                    json!({
                        "id": id,
                        "title": id,
                        "role": "",
                        "dependsOn": depends_on
                    })
                })
                .collect(),
        ))
        .unwrap()
    }

    fn diamond(capacity: usize) -> Scheduler {
        Scheduler::new(
            plan_with_edges(&[
                ("seed", &[]),
                ("left", &["seed"]),
                ("right", &["seed"]),
                ("merge", &["left", "right"]),
                ("final", &["merge"]),
                ("independent", &[]),
            ]),
            capacity,
        )
        .unwrap()
    }

    fn apply(scheduler: &mut Scheduler, change: Change) -> SchedulerEvent {
        let event = SchedulerEvent {
            seq: scheduler.next_seq(),
            change,
        };
        assert_eq!(scheduler.apply(event.clone()).unwrap(), Apply::Applied);
        event
    }

    fn reserve(scheduler: &mut Scheduler, node: &str, attempt: u32) -> Lease {
        let lease = Lease {
            node: node.into(),
            attempt,
            token: format!("{node}-{attempt}"),
        };
        apply(
            scheduler,
            Change::Reserve {
                lease: lease.clone(),
            },
        );
        lease
    }

    fn finish(scheduler: &mut Scheduler, lease: Lease, outcome: Outcome) -> SchedulerEvent {
        apply(scheduler, Change::Finish { lease, outcome })
    }

    fn reject(scheduler: &mut Scheduler, change: Change) {
        let before = scheduler.checkpoint().unwrap();
        let next = scheduler.next_seq();
        assert!(scheduler
            .apply(SchedulerEvent { seq: next, change })
            .is_err());
        assert_eq!(scheduler.checkpoint().unwrap(), before);
    }

    fn near_limit() -> Scheduler {
        let mut scheduler = diamond(2);
        for attempt in 1..(MAX_EVENTS as u32 / 3) {
            let lease = reserve(&mut scheduler, "seed", attempt);
            finish(&mut scheduler, lease, Outcome::Failed);
            apply(
                &mut scheduler,
                Change::Retry {
                    node: "seed".into(),
                },
            );
        }
        scheduler
    }

    #[test]
    fn admission_retains_space_for_restart_and_settlement() {
        let mut scheduler = near_limit();
        assert_eq!(scheduler.ready_to_reserve(), ["seed"]);
        let lease = reserve(&mut scheduler, "seed", MAX_EVENTS as u32 / 3);
        assert!(scheduler.ready_to_reserve().is_empty());
        reject(
            &mut scheduler,
            Change::Reserve {
                lease: Lease {
                    node: "independent".into(),
                    attempt: 1,
                    token: "other".into(),
                },
            },
        );
        let mut restored = Scheduler::restore(&scheduler.checkpoint().unwrap()).unwrap();
        reject(&mut restored, Change::Restarted);
        apply(
            &mut restored,
            Change::ReconcileFinished {
                lease,
                outcome: Outcome::Failed,
            },
        );
        reject(
            &mut restored,
            Change::Retry {
                node: "seed".into(),
            },
        );
        assert_eq!(restored.status("seed"), Some(Status::Failed));
        assert!(restored.ready_to_reserve().is_empty());
    }

    #[test]
    fn full_legacy_journal_restores_active_lease_once_without_authorizing_new_work() {
        let mut scheduler = near_limit();
        let previous = reserve(&mut scheduler, "seed", MAX_EVENTS as u32 / 3);
        finish(&mut scheduler, previous, Outcome::Failed);
        let lease = Lease {
            node: "seed".into(),
            attempt: MAX_EVENTS as u32 / 3 + 1,
            token: "legacy".into(),
        };
        // Replay the two events an older writer could still append.
        for change in [
            Change::Retry {
                node: "seed".into(),
            },
            Change::Reserve {
                lease: lease.clone(),
            },
        ] {
            scheduler
                .apply_event(
                    SchedulerEvent {
                        seq: scheduler.next_seq(),
                        change,
                    },
                    true,
                )
                .unwrap();
        }
        assert_eq!(scheduler.journal.events.len(), MAX_EVENTS);
        assert!(scheduler.ready_to_reserve().is_empty());
        reject(&mut scheduler, Change::Restarted);
        let legacy = scheduler.checkpoint().unwrap();
        let mut restored = Scheduler::restore(&legacy).unwrap();
        assert_eq!(restored.status("seed"), Some(Status::Unreconciled));
        assert_eq!(restored.status("left"), Some(Status::Blocked));
        assert_eq!(restored.status("independent"), Some(Status::Ready));
        assert!(restored.ready_to_reserve().is_empty());
        assert_eq!(restored.journal.events.len(), MAX_EVENTS + 1);
        reject(
            &mut restored,
            Change::ReconcileFinished {
                lease,
                outcome: Outcome::Succeeded,
            },
        );

        let durable = restored.checkpoint().unwrap();
        assert_eq!(
            Scheduler::restore(&durable).unwrap().checkpoint().unwrap(),
            durable
        );

        let mut bad: Journal = serde_json::from_slice(&durable).unwrap();
        bad.events.last_mut().unwrap().change = Change::Retry {
            node: "seed".into(),
        };
        assert!(Scheduler::restore(&serde_json::to_vec(&bad).unwrap()).is_err());
        bad.events.last_mut().unwrap().change = Change::Restarted;
        bad.events[MAX_EVENTS - 1].change = Change::Restarted;
        assert!(Scheduler::restore(&serde_json::to_vec(&bad).unwrap()).is_err());
        bad.events.push(SchedulerEvent {
            seq: MAX_EVENTS as u64 + 2,
            change: Change::Restarted,
        });
        assert!(Scheduler::restore(&serde_json::to_vec(&bad).unwrap()).is_err());
    }

    #[test]
    fn rolled_back_reserve_returns_to_pending_and_consumes_the_attempt() {
        let mut scheduler = diamond(2);
        let seed = reserve(&mut scheduler, "seed", 1);
        // Only the exact reserved lease can roll back.
        reject(
            &mut scheduler,
            Change::ReserveRolledBack {
                lease: Lease {
                    node: "seed".into(),
                    attempt: 1,
                    token: "other".into(),
                },
            },
        );
        apply(&mut scheduler, Change::ReserveRolledBack { lease: seed });
        assert_eq!(scheduler.status("seed"), Some(Status::Ready));
        assert_eq!(scheduler.ready_to_reserve(), ["seed", "independent"]);
        // The journal roundtrip keeps the step pending and the attempt
        // consumed, so the next reservation is attempt 2, never a replay
        // of the rolled-back attempt.
        let mut restored = Scheduler::restore(&scheduler.checkpoint().unwrap()).unwrap();
        assert_eq!(restored.status("seed"), Some(Status::Ready));
        let again = reserve(&mut restored, "seed", 2);
        finish(&mut restored, again.clone(), Outcome::Succeeded);
        // A finished attempt can no longer roll back.
        reject(&mut restored, Change::ReserveRolledBack { lease: again });
        assert_eq!(restored.status("seed"), Some(Status::Succeeded));
    }

    #[test]
    fn failure_does_not_block_an_independent_branch_and_merge_waits_for_retry() {
        let mut scheduler = diamond(2);
        assert_eq!(scheduler.ready_to_reserve(), ["seed", "independent"]);
        let seed = reserve(&mut scheduler, "seed", 1);
        let separate = reserve(&mut scheduler, "independent", 1);
        assert!(scheduler.ready_to_reserve().is_empty());
        finish(&mut scheduler, seed.clone(), Outcome::Succeeded);
        assert_eq!(scheduler.ready_to_reserve(), ["left"]);
        let left = reserve(&mut scheduler, "left", 1);
        finish(&mut scheduler, left.clone(), Outcome::Failed);
        assert_eq!(scheduler.status("merge"), Some(Status::Blocked));
        assert_eq!(scheduler.status("final"), Some(Status::Blocked));
        assert_eq!(scheduler.status("right"), Some(Status::Ready));
        let right = reserve(&mut scheduler, "right", 1);
        finish(&mut scheduler, right, Outcome::Succeeded);
        reject(
            &mut scheduler,
            Change::Retry {
                node: "seed".into(),
            },
        );
        reject(&mut scheduler, Change::Reserve { lease: seed });
        apply(
            &mut scheduler,
            Change::Retry {
                node: "left".into(),
            },
        );
        assert_eq!(
            scheduler.status("merge"),
            Some(Status::AwaitingDependencies)
        );
        let left_again = reserve(&mut scheduler, "left", 2);
        reject(
            &mut scheduler,
            Change::Finish {
                lease: left,
                outcome: Outcome::Succeeded,
            },
        );
        finish(&mut scheduler, left_again, Outcome::Succeeded);
        assert_eq!(scheduler.ready_to_reserve(), ["merge"]);
        assert_eq!(scheduler.status("independent"), Some(Status::Running));
        finish(&mut scheduler, separate, Outcome::Succeeded);
    }

    #[test]
    fn early_duplicate_out_of_order_and_wrong_attempt_acks_are_distinct() {
        let mut scheduler = diamond(1);
        let lease = Lease {
            node: "seed".into(),
            attempt: 1,
            token: "seed-1".into(),
        };
        let complete = Change::Finish {
            lease: lease.clone(),
            outcome: Outcome::Succeeded,
        };
        reject(&mut scheduler, complete.clone());
        assert!(scheduler
            .apply(SchedulerEvent {
                seq: 2,
                change: Change::Reserve {
                    lease: lease.clone()
                }
            })
            .is_err());
        let reservation = apply(
            &mut scheduler,
            Change::Reserve {
                lease: lease.clone(),
            },
        );
        assert_eq!(scheduler.apply(reservation).unwrap(), Apply::Duplicate);
        reject(
            &mut scheduler,
            Change::Finish {
                lease: Lease {
                    token: "wrong".into(),
                    ..lease.clone()
                },
                outcome: Outcome::Succeeded,
            },
        );
        reject(
            &mut scheduler,
            Change::Reserve {
                lease: Lease {
                    node: "independent".into(),
                    attempt: 1,
                    token: "other".into(),
                },
            },
        );
        let done = apply(&mut scheduler, complete.clone());
        assert_eq!(scheduler.apply(done.clone()).unwrap(), Apply::Duplicate);
        assert!(scheduler
            .apply(SchedulerEvent {
                seq: done.seq,
                change: Change::Restarted
            })
            .is_err());
        reject(&mut scheduler, complete);
        assert_eq!(scheduler.next_seq(), 3);
        assert_eq!(scheduler.status("seed"), Some(Status::Succeeded));
    }

    #[test]
    fn versioned_journal_survives_a_sqlite_transaction_and_reopen_without_relaunch() -> Result<()> {
        let mut scheduler = diamond(1);
        let seed = reserve(&mut scheduler, "seed", 1);
        finish(&mut scheduler, seed, Outcome::Succeeded);
        let lease = reserve(&mut scheduler, "left", 1);
        let path = tempfile::tempdir()?;
        let database_path = path.path().join("test-checkpoint.sqlite");
        {
            let mut database = Connection::open(&database_path)?;
            database.execute(
                "CREATE TABLE fixture_checkpoint (id INTEGER PRIMARY KEY, payload BLOB NOT NULL)",
                [],
            )?;
            let transaction = database.transaction()?;
            transaction.execute(
                "INSERT INTO fixture_checkpoint VALUES (1, ?1)",
                params![scheduler.checkpoint()?],
            )?;
            transaction.commit()?;
            let uncommitted = database.transaction()?;
            uncommitted.execute(
                "UPDATE fixture_checkpoint SET payload = 'simulated interruption' WHERE id = 1",
                [],
            )?;
        }
        let database = Connection::open(database_path)?;
        let bytes: Vec<u8> = database.query_row(
            "SELECT payload FROM fixture_checkpoint WHERE id = 1",
            [],
            |row| row.get(0),
        )?;
        let mut restored = Scheduler::restore(&bytes)?;
        assert_eq!(restored.status("seed"), Some(Status::Succeeded));
        assert_eq!(restored.status("left"), Some(Status::Unreconciled));
        assert_eq!(restored.status("merge"), Some(Status::Blocked));
        assert!(restored.ready_to_reserve().is_empty());
        reject(
            &mut restored,
            Change::Finish {
                lease: lease.clone(),
                outcome: Outcome::Succeeded,
            },
        );
        reject(
            &mut restored,
            Change::Retry {
                node: "left".into(),
            },
        );
        reject(
            &mut restored,
            Change::ReconcileFinished {
                lease: Lease {
                    attempt: 2,
                    ..lease.clone()
                },
                outcome: Outcome::Succeeded,
            },
        );
        reject(
            &mut restored,
            Change::ReconcileFinished {
                lease: Lease {
                    token: "wrong".into(),
                    ..lease.clone()
                },
                outcome: Outcome::Failed,
            },
        );
        let restarted_twice = Scheduler::restore(&restored.checkpoint()?)?;
        assert_eq!(restarted_twice.next_seq(), restored.next_seq());
        assert!(restarted_twice.ready_to_reserve().is_empty());
        apply(
            &mut restored,
            Change::ReconcileFinished {
                lease: lease.clone(),
                outcome: Outcome::Failed,
            },
        );
        let mut recovered_success = restarted_twice;
        apply(
            &mut recovered_success,
            Change::ReconcileFinished {
                lease,
                outcome: Outcome::Succeeded,
            },
        );
        assert_eq!(recovered_success.status("left"), Some(Status::Succeeded));
        reject(
            &mut recovered_success,
            Change::Retry {
                node: "left".into(),
            },
        );
        assert_eq!(restored.status("left"), Some(Status::Failed));
        assert_eq!(restored.ready_to_reserve(), ["right"]);
        apply(
            &mut restored,
            Change::Retry {
                node: "left".into(),
            },
        );
        assert_eq!(restored.ready_to_reserve(), ["left"]);
        reserve(&mut restored, "left", 2);
        Ok(())
    }

    #[test]
    fn malformed_unknown_duplicate_or_tampered_journal_fails_closed() {
        assert!(Scheduler::new(plan_with_edges(&[("a", &["b"]), ("b", &["a"])]), 1).is_err());
        assert!(Scheduler::new(plan_with_edges(&[]), 0).is_err());
        assert!(Scheduler::new(plan_with_edges(&[]), MAX_PARALLEL + 1).is_err());
        assert!(Scheduler::restore(b"{").is_err());
        assert!(Scheduler::restore(&vec![b' '; MAX_JOURNAL_BYTES + 1]).is_err());
        let mut scheduler = diamond(2);
        reserve(&mut scheduler, "seed", 1);
        let bytes = scheduler.checkpoint().unwrap();
        let original: Value = serde_json::from_slice(&bytes).unwrap();
        for (key, replacement) in [
            ("schemaVersion", json!(99)),
            ("maxParallel", json!(0)),
            (
                "events",
                json!([original["events"][0], original["events"][0]]),
            ),
            (
                "events",
                json!([{"seq": 2, "change": {"kind": "restarted"}}]),
            ),
            (
                "events",
                json!([{"seq": 1, "change": {"kind": "finish", "lease": {"node":"seed","attempt":1,"token":"seed-1"}, "outcome": "succeeded"}}]),
            ),
        ] {
            let mut corrupt = original.clone();
            corrupt[key] = replacement;
            assert!(
                Scheduler::restore(&serde_json::to_vec(&corrupt).unwrap()).is_err(),
                "{corrupt}"
            );
        }
    }
}
