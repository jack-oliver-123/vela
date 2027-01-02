//! 回合生命周期状态机 deep module（issue #239）。
//!
//! 独占「任务运行中的回合」：`Active` 占位与阶段（运行 / 审批挂起 /
//! 等待派发）、进入（`begin_turn`）、审批挂起与恢复、结算收尾
//! （`settle_turn` 及 MCP 待派发占位的两种结算）、取消通道
//! （`cancel_channel`）与取消路径（`interrupt_with_kind`）、正常完成
//! （`complete`）。prompt、验收（jobs::verify，批量验收经它）、审查
//! （delivery::review）、MCP 待审都是同一状态机的参与者：各自只提供
//! 工作与结算时要写的事件/状态，不再手工构造 `Active`、各自
//! `active.remove` + 写状态收尾。审批的策略与裁决语义仍在
//! approvals module（issue #236），本 module 只管回合阶段转换。
//!
//! 阶段转换：
//! - 进入：无占位 -> Running（`begin_turn`，工作 begin 失败则取消并
//!   落 READY_FOR_REVIEW，不留占位）；MCP 待审先占位为
//!   PendingApproval（带派发前状态 idle_state）。
//! - 审批挂起：Running -> PendingApproval（`Active::suspend`），
//!   裁决后 `Active::resume` 回 Running；MCP 占位批准后转
//!   AwaitingDispatch，拒绝/超时直接结算移除。
//! - 结算：Running/PendingApproval -> 无占位。`settle_turn` 只结算
//!   当前回合（turn 不符或已结算为 no-op，重复结算幂等）；结算闭包
//!   在占位锁内执行，与旧收尾代码同序（先移除占位，再写事件/状态），
//!   防止新回合在状态落库前进入被覆盖。
//! - 取消：`interrupt_with_kind` 在事务内结算审批/队列/插话并落状态，
//!   再移除占位、取消工作；取消通道的信号为闩锁式，重复检查不丢失。

use super::{append, approvals, id, jobs, kernel, queue, transition, workspace, Core};
use anyhow::{ensure, Context, Result};
use rusqlite::Connection;
use serde_json::json;
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{mpsc, Arc, Mutex, MutexGuard},
    time::Duration,
};

/// 回合阶段。`idle_state` 有值表示这是 MCP 待派发占位而非真正在跑的
/// 回合；`pending` 有值表示正挂起等待审批裁决。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TurnPhase {
    /// 回合正在运行（可再挂起审批）。
    Running,
    /// 已挂起等待审批：运行回合的工具审批，或 MCP 派发前审批。
    PendingApproval,
    /// MCP 派发已批准、等待派发线程把占位换成真正的运行回合。
    AwaitingDispatch,
}

#[derive(Default)]
pub(crate) struct Active {
    pub(crate) skills: BTreeMap<String, String>,
    pub(crate) kernel_tool: Option<(String, std::time::Instant)>,
    pub(crate) skill_disclosed: BTreeSet<String>,
    pub(crate) skill_monitor: bool,
    pub(crate) pending_skill: Option<String>,
    pub(crate) memory_warned: [bool; 2],
    pub(crate) idle_state: Option<String>,
    pub(crate) retry: Option<String>,
    pub(crate) turn: String,
    pub(crate) started_at: Option<i64>,
    pub(crate) mcp: Option<Arc<Mutex<std::process::Child>>>,
    pub(crate) steering: Vec<(String, String)>,
    pub(crate) step_steering: bool,
    pub(crate) work: Option<Box<dyn jobs::Work>>,
    pub(crate) pending: Option<approvals::Pending>,
    /// prompt 类派发回合（prompt/MCP 派发/修复回喂）：Bot 停用/
    /// 删除时 interrupt。verify/review/merge 等用户发起的系统
    /// 回合为 false，不被 Bot 状态打断，历史分支仍可审查/交付/
    /// 合并（issue #476）。MCP 待派发占位靠 idle_state 区分。
    pub(crate) prompt_turn: bool,
    /// stop 已发起（预取消或正常 teardown）：审批失效、内核执行前
    /// 复查不通过，但占位保留到 teardown 完成，挡住同任务新操作。
    pub(crate) cancelled: bool,
    /// interrupt 已进入结算 bookkeeping：并发的第二次 stop 直接
    /// 返回，不重复结算、不提前移除占位（issue #271）。
    pub(crate) teardown: bool,
    pub(crate) queued: queue::FollowUps,
    pub(crate) coalescer: Option<kernel::ChunkCoalescer>,
}

