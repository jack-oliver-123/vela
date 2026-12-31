//! 终端 API：打开/写入/resize/快照/关闭（issue #240 从 lib.rs 拆出）。

use super::Core;
#[cfg(windows)]
use super::{id, terminal, TerminalFrame};
use anyhow::Result;
#[cfg(windows)]
use anyhow::{bail, ensure, Context};
#[cfg(windows)]
use serde_json::json;
#[cfg(windows)]
use std::sync::Arc;

impl Core {
    #[cfg(windows)]
    pub fn terminal_open(self: &Arc<Self>, key: &str, rows: u16, cols: u16) -> Result<u32> {
        // helper 已退出的旧终端先移除上报，不让它挡住重新打开
        // （issue #327）。
        if let Some(existing) = self.terminal_arc(key)? {
            self.prune_exited_terminal(key, &existing)?;
        }
        // 先在锁内校验，再在锁外打开终端：helper 启动可能挂起，持
        // workspace_lock 与 terminals 锁等待会楔死 stop/archive 等操作。
        let task = {
            let _guard = self.workspace_lock()?;
            let task = self.task(key)?;
            ensure!(task.slot.is_some(), "请先唤醒任务");
            ensure!(
                !task.path.as_os_str().is_empty() && task.path.is_dir(),
                "任务目录不可用"
            );
            if task.managed {
                self.check_worktree(&task)?;
            }
            let terminals = self
                .terminals
                .lock()
                .map_err(|_| anyhow::anyhow!("终端锁异常"))?;
            ensure!(!terminals.contains_key(key), "终端已打开");
            task
        };
        let terminal = Arc::new(terminal::Terminal::open(self, &task, rows, cols)?);
        let pid = terminal.pid();
        // 打开期间任务可能被归档/休眠，或并发打开已先插入；复查不通过
        // 时直接返回，terminal 由 Drop 回收，不留孤儿进程。
        let _guard = self.workspace_lock()?;
        let current = self.task(key)?;
        ensure!(current.slot.is_some(), "请先唤醒任务");
        let mut terminals = self
            .terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?;
        ensure!(!terminals.contains_key(key), "终端已打开");
        self.event(
            key,
            "terminal.opened",
            json!({"pid":pid,"rows":rows,"cols":cols}),
        )?;
        terminals.insert(key.to_owned(), (id(), terminal));
        drop(terminals);
        self.changed();
        Ok(pid)
    }

    #[cfg(windows)]
    fn terminal_arc(&self, key: &str) -> Result<Option<Arc<terminal::Terminal>>> {
        Ok(self
            .terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .get(key)
            .map(|(_, terminal)| terminal.clone()))
    }

    /// helper 已退出的终端从 map 移除并落 terminal.closed 事件
    /// （issue #327）；只移除传入的这一代，不误伤窗口内新开的终端。
    #[cfg(windows)]
    fn prune_exited_terminal(&self, key: &str, expected: &Arc<terminal::Terminal>) -> Result<bool> {
        if !expected.is_exited() {
            return Ok(false);
        }
        let removed = {
            let mut terminals = self
                .terminals
                .lock()
                .map_err(|_| anyhow::anyhow!("终端锁异常"))?;
            match terminals.get(key) {
                Some((_, current)) if Arc::ptr_eq(current, expected) => {
                    terminals.remove(key).map(|(_, terminal)| terminal)
                }
                _ => None,
            }
        };
        let Some(terminal) = removed else {
            return Ok(false);
        };
        let pid = terminal.pid();
        terminal.close();
        self.event(
            key,
            "terminal.closed",
            json!({"pid":pid,"reason":"helper_exited"}),
        )?;
        self.changed();
        Ok(true)
    }

    /// 在 map 锁外执行终端操作（resize 等确认期间不挡其他终端
    /// 操作）；操作前后发现 helper 已退出时移除上报并报错，
    /// 不服务陈旧快照（issue #327）。
    #[cfg(windows)]
    fn with_terminal<T>(
        &self,
        key: &str,
        operation: impl FnOnce(&terminal::Terminal) -> Result<T>,
    ) -> Result<T> {
        let terminal = self.terminal_arc(key)?.context("终端未打开")?;
        if terminal.is_exited() {
            self.prune_exited_terminal(key, &terminal)?;
            bail!("终端已结束，请重新打开");
        }
        let result = operation(&terminal);
        if result.is_err() && terminal.is_exited() {
            // 原错误优先返回；移除上报失败不掩盖它，死终端留在
            // map 里也会被下一次操作或打开再次清理。
            let _ = self.prune_exited_terminal(key, &terminal);
        }
        result
    }

