//! 终端 API：打开/写入/resize/快照/关闭（issue #240 从 lib.rs 拆出）。

use super::Core;
#[cfg(windows)]
use super::{terminal, TerminalFrame};
use anyhow::Result;
#[cfg(windows)]
use anyhow::{ensure, Context};
#[cfg(windows)]
use serde_json::json;
#[cfg(windows)]
use std::sync::Arc;

impl Core {
    #[cfg(windows)]
    pub fn terminal_open(self: &Arc<Self>, key: &str, rows: u16, cols: u16) -> Result<u32> {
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
        let terminal = terminal::Terminal::open(self, &task, rows, cols)?;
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
        terminals.insert(key.to_owned(), terminal);
        drop(terminals);
        self.changed();
        Ok(pid)
    }

    #[cfg(windows)]
    pub fn terminal_write(&self, key: &str, bytes: &[u8]) -> Result<()> {
        self.terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .get(key)
            .context("终端未打开")?
            .write(bytes)
    }

    #[cfg(windows)]
    pub fn terminal_resize(&self, key: &str, rows: u16, cols: u16) -> Result<()> {
        self.terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .get(key)
            .context("终端未打开")?
            .resize(rows, cols)
    }

    #[cfg(windows)]
    pub fn terminal_snapshot(&self, key: &str) -> Result<String> {
        self.terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .get(key)
            .context("终端未打开")?
            .snapshot()
    }

    #[cfg(windows)]
    pub fn terminal_frame(&self, key: &str) -> Result<Option<TerminalFrame>> {
        self.terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .get(key)
            .context("终端未打开")?
            .frame()
    }

    #[cfg(windows)]
    pub fn terminal_size(&self, key: &str) -> Result<(u16, u16)> {
        self.terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .get(key)
            .context("终端未打开")?
            .size()
    }

    #[cfg(target_os = "linux")]
    pub fn terminal_close(&self, _key: &str, _reason: &str) -> Result<bool> {
        Ok(false)
    }

    #[cfg(windows)]
    pub fn terminal_close(&self, key: &str, reason: &str) -> Result<bool> {
        let terminal = self
            .terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?
            .remove(key);
        let Some(terminal) = terminal else {
            return Ok(false);
        };
        let pid = terminal.pid();
        terminal.close();
        self.event(key, "terminal.closed", json!({"pid":pid,"reason":reason}))?;
        self.changed();
        Ok(true)
    }
}