impl Active {
    /// 进入运行回合的占位：prompt / 验收 / 审查共用。
    pub(crate) fn running(
        turn: String,
        work: Box<dyn jobs::Work>,
        batch_chunks: bool,
        prompt_turn: bool,
    ) -> Self {
        Self {
            prompt_turn,
            turn,
            started_at: Some(super::now()),
            work: Some(work),
            coalescer: batch_chunks.then(kernel::ChunkCoalescer::default),
            ..Default::default()
        }
    }

    /// MCP 待派发占位：turn 即审批 request，idle_state 为派发前状态，
    /// 拒绝/超时结算时恢复到它。
    pub(crate) fn pending_dispatch(
        request: String,
        idle_state: String,
        pending: approvals::Pending,
    ) -> Self {
        Self {
            turn: request,
            started_at: Some(super::now()),
            idle_state: Some(idle_state),
            pending: Some(pending),
            ..Default::default()
        }
    }

    pub(crate) fn phase(&self) -> TurnPhase {
        if self.pending.is_some() {
            TurnPhase::PendingApproval
        } else if self.idle_state.is_some() {
            TurnPhase::AwaitingDispatch
        } else {
            TurnPhase::Running
        }
    }

    /// 是否真正在跑的回合（非 MCP 待派发占位、未被 stop 取消）。
    /// 审批挂起仍算在跑；预取消后立即不算，`active_turn` 随之
    /// 返回 None，内核工具执行前的轮次复查因此失败（issue #271）。
    pub(crate) fn is_live(&self) -> bool {
        self.idle_state.is_none() && !self.cancelled
    }

    /// Running -> PendingApproval。调用方（approvals）已校验无既有待决项。
    pub(crate) fn suspend(&mut self, pending: approvals::Pending) {
        self.pending = Some(pending);
    }

    /// PendingApproval -> Running（或 MCP 占位的 AwaitingDispatch）：
    /// 取走待决项供裁决方回送决定。
    pub(crate) fn resume(&mut self) -> Option<approvals::Pending> {
        self.pending.take()
    }

    pub(crate) fn reject_steers(&self, db: &Connection, task: &str, reason: &str) -> Result<()> {
        for (request, _) in &self.steering {
            append(
                db,
                task,
                "prompt.steer_rejected",
                json!({"turnId":self.turn,"steerId":request,"reason":reason}),
            )?;
        }
        Ok(())
    }
}

/// 取消通道的工作端：作为回合的 `Work` 占位，`cancel` 发信号后等
/// 参与者退出（ack 发送端被 drop）才返回，与旧 jobs::Cancel 同语义。
pub(crate) struct CancelWork(pub(crate) mpsc::Sender<()>, pub(crate) mpsc::Receiver<()>);

impl jobs::Work for CancelWork {
    fn cancel(&mut self) {
        if self.0.send(()).is_ok() {
            let _ = self.1.recv();
        }
    }
    fn join(self) {}
}

/// 取消信号的接收端（闩锁式）：一旦观察到取消，后续检查恒为已取消。
/// 旧代码直接 `try_recv` 会把信号消费掉，第二次检查误判未取消；
/// 参与者（验收步进、审查审批、集成检查）现在共用这一语义。
pub(crate) struct CancelSignal {
    receiver: mpsc::Receiver<()>,
    seen: Cell<bool>,
}

impl CancelSignal {
    pub(crate) fn is_cancelled(&self) -> bool {
        if self.seen.get() {
            return true;
        }
        if self.receiver.try_recv().is_ok() {
            self.seen.set(true);
            return true;
        }
        false
    }
}