    /// 是否有存活终端（已退出未清理的不算，issue #327）。
    #[cfg(windows)]
    pub(crate) fn has_live_terminal(&self, key: &str) -> Result<bool> {
        Ok(self
            .terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .get(key)
            .is_some_and(|(_, terminal)| !terminal.is_exited()))
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn has_live_terminal(&self, _key: &str) -> Result<bool> {
        Ok(false)
    }

    #[cfg(windows)]
    pub fn terminal_write(&self, key: &str, bytes: &[u8]) -> Result<()> {
        self.with_terminal(key, |terminal| terminal.write(bytes))
    }

    #[cfg(windows)]
    pub fn terminal_resize(&self, key: &str, rows: u16, cols: u16) -> Result<()> {
        self.with_terminal(key, |terminal| terminal.resize(rows, cols))
    }

    #[cfg(windows)]
    pub fn terminal_snapshot(&self, key: &str) -> Result<String> {
        self.with_terminal(key, |terminal| terminal.snapshot())
    }

    #[cfg(windows)]
    pub fn terminal_frame(&self, key: &str) -> Result<Option<TerminalFrame>> {
        self.with_terminal(key, |terminal| terminal.frame())
    }

    #[cfg(windows)]
    pub fn terminal_size(&self, key: &str) -> Result<(u16, u16)> {
        self.with_terminal(key, |terminal| terminal.size())
    }

    #[cfg(target_os = "linux")]
    pub fn terminal_close(&self, _key: &str, _reason: &str) -> Result<bool> {
        Ok(false)
    }

    /// 当前终端代次（无终端为 None）：stop 在 teardown 前捕获，
    /// 之后只关这一代（issue #271）。helper 已退出的先移除上报，
    /// 按无终端处理（issue #327）。
    #[cfg(target_os = "linux")]
    pub(crate) fn terminal_generation(&self, _key: &str) -> Result<Option<String>> {
        Ok(None)
    }

    #[cfg(windows)]
    pub(crate) fn terminal_generation(&self, key: &str) -> Result<Option<String>> {
        if let Some(existing) = self.terminal_arc(key)? {
            if self.prune_exited_terminal(key, &existing)? {
                return Ok(None);
            }
        }
        Ok(self
            .terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .get(key)
            .map(|(generation, _)| generation.clone()))
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn terminal_close_generation(
        &self,
        _key: &str,
        _generation: Option<&str>,
        _reason: &str,
    ) -> Result<bool> {
        Ok(false)
    }

    /// 只关闭指定代次的终端：代次已变（窗口内新开）或本无终端
    /// 时不关任何终端。
    #[cfg(windows)]
    pub(crate) fn terminal_close_generation(
        &self,
        key: &str,
        generation: Option<&str>,
        reason: &str,
    ) -> Result<bool> {
        let Some(generation) = generation else {
            return Ok(false);
        };
        let terminal = {
            let mut terminals = self
                .terminals
                .lock()
                .map_err(|_| anyhow::anyhow!("终端锁异常"))?;
            if terminals
                .get(key)
                .is_none_or(|(current, _)| current != generation)
            {
                return Ok(false);
            }
            terminals.remove(key).map(|(_, terminal)| terminal)
        };
        let Some(terminal) = terminal else {
            return Ok(false);
        };
        let pid = terminal.pid();
        // helper 已先退出时如实记 helper_exited，不冒充主动关闭。
        let reason = if terminal.is_exited() {
            "helper_exited"
        } else {
            reason
        };
        terminal.close();
        self.event(key, "terminal.closed", json!({"pid":pid,"reason":reason}))?;
        self.changed();
        Ok(true)
    }

    #[cfg(windows)]
    pub fn terminal_close(&self, key: &str, reason: &str) -> Result<bool> {
        if let Some(existing) = self.terminal_arc(key)? {
            if self.prune_exited_terminal(key, &existing)? {
                return Ok(true);
            }
        }
        let generation = self.terminal_generation(key)?;
        self.terminal_close_generation(key, generation.as_deref(), reason)
    }
}