/// 取消 ack 的发送端：参与者持有它，退出时 drop，`CancelWork::cancel`
/// 的等待随之结束。验收持有到函数返回、审查持有到工作线程收尾，
/// 与旧代码里裸 `mpsc::Sender` 的持有时长一致。
pub(crate) struct CancelAck(#[allow(dead_code)] mpsc::Sender<()>);

/// 验收 / 审查参与者共用的取消通道三件套。
pub(crate) fn cancel_channel() -> (CancelWork, CancelSignal, CancelAck) {
    let (cancel, cancelled) = mpsc::channel();
    let (ack, stopped) = mpsc::channel();
    (
        CancelWork(cancel, stopped),
        CancelSignal {
            receiver: cancelled,
            seen: Cell::new(false),
        },
        CancelAck(ack),
    )
}

/// 在已持有的占位锁内放 MCP 待派发占位。调用方（prompt_with_deadline）
/// 必须在同一把锁内完成，避免超时线程在占位落下前先行结算扑空。
pub(crate) fn place_pending_dispatch(
    active: &mut HashMap<String, Active>,
    task: &str,
    request: String,
    idle_state: String,
    pending: approvals::Pending,
) {
    active.insert(
        task.to_owned(),
        Active::pending_dispatch(request, idle_state, pending),
    );
}

impl Core {
    /// 任务是否已有回合占位（运行回合或 MCP 待派发占位）。
    pub(crate) fn has_active_turn(&self, task: &str) -> Result<bool> {
        Ok(self.active()?.contains_key(task))
    }

    /// 任务占位是否应在 Bot 停用/删除时被 interrupt：prompt 类
    /// 回合与 MCP 待派发占位（idle_state 有值）是；verify/
    /// review/merge 系统回合不是（issue #476）。
    pub(crate) fn has_bot_stoppable_turn(&self, task: &str) -> Result<bool> {
        Ok(self
            .active()?
            .get(task)
            .is_some_and(|entry| entry.prompt_turn || entry.idle_state.is_some()))
    }

    /// 指定回合是否仍是当前占位（未被取消/结算/新回合取代）。
    pub(crate) fn is_turn_current(&self, task: &str, turn: &str) -> Result<bool> {
        Ok(self
            .active()?
            .get(task)
            .is_some_and(|entry| entry.turn == turn && !entry.cancelled))
    }

    /// 结算当前回合：turn 仍为当前占位时移除占位并在占位锁内执行
    /// 结算闭包（写事件/状态），返回 true；turn 已失效或已结算时
    /// 不做任何事返回 false（重复结算幂等）。闭包不得再取占位锁。
    pub(crate) fn settle_turn(
        &self,
        task: &str,
        turn: &str,
        settle: impl FnOnce(&Self) -> Result<()>,
    ) -> Result<bool> {
        let mut active = self.active()?;
        if !active
            .get(task)
            .is_some_and(|entry| entry.turn == turn && !entry.cancelled)
        {
            return Ok(false);
        }
        active.remove(task);
        settle(self)?;
        Ok(true)
    }

    /// 结算仍挂起审批的 MCP 待派发占位（超时）：待决项仍是该 request
    /// 时，先在占位锁内执行闭包（记录裁决并恢复派发前状态，入参为
    /// idle_state），成功后才移除占位——与旧超时收尾同序，闭包失败
    /// 占位保留。已裁决/已结算返回 false。
    pub(crate) fn settle_pending_dispatch(
        &self,
        task: &str,
        request: &str,
        settle: impl FnOnce(&Self, &str) -> Result<()>,
    ) -> Result<bool> {
        let mut active = self.active()?;
        let Some(entry) = active.get(task).filter(|entry| {
            !entry.cancelled
                && entry
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.info.request == request)
        }) else {
            return Ok(false);
        };
        let previous = entry.idle_state.clone().context("缺少审批前状态")?;
        settle(self, &previous)?;
        active.remove(task);
        self.changed();
        Ok(true)
    }

    /// 取走已批准的 MCP 待派发占位（AwaitingDispatch），返回派发前
    /// 状态供派发失败时恢复。占位不存在、turn 不符或仍挂起审批时
    /// 返回 None；缺派发前状态时报错且占位保留（旧行为）。
    pub(crate) fn take_awaiting_dispatch(
        &self,
        task: &str,
        request: &str,
    ) -> Result<Option<String>> {
        let mut active = self.active()?;
        let Some(entry) = active.get(task).filter(|entry| {
            entry.turn == request
                && !entry.cancelled
                && entry.phase() == TurnPhase::AwaitingDispatch
        }) else {
            return Ok(None);
        };
        let previous = entry.idle_state.clone().context("缺少审批前状态")?;
        active.remove(task);
        Ok(Some(previous))
    }

    pub fn start(self: &Arc<Self>, task: &str, work: Box<dyn jobs::Work>) -> Result<()> {
        let _guard = self.workspace_lock()?;
        ensure!(self.task(task)?.slot.is_some(), "请先唤醒任务");
        self.begin_turn(task, work, id(), true)
    }

    /// 进入运行回合。`prompt_turn` 区分 prompt 类派发与
    /// verify/review/merge 系统回合（见 Active::prompt_turn）。
    pub(crate) fn begin_turn(
        self: &Arc<Self>,
        task: &str,
        mut work: Box<dyn jobs::Work>,
        turn: String,
        prompt_turn: bool,
    ) -> Result<()> {
        let mut active = self.active()?;
        ensure!(!active.contains_key(task), "任务正在运行");
        let batch_chunks = work.batch_chunks();
        if let Err(error) = work.begin(self, task, &turn) {
            work.cancel();
            self.state(task, "READY_FOR_REVIEW", "启动失败")?;
            return Err(error);
        }
        active.insert(
            task.to_owned(),
            Active::running(turn, work, batch_chunks, prompt_turn),
        );
        self.changed();
        Ok(())
    }

    pub fn stop(&self, task: &str) -> Result<()> {
        self.interrupt(task, None, "已停止")
    }

    pub(crate) fn interrupt(&self, task: &str, turn: Option<&str>, reason: &str) -> Result<()> {
        self.interrupt_with_kind(task, turn, "user_stop", reason)
    }

    pub(crate) fn interrupt_with_kind(
        &self,
        task: &str,
        turn: Option<&str>,
        kind: &str,
        reason: &str,
    ) -> Result<()> {
        // Stop must not be starved by a long workspace operation holding
        // `workspace_lock` (e.g. a network push). If the lock is not free
        // promptly, cancel the engine/MCP first — that is the actual
        // stop — then take the lock for the bookkeeping below. Holders
        // are themselves bounded (git/gh deadlines), so the wait ends.
        let mut guard = self.workspace_lock_try(Duration::from_millis(500));
        let mut pre_cancelled_turn: Option<String> = None;
        if guard.is_none() {
            let taken = {
                let mut active = self.active()?;
                match active.get_mut(task) {
                    Some(entry) if turn.is_none_or(|expected| entry.turn == expected) => {
                        // 先同步失效再取消引擎：stop 窗口内审批卡不可
                        // 再裁决落 grant，内核工具的轮次复查也随之
                        // 失败，占位本身保留挡住同任务新操作。
                        entry.cancelled = true;
                        pre_cancelled_turn = Some(entry.turn.clone());
                        (entry.work.take(), entry.mcp.take())
                    }
                    _ => (None, None),
                }
            };
            if let Some(child) = taken.1 {
                if let Ok(mut child) = child.lock() {
                    // MCP child may be the Linux supervisor: wait out
                    // its descendant cleanup first (issue #514).
                    workspace::terminate_and_wait(
                        &mut child,
                        workspace::SUPERVISOR_TERMINATE_GRACE,
                    );
                }
            }
            if let Some(mut work) = taken.0 {
                work.cancel();
            }
            if pre_cancelled_turn.is_some() {
                self.changed();
            }
            match self.workspace_lock() {
                Ok(lock) => guard = Some(lock),
                Err(error) => {
                    self.drop_pre_cancelled_placeholder(task, pre_cancelled_turn.as_deref());
                    return Err(error);
                }
            }
        }
        let guard = guard.expect("workspace lock held");
        let result = self.interrupt_bookkeeping(
            task,
            turn,
            kind,
            reason,
            guard,
            pre_cancelled_turn.as_deref(),
        );
        if result.is_err() {
            self.drop_pre_cancelled_placeholder(task, pre_cancelled_turn.as_deref());
        }
        result
    }

    /// 预取消后 bookkeeping 失败的兜底（issue #428）：引擎/MCP 已
    /// 取消，占位若保留，settle/complete/decide/内核复查全被
    /// `cancelled` 挡住，持续性错误（如 DB 损坏）下任务楔死到
    /// 进程重启。不能回滚 `cancelled`——那会让审批裁决重新落
    /// grant、内核工具复查重新通过，等于复活已停止的回合。故
    /// 直接移除该回合占位（pending/队列随占位 drop，等待方收到
    /// 关闭），bookkeeping 错误仍由调用方响亮返回；DB 状态未
    /// 迁移、队列事件未结算的问题在下次操作或重启恢复时暴露，
    /// 不靠占位掩盖。teardown 中的占位归另一路 stop 所有（由它
    /// 移除），不抢先移除；turn 已被新回合取代时也不动新占位。
    fn drop_pre_cancelled_placeholder(&self, task: &str, pre_cancelled_turn: Option<&str>) {
        let Some(cancelled) = pre_cancelled_turn else {
            return;
        };
        let removed = {
            let Ok(mut active) = self.active() else {
                return;
            };
            if active
                .get(task)
                .is_some_and(|entry| entry.turn == cancelled && entry.cancelled && !entry.teardown)
            {
                active.remove(task);
                true
            } else {
                false
            }
        };
        if removed {
            self.changed();
        }
    }

    /// interrupt 的结算 bookkeeping 与 teardown：调用方已持有
    /// `workspace_lock`；`pre_cancelled_turn` 为预取消路径已取消
    /// 的回合（无预取消为 None）。本函数任一步失败时，非预取消
    /// 路径占位与引擎都完好，stop 可重试；预取消路径的占位由
    /// 调用方兜底移除（issue #428）。
    fn interrupt_bookkeeping(
        &self,
        task: &str,
        turn: Option<&str>,
        kind: &str,
        reason: &str,
        guard: MutexGuard<'_, ()>,
        pre_cancelled_turn: Option<&str>,
    ) -> Result<()> {
        let mut active = self.active()?;
        if turn
            .is_some_and(|expected| !active.get(task).is_some_and(|entry| entry.turn == expected))
        {
            return Ok(());
        }
        // The pre-cancelled turn may already have settled and been
        // removed (or replaced by a newer turn) while we waited for the
        // lock; that stop already took effect.
        if let Some(cancelled) = pre_cancelled_turn {
            match active.get(task) {
                Some(entry) if entry.turn == cancelled => {}
                _ => return Ok(()),
            }
        }
        let entry = active.get_mut(task).context("任务未运行")?;
        if entry.teardown {
            // 另一路 stop 已在 teardown：占位由它移除，本路不重复
            // 结算，也不能提前放行同任务新操作。
            return Ok(());
        }
        let entry_turn = entry.turn.clone();
        // 捕获当前终端代次：teardown 窗口内新开的终端代次不同，
        // 不会被这次 stop 误关（issue #271）。
        let terminal_generation = self.terminal_generation(task)?;
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let engine: String =
            tx.query_row("SELECT engine_id FROM tasks WHERE id=?1", [task], |row| {
                row.get(0)
            })?;
        if let Some(chunk) = entry
            .coalescer
            .as_mut()
            .and_then(kernel::ChunkCoalescer::take)
        {
            append(
                &tx,
                task,
                "message.delta",
                json!({"role":"agent","chunk":chunk,"turnId":entry_turn}),
            )?;
        }
        entry.reject_steers(&tx, task, reason)?;
        if let Some(pending) = &entry.pending {
            approvals::record_decision(
                &tx,
                task,
                &pending.info.request,
                "deny",
                "user",
                json!({"note":reason,"rule":pending.info.rule,"reason":reason}),
            )?;
        }
        // Cancellation may win after approval, or during a read with no approval.
        let interrupted = entry
            .kernel_tool
            .as_ref()
            .map(|(id, start)| (id, *start))
            .or_else(|| {
                let pending = entry.pending.as_ref()?;
                Some((pending.kernel_call.as_ref()?, pending.requested_at))
            });
        if let Some((call, started)) = interrupted {
            append(
                &tx,
                task,
                "tool.result",
                json!({
                    "turnId":entry_turn, "callId":call, "status":"failed",
                    "durationMs":started.elapsed().as_millis() as u64,
                    "outputPreview":reason, "truncated":false, "previewTruncated":false
                }),
            )?;
        }
        entry.queued.settle(&tx, task, reason)?;
        // Reconcile delivered-but-unconfirmed prompts right away, not only on
        // restart: a running core must not leave them unresolved after settle
        // (issue #207).
        queue::reconcile_unconfirmed(&tx)?;
        if engine == kernel::ENGINE_ID {
            append(
                &tx,
                task,
                "kernel.interrupt",
                json!({"turnId":entry_turn,"kind":kind,"reason":reason}),
            )?;
        }
        append(
            &tx,
            task,
            "message.delta",
            json!({"role":"system","chunk":format!("{reason}。"),"turnId":id()}),
        )?;
        transition(
            &tx,
            task,
            entry.idle_state.as_deref().unwrap_or("READY_FOR_REVIEW"),
            reason,
        )?;
        tx.commit()?;
        drop(db);
        // 占位先不移除：取走 work/mcp/pending 后保留 cancelled
        // 占位到引擎取消完成，同任务 prompt/archive/commit 仍被
        // 占位挡住，不与未取消的旧引擎同工作树并发。标记在事务
        // 提交后、放占位锁前落下：非预取消路径 bookkeeping 失败
        // 时标记未落、引擎未取消，stop 可重试；预取消路径失败
        // 由调用方移除占位兜底（issue #428）。放锁后 decide/
        // 内核复查立即失效。
        let entry = active.get_mut(task).context("任务未运行")?;
        entry.cancelled = true;
        entry.teardown = true;
        let work = entry.work.take();
        let mcp = entry.mcp.take();
        let pending = entry.pending.take();
        drop(active);
        drop(pending);
        self.changed();
        // Release the workspace lock before process teardown: an MCP
        // server ignoring SIGTERM must not keep holding it (and thereby
        // block every other workspace operation) while we wait. The
        // cancelled placeholder above still blocks this task, and
        // decide/kernel checks already fail on `cancelled`.
        drop(guard);
        if let Some(mut work) = work {
            work.cancel();
        }
        if let Some(child) = mcp {
            if let Ok(mut child) = child.lock() {
                // MCP child may be the Linux supervisor: wait out
                // its descendant cleanup first (issue #514).
                workspace::terminate_and_wait(
                    &mut child,
                    workspace::SUPERVISOR_TERMINATE_GRACE,
                );
            }
        }
        let closed = self.terminal_close_generation(task, terminal_generation.as_deref(), reason);
        // 无论关终端成败都移除占位，否则任务被永久挡住。
        {
            let mut active = self.active()?;
            if active
                .get(task)
                .is_some_and(|entry| entry.turn == entry_turn && entry.teardown)
            {
                active.remove(task);
            }
        }
        self.changed();
        closed?;
        Ok(())
    }

    pub(crate) fn complete(self: &Arc<Self>, task: &str, turn: &str) -> Result<Option<String>> {
        let _guard = self.workspace_lock()?;
        let mut active = self.active()?;
        let entry = active.get_mut(task).context("任务已停止")?;
        ensure!(entry.turn == turn, "完成事件轮次已失效");
        ensure!(!entry.cancelled, "任务已停止");
        ensure!(entry.pending.is_none(), "审批未结算");
        ensure!(entry.mcp.is_none(), "MCP 尚未结束");
        self.validate_activated(task, &entry.skills, true)?;
        if let Some(chunk) = entry
            .coalescer
            .as_mut()
            .and_then(kernel::ChunkCoalescer::take)
        {
            let db = self.db()?;
            append(
                &db,
                task,
                "message.delta",
                json!({"role":"agent","chunk":chunk,"turnId":turn}),
            )?;
        }
        if !entry.steering.is_empty() {
            let db = self.db()?;
            entry.reject_steers(&db, task, "当前轮已结束，未收到引擎确认")?;
            entry.steering.clear();
        }
        // 排队追问派发前复查 Bot 状态（issue #476）：停用/
        // 删除本应已 interrupt 本轮并结算队列；若停止失败，
        // 已排队追问也不能派发续跑，改为取消结算后收尾本轮。
        let denial = {
            let db = self.db()?;
            crate::bots::dispatch_denial(&db, task)?
        };
        let next = match denial {
            Some((rule, reason)) => {
                let db = self.db()?;
                entry
                    .queued
                    .settle(&db, task, &format!("{reason}（规则 {rule}）"))?;
                None
            }
            None => entry
                .queued
                .dispatch(self, task, entry.work.as_deref_mut())?,
        };
        if let Some(next) = next {
            entry.skills.clear();
            entry.skill_disclosed.clear();
            entry.skill_monitor = false;
            entry.pending_skill = None;
            entry.memory_warned = [false; 2];
            entry.step_steering = false;
            entry.turn = next;
            return Ok(Some(entry.turn.clone()));
        }
        self.state(task, "READY_FOR_REVIEW", "回复完成")?;
        let retry = entry.retry.take();
        let work = active.remove(task).and_then(|entry| entry.work);
        drop(active);
        if let Some(mut work) = work {
            work.cancel();
        }
        if let Some(tier) = retry {
            let core = self.clone();
            let key = task.to_owned();
            std::thread::spawn(move || {
                if let Err(error) = jobs::verify(core.clone(), key.clone(), tier) {
                    if let Err(record) =
                        core.event(&key, "verify.error", json!({"reason":error.to_string()}))
                    {
                        eprintln!("无法记录复验失败：{record}");
                    }
                }
            });
        }
        Ok(None)
    }

    pub fn cancel(&self, task: &str) -> Result<()> {
        self.interrupt_with_kind(task, None, "user_cancel", "已取消")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct DummyWork;
    impl jobs::Work for DummyWork {
        fn cancel(&mut self) {}
        fn join(self) {}
    }

    struct FailingWork;
    impl jobs::Work for FailingWork {
        fn begin(&mut self, _core: &Arc<Core>, _task: &str, _turn: &str) -> Result<()> {
            anyhow::bail!("启动失败")
        }
        fn cancel(&mut self) {}
        fn join(self) {}
    }

    fn core() -> (tempfile::TempDir, Arc<Core>) {
        let home = tempfile::tempdir().unwrap();
        let core = Core::open(home.path().into()).unwrap();
        (home, core)
    }

    #[test]
    fn enter_suspend_resume_and_settle_is_idempotent() {
        let (_home, core) = core();
        core.begin_turn("task", Box::new(DummyWork), "turn-1".into(), true)
            .unwrap();
        assert!(core.has_active_turn("task").unwrap());
        assert!(core.is_turn_current("task", "turn-1").unwrap());
        // 重复进入同一任务被拒，占位不变。
        assert!(core
            .begin_turn("task", Box::new(DummyWork), "turn-2".into(), true)
            .is_err());
        assert!(core.is_turn_current("task", "turn-1").unwrap());
        {
            let mut active = core.active().unwrap();
            let entry = active.get_mut("task").unwrap();
            assert_eq!(entry.phase(), TurnPhase::Running);
            assert!(entry.is_live());
        }
        // turn 不符的结算不移除占位、不执行闭包。
        let settled = AtomicUsize::new(0);
        let done = core
            .settle_turn("task", "stale", |_| {
                settled.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .unwrap();
        assert!(!done);
        assert_eq!(settled.load(Ordering::SeqCst), 0);
        assert!(core.has_active_turn("task").unwrap());
        // 正常结算执行一次闭包；重复结算幂等。
        for expected in [true, false] {
            let done = core
                .settle_turn("task", "turn-1", |_| {
                    settled.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
                .unwrap();
            assert_eq!(done, expected);
        }
        assert_eq!(settled.load(Ordering::SeqCst), 1);
        assert!(!core.has_active_turn("task").unwrap());
    }

    #[test]
    fn failed_begin_leaves_no_placeholder() {
        let (_home, core) = core();
        // begin 失败走状态落库，任务行不存在时状态写入亦失败；
        // 无论哪条错误，占位都不得留下。
        let _ = core.begin_turn("missing", Box::new(FailingWork), "turn".into(), true);
        assert!(!core.has_active_turn("missing").unwrap());
    }

    #[test]
    fn cancel_signal_latches_and_ack_waits_for_participant_exit() {
        let (mut work, signal, ack) = cancel_channel();
        assert!(!signal.is_cancelled());
        // 参与者线程观察到取消后 drop ack，cancel 才返回。
        let participant = std::thread::spawn(move || {
            while !signal.is_cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            // 闩锁：信号已被消费，重复检查仍为已取消。
            assert!(signal.is_cancelled());
            drop(ack);
        });
        jobs::Work::cancel(&mut work);
        participant.join().unwrap();
    }

    fn pending_approval(
        request: &str,
    ) -> (approvals::Pending, tokio::sync::oneshot::Receiver<String>) {
        let (reply, answer) = tokio::sync::oneshot::channel();
        (
            approvals::Pending {
                info: approvals::Approval {
                    task: "task".into(),
                    request: request.into(),
                    target: "write:a.txt".into(),
                    rule: "NATIVE_APPROVAL".into(),
                    reason: "需要确认后继续。".into(),
                    session: true,
                    detail: None,
                },
                reply,
                kernel_call: Some("call-1".into()),
                requested_at: std::time::Instant::now(),
                agent_mutation: true,
            },
            answer,
        )
    }

    fn grant_count(core: &Core) -> i64 {
        core.db()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM session_grants", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn cancelled_turn_invalidates_approval_and_blocks_settle() {
        let (_home, core) = core();
        core.begin_turn("task", Box::new(DummyWork), "turn-1".into(), true)
            .unwrap();
        let (pending, _answer) = pending_approval("req-1");
        {
            let mut active = core.active().unwrap();
            let entry = active.get_mut("task").unwrap();
            entry.suspend(pending);
            // 预取消同步失效：占位保留，但轮次不再 live。
            entry.cancelled = true;
        }
        assert!(core.has_active_turn("task").unwrap());
        assert_eq!(core.active_turn("task"), None);
        assert!(!core.is_turn_current("task", "turn-1").unwrap());
        assert!(core.pending_approval("task").unwrap().is_none());
        // stop 窗口内点「会话允许」不得落 grant。
        assert!(core.decide("req-1", "allow_session").is_err());
        assert_eq!(grant_count(&core), 0);
        // 参与者结算不得移除 teardown 占位。
        assert!(!core.settle_turn("task", "turn-1", |_| Ok(())).unwrap());
        assert!(core.has_active_turn("task").unwrap());
    }

    struct FlagWork(Arc<AtomicBool>);
    impl jobs::Work for FlagWork {
        fn cancel(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
        fn join(self) {}
    }

    #[test]
    fn pre_cancelled_bookkeeping_failure_does_not_wedge_task() {
        let (_home, core) = core();
        let cancelled = Arc::new(AtomicBool::new(false));
        core.begin_turn(
            "task",
            Box::new(FlagWork(cancelled.clone())),
            "turn-1".into(),
            true,
        )
        .unwrap();
        // 占住 workspace_lock 迫使 stop 走预取消路径；任务行不
        // 存在使随后 bookkeeping 的 engine 查询失败（失败注入，
        // issue #428）。
        let guard = core.workspace_lock().unwrap();
        let stopper = {
            let core = core.clone();
            std::thread::spawn(move || core.stop("task"))
        };
        // 等预取消落下（引擎已取消）再放锁，bookkeeping 随后
        // 失败；占位必须被兜底移除，不能楔死任务。
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !cancelled.load(Ordering::SeqCst) {
            assert!(std::time::Instant::now() < deadline, "预取消未发生");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(guard);
        assert!(stopper.join().unwrap().is_err());
        assert!(!core.has_active_turn("task").unwrap());
        // 新回合可进入，任务未被 cancelled 占位永久挡住。
        core.begin_turn("task", Box::new(DummyWork), "turn-2".into(), true)
            .unwrap();
        assert!(core.is_turn_current("task", "turn-2").unwrap());
    }

    #[test]
    fn bookkeeping_failure_without_pre_cancel_keeps_placeholder() {
        let (_home, core) = core();
        core.begin_turn("task", Box::new(DummyWork), "turn-1".into(), true)
            .unwrap();
        // 无任务行使 bookkeeping 失败；非预取消路径引擎未取消、
        // cancelled 未置位，占位保留供 stop 重试/正常结算。
        assert!(core.stop("task").is_err());
        assert!(core.has_active_turn("task").unwrap());
        assert!(core.is_turn_current("task", "turn-1").unwrap());
    }

    #[test]
    fn decide_with_exited_waiter_does_not_grant_session() {
        let (_home, core) = core();
        core.begin_turn("task", Box::new(DummyWork), "turn-1".into(), true)
            .unwrap();
        let (pending, answer) = pending_approval("req-1");
        drop(answer);
        {
            let mut active = core.active().unwrap();
            active.get_mut("task").unwrap().suspend(pending);
        }
        assert!(core.decide("req-1", "allow_session").is_err());
        assert_eq!(grant_count(&core), 0);
    }

    #[test]
    fn pending_dispatch_phases_and_take() {
        let (_home, core) = core();
        let (reply, _answer) = tokio::sync::oneshot::channel();
        let pending = approvals::Pending {
            info: approvals::Approval {
                task: "task".into(),
                request: "req-1".into(),
                target: "mcp:prompt_send:task".into(),
                rule: "MCP_PROMPT_APPROVAL".into(),
                reason: "需要人工确认".into(),
                session: false,
                detail: None,
            },
            reply,
            kernel_call: None,
            requested_at: std::time::Instant::now(),
            agent_mutation: false,
        };
        {
            let mut active = core.active().unwrap();
            place_pending_dispatch(
                &mut active,
                "task",
                "req-1".into(),
                "READY_FOR_REVIEW".into(),
                pending,
            );
            let entry = active.get("task").unwrap();
            assert_eq!(entry.phase(), TurnPhase::PendingApproval);
            assert!(!entry.is_live());
        }
        // 仍挂起审批时不能按已批准取走。
        assert_eq!(core.take_awaiting_dispatch("task", "req-1").unwrap(), None);
        // 批准：resume 后转 AwaitingDispatch，可取走并拿到派发前状态。
        {
            let mut active = core.active().unwrap();
            let entry = active.get_mut("task").unwrap();
            assert!(entry.resume().is_some());
            assert_eq!(entry.phase(), TurnPhase::AwaitingDispatch);
        }
        assert_eq!(
            core.take_awaiting_dispatch("task", "req-1").unwrap(),
            Some("READY_FOR_REVIEW".to_string())
        );
        // 重复取走幂等。
        assert_eq!(core.take_awaiting_dispatch("task", "req-1").unwrap(), None);
        assert!(!core.has_active_turn("task").unwrap());
    }
}
