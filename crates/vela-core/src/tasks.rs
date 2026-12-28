//! 任务生命周期：投影查询、创建、休眠/唤醒、提交与检查点（issue #240 从 lib.rs 拆出）。

use super::{
    agent, append, catalog::port_open, event_log, id, now, projection, transition, workspace, Core,
    Event, Task, TaskActivity,
};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{collections::HashMap, fs, path::Path, sync::MutexGuard};
use workspace::{git, Config, Ports};

impl Core {
    pub fn diff(&self, task: &str) -> Result<String> {
        let (path, base) = projection::diff_target(&*self.db()?, task)?;
        workspace::diff(&path, &base)
    }

    /// 实时运行时状态快照，供任务投影（issue #237）注入
    /// accepting_prompts / terminal_open。
    pub(crate) fn runtime_states(&self) -> Result<HashMap<String, projection::RuntimeState>> {
        let active = self.active()?;
        let terminals = self
            .terminals
            .lock()
            .map_err(|_| anyhow::anyhow!("终端锁异常"))?;
        let mut states: HashMap<String, projection::RuntimeState> = HashMap::new();
        for (key, entry) in active.iter() {
            states.insert(
                key.clone(),
                projection::RuntimeState::live(
                    entry
                        .work
                        .as_ref()
                        .is_some_and(|work| work.accepts_follow_up()),
                    terminals.contains_key(key),
                ),
            );
        }
        for key in terminals.keys() {
            states
                .entry(key.clone())
                .or_insert_with(|| projection::RuntimeState::live(false, true));
        }
        Ok(states)
    }

    /// 内核 `vela_tasks` 的任务摘要：与 MCP `tasks_list` 同一投影，
    /// 只是带实时运行时状态且只列受管任务（issue #237）。
    pub(crate) fn task_summaries(&self, include_paths: bool) -> Result<Vec<Value>> {
        let states = self.runtime_states()?;
        projection::summaries(&*self.db()?, include_paths, true, &|id| {
            states
                .get(id)
                .copied()
                .unwrap_or_else(|| projection::RuntimeState::live(false, false))
        })
    }

    pub fn tasks(&self) -> Result<Vec<Task>> {
        let states = self.runtime_states()?;
        projection::task_rows(&*self.db()?)?
            .into_iter()
            .map(|row| {
                let runtime = states
                    .get(&row.id)
                    .copied()
                    .unwrap_or_else(|| projection::RuntimeState::live(false, false));
                row.into_task(runtime)
            })
            .collect()
    }

    pub fn task(&self, key: &str) -> Result<Task> {
        self.tasks()?
            .into_iter()
            .find(|task| task.id == key)
            .context("任务不存在或已归档")
    }

    pub fn events(&self, task: &str, cursor: i64) -> Result<Vec<Event>> {
        self.event_page(task, cursor, -1)
    }

    /// One bounded page of events for the desktop frontend (issue #143):
    /// opening a long task must not move its whole history over IPC in a
    /// single reply. The limit is clamped so no caller can ask for an
    /// unbounded page; callers page with the last returned seq as cursor.
    pub fn events_page(&self, task: &str, cursor: i64, limit: i64) -> Result<Vec<Event>> {
        self.event_page(task, cursor, limit.clamp(1, 5_000))
    }

    /// 活跃任务各自最近一条可展示的活动，供任务日志消费。
    /// 只读取归一化事件流：不扫描 ACP 原始报文，也不为长任务拉全量事件页。
    pub fn activities(&self) -> Result<Vec<TaskActivity>> {
        let db = self.db()?;
        let timestamp = now();
        let mut result = Vec::new();
        for row in projection::task_rows(&db)? {
            if !matches!(row.state.as_str(), "WORKING" | "VERIFYING" | "NEEDS_YOU") {
                continue;
            }
            let Some(event) = event_log::latest(
                &db,
                &row.id,
                &[
                    "tool.call",
                    "message.delta",
                    "permission.request",
                    "prompt.queued",
                    "prompt.dispatching",
                ],
            )?
            else {
                continue;
            };
            let started: i64 = db.query_row(
                "SELECT MIN(created_at) FROM events WHERE task_id=?1",
                params![row.id],
                |row| row.get(0),
            )?;
            let label = activity_label(&event);
            if label.is_empty() {
                continue;
            }
            result.push(TaskActivity {
                task: row.id,
                seq: event.seq,
                kind: event.kind,
                label,
                elapsed_ms: (timestamp - started).max(0),
            });
        }
        Ok(result)
    }

    pub(crate) fn event_page(&self, task: &str, cursor: i64, limit: i64) -> Result<Vec<Event>> {
        projection::events(&*self.db()?, task, cursor, limit)
    }

    pub fn create(&self, repo: &str, title: &str, managed: bool) -> Result<String> {
        self.create_with_engine(repo, title, managed, None)
    }

    pub fn create_with_engine(
        &self,
        repo: &str,
        title: &str,
        managed: bool,
        requested: Option<&str>,
    ) -> Result<String> {
        let guard = self.workspace_lock()?;
        self.create_with_engine_locked(&guard, repo, title, managed, requested)
    }

    pub(crate) fn create_with_engine_locked(
        &self,
        guard: &MutexGuard<'_, ()>,
        repo: &str,
        title: &str,
        managed: bool,
        requested: Option<&str>,
    ) -> Result<String> {
        self.create_at_branch_locked(guard, repo, title, managed, requested, None)
    }

    pub fn local_branch_refs(&self, repo: &str) -> Result<Vec<String>> {
        workspace::local_branch_refs(&self.repo(repo)?.root)
    }

    pub fn create_at_branch(
        &self,
        repo: &str,
        title: &str,
        managed: bool,
        requested: Option<&str>,
        base_ref: &str,
    ) -> Result<String> {
        let guard = self.workspace_lock()?;
        self.create_at_branch_locked(&guard, repo, title, managed, requested, Some(base_ref))
    }

    pub(crate) fn create_at_branch_locked(
        &self,
        _guard: &MutexGuard<'_, ()>,
        repo: &str,
        title: &str,
        managed: bool,
        requested: Option<&str>,
        base_ref: Option<&str>,
    ) -> Result<String> {
        ensure!(!title.trim().is_empty(), "任务标题不能为空");
        let engine = match requested {
            Some(id) => {
                let engine = self.engine(id)?;
                ensure!(
                    engine.status == "verified",
                    "引擎未通过准入探针：{}（{}）{}",
                    engine.id,
                    engine.status,
                    engine.reason
                );
                if let Some(command) = &engine.command {
                    ensure!(
                        Self::profile_digest(id, command, &engine.args, &engine.env)?
                            == engine.digest,
                        "引擎文件已变化，请重新探针"
                    );
                }
                engine.id
            }
            None => agent::engine()?,
        };
        let root = self.repo(repo)?.root;
        let config = if managed {
            self.trusted(repo)?
        } else {
            Config::default()
        };
        let base = workspace::worktree_base(&root, managed, base_ref)?;
        let (slot, ports) = self.allocate(&config)?;
        let key = id()[..8].to_owned();
        let (path, branch, mode, exec) = if managed {
            let target = workspace::safe_path(&self.home, &format!("wt/{key}"))?;
            ensure!(
                !target.try_exists()? && target.to_string_lossy().len() < 100,
                "工作树路径过长或已存在"
            );
            fs::create_dir_all(target.parent().unwrap())?;
            let branch = format!("vela/task-{key}");
            // 分支名带随机 key，预先存在说明撞名或上次残留：不接管
            // 也不删除不属于本次创建的分支，直接报错让用户重试
            // （issue #169 的清理只删本次新建的分支）。
            ensure!(
                !workspace::local_branch_refs(&root)?.contains(&format!("refs/heads/{branch}")),
                "任务分支已存在：{branch}，请重试"
            );
            if let Err(error) = git(
                &root,
                &[
                    "worktree",
                    "add",
                    "-b",
                    &branch,
                    &target.to_string_lossy(),
                    &base,
                ],
            ) {
                // add 部分失败也可能已建分支/登记工作树，同样清理。
                return Err(Self::with_create_cleanup(error, &root, &target, &branch));
            }
            (target, branch, "agents", "worktree")
        } else {
            let branch = git(&root, &["branch", "--show-current"])?;
            (root.clone(), branch, "vela", "local")
        };
        let result = (|| -> Result<()> {
            // prepare 跳过的 copyFiles/sharedDirectories 必须可见
            // （issue #168）：清单随任务创建同事务写成事件，前端
            // transcript 渲染为系统行，只带路径与原因不带内容。
            let skipped = if managed {
                config.prepare(&root, &path)?
            } else {
                Vec::new()
            };
            let mut db = self.db()?;
            let tx = db.transaction()?;
            tx.execute("INSERT INTO tasks(id,repo_id,mode,exec_mode,sandbox_tier,engine_id,title,branch_name,base_ref,worktree_path,owns_worktree,slot,ports_json,state,created_at,updated_at) VALUES(?1,?2,?3,?4,'workspaceWrite',?5,?6,?7,?8,?9,?10,?11,?12,'WORKING',?13,?13)",params![key,repo,mode,exec,engine,title,branch,base,path.to_string_lossy(),managed,slot,serde_json::to_string(&ports)?,now()])?;
            tx.execute("INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES('session-'||?1,?1,?2,?3)",params![key,engine,now()])?;
            if !skipped.is_empty() {
                append(
                    &tx,
                    &key,
                    "worktree.prepare_skipped",
                    json!({"skipped": skipped
                        .iter()
                        .map(|skip| json!({
                            "kind": skip.kind,
                            "path": skip.path,
                            "reason": skip.reason,
                        }))
                        .collect::<Vec<_>>()}),
                )?;
            }
            tx.commit()?;
            Ok(())
        })();
        if let Err(error) = result {
            if managed {
                return Err(Self::with_create_cleanup(error, &root, &path, &branch));
            }
            return Err(error);
        }
        self.changed();
        Ok(key)
    }

    /// 创建失败后清理本次新建的工作树与分支，保留原始错误
    /// （issue #169）。清理本身失败时把残留位置与原因附在原始
    /// 错误之后，不再像旧代码那样用清理错误掩盖原始错误。
    pub(crate) fn with_create_cleanup(
        error: anyhow::Error,
        root: &Path,
        path: &Path,
        branch: &str,
    ) -> anyhow::Error {
        let failures = Self::cleanup_failed_create(root, path, branch);
        if failures.is_empty() {
            return error;
        }
        let message = format!(
            "创建失败：{error:#}；残留清理未完成（工作树 {}、分支 {branch}）：{}",
            path.display(),
            failures.join("；")
        );
        error.context(message)
    }

    pub(crate) fn cleanup_failed_create(root: &Path, path: &Path, branch: &str) -> Vec<String> {
        let mut failures = Vec::new();
        // prepare 可能已复制未跟踪文件（如 .env.local），普通
        // `worktree remove` 必被拒绝，必须 --force；目录已被手动
        // 删除时 --force 同样能清掉登记。
        if let Err(error) = git(
            root,
            &["worktree", "remove", "--force", &path.to_string_lossy()],
        ) {
            // add 部分失败可能留下未登记的残缺目录：目标路径创建前
            // 已确认不存在，只删这个目录本身（链接只删链接），再
            // 重试 --force 清登记；重试失败由下面的分支删除结果
            // 兜底报告（登记仍在则分支删不掉）。
            match path.symlink_metadata() {
                Ok(meta) => {
                    let removed = if workspace::linked(&meta) {
                        fs::remove_dir(path).or_else(|_| fs::remove_file(path))
                    } else {
                        fs::remove_dir_all(path)
                    };
                    match removed {
                        Ok(()) => {
                            let _ = git(
                                root,
                                &["worktree", "remove", "--force", &path.to_string_lossy()],
                            );
                        }
                        Err(remove_error) => failures.push(format!(
                            "强制移除工作树失败：{error:#}；删除残留目录也失败：{remove_error}"
                        )),
                    }
                }
                Err(metadata_error) if metadata_error.kind() == std::io::ErrorKind::NotFound => {
                    failures.push(format!("强制移除工作树失败：{error:#}"));
                }
                Err(metadata_error) => failures.push(format!(
                    "强制移除工作树失败：{error:#}；无法确认残留目录状态：{metadata_error}"
                )),
            }
        }
        // 分支是本次创建新建的（创建前已确认不存在），失败即删除，
        // 不留孤儿分支；add 在建分支前失败则无分支可删，跳过。
        match workspace::local_branch_refs(root) {
            Ok(refs) if refs.contains(&format!("refs/heads/{branch}")) => {
                if let Err(error) = git(root, &["branch", "-D", branch]) {
                    failures.push(format!("删除新建分支失败：{error:#}"));
                }
            }
            Ok(_) => {}
            Err(error) => failures.push(format!("确认新建分支状态失败：{error:#}")),
        }
        failures
    }

    pub(crate) fn allocate(&self, config: &Config) -> Result<(u16, Ports)> {
        let tasks = self.tasks()?;
        let slot = (0..1000)
            .find(|slot| !tasks.iter().any(|task| task.slot == Some(*slot)))
            .context("无可用槽位")?;
        let reserved = tasks
            .iter()
            .flat_map(|task| task.ports.values().copied())
            .collect();
        Ok((slot, config.allocate(slot, reserved)?))
    }

    pub(crate) fn check_worktree(&self, task: &Task) -> Result<()> {
        ensure!(task.managed, "仅支持受管工作树");
        ensure!(task.path.try_exists()?, "工作树目录已丢失");
        ensure!(
            task.path == self.home.join("wt").join(&task.id)
                && !workspace::linked(&task.path.symlink_metadata()?),
            "无法确认工作树归属"
        );
        let root = self.repo(&task.repo)?.root;
        let common = |path: &Path| {
            git(
                path,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
        };
        ensure!(common(&task.path)? == common(&root)?, "工作树仓库已变更");
        ensure!(
            git(&task.path, &["branch", "--show-current"])? == task.branch,
            "工作树分支已变更"
        );
        Ok(())
    }

    pub fn sleep(&self, key: &str) -> Result<()> {
        let _guard = self.workspace_lock()?;
        let task = self.task(key)?;
        ensure!(!self.active()?.contains_key(key), "请先停止任务");
        ensure!(
            !self
                .terminals
                .lock()
                .map_err(|_| anyhow::anyhow!("终端锁异常"))?
                .contains_key(key),
            "请先关闭终端"
        );
        ensure!(task.state != "SLEEPING_DONE", "任务已休眠或归档");
        ensure!(
            !task.ports.values().any(port_open),
            "任务端口仍被占用，未休眠"
        );
        self.check_worktree(&task)?;
        let mut db = self.db()?;
        let tx = db.transaction()?;
        transition(&tx, key, "SLEEPING_DONE", "已休眠")?;
        tx.execute(
            "UPDATE tasks SET slot=NULL,ports_json='{}' WHERE id=?",
            [key],
        )?;
        tx.commit()?;
        self.changed();
        Ok(())
    }

    pub fn wake(&self, key: &str) -> Result<()> {
        let _guard = self.workspace_lock()?;
        let task = self.task(key)?;
        ensure!(
            task.state == "SLEEPING_DONE" && task.slot.is_none(),
            "任务不可唤醒"
        );
        ensure!(!self.active()?.contains_key(key), "任务正在运行");
        self.check_worktree(&task)?;
        let config = self.trusted(&task.repo)?;
        let (slot, ports) = self.allocate(&config)?;
        let mut db = self.db()?;
        let tx = db.transaction()?;
        transition(&tx, key, "READY_FOR_REVIEW", "已唤醒")?;
        tx.execute(
            "UPDATE tasks SET slot=?,ports_json=? WHERE id=?",
            params![slot, serde_json::to_string(&ports)?, key],
        )?;
        tx.commit()?;
        self.changed();
        Ok(())
    }

    pub(crate) fn commit_task(&self, key: &str) -> Result<Task> {
        self.commit_task_with_config(key).map(|(task, _)| task)
    }

    pub(crate) fn commit_task_with_config(&self, key: &str) -> Result<(Task, Config)> {
        let task = self.task(key)?;
        ensure!(
            task.slot.is_some() && !self.active()?.contains_key(key) && !task.terminal_open,
            "请先唤醒任务、停止执行并关闭终端"
        );
        self.check_worktree(&task)?;
        let config = self.trusted(&task.repo)?;
        ensure!(
            task.branch == format!("vela/task-{key}"),
            "只允许提交受管任务分支"
        );
        Ok((task, config))
    }

    pub fn preview_commit(&self, key: &str) -> Result<workspace::CommitPreview> {
        let _guard = self.workspace_lock()?;
        workspace::preview_commit(&self.commit_task(key)?)
    }

    pub fn commit(&self, preview: &workspace::CommitPreview, message: &str) -> Result<String> {
        let _guard = self.workspace_lock()?;
        let task = self.commit_task(&preview.task)?;
        ensure!(!message.trim().is_empty(), "请输入提交说明");
        let oid = workspace::commit(&task, preview, message.trim())?;
        self.event(
            &task.id,
            "git.committed",
            json!({"commit":oid,"branch":task.branch}),
        )
        .with_context(|| format!("已提交 {oid}，写入审计记录失败"))?;
        Ok(oid)
    }

    pub(crate) fn check_checkpoint_worktree(&self, task: &Task) -> Result<()> {
        if task.managed {
            return self.check_worktree(task);
        }
        let root = self.repo(&task.repo)?.root;
        ensure!(
            task.path == root
                && task
                    .path
                    .symlink_metadata()
                    .is_ok_and(|meta| { meta.is_dir() && !workspace::linked(&meta) })
                && Path::new(&git(&task.path, &["rev-parse", "--show-toplevel"])?) == root,
            "无法确认本地工作区归属"
        );
        ensure!(
            !task.branch.is_empty()
                && git(&task.path, &["branch", "--show-current"])? == task.branch,
            "本地工作区分支已变更或处于游离状态"
        );
        Ok(())
    }

    pub fn checkpoint(&self, key: &str, restore: bool) -> Result<String> {
        let _guard = self.workspace_lock()?;
        let task = self.task(key)?;
        ensure!(!self.active()?.contains_key(key), "运行中的工作区不可变更");
        // 与 sleep/archive 一致拒绝终端打开时操作（issue #137）：
        // terminal_write 不持 workspace_lock，终端可在快照 add/write-tree
        // 与回滚 read-tree -m -u 期间并发写，造成快照撕裂或覆盖未入
        // 快照的改动。终端注册同样需要 workspace_lock，持锁期间不会有
        // 新终端插入。
        ensure!(
            !self
                .terminals
                .lock()
                .map_err(|_| anyhow::anyhow!("终端锁异常"))?
                .contains_key(key),
            "请先关闭终端"
        );
        ensure!(task.slot.is_some(), "请先唤醒任务");
        self.check_checkpoint_worktree(&task)?;
        self.trusted(&task.repo)?;
        let last: Option<String> = self
            .db()?
            .query_row(
                "SELECT git_ref FROM checkpoints WHERE task_id=? ORDER BY turn_index DESC LIMIT 1",
                [key],
                |row| row.get(0),
            )
            .optional()?;
        let restore_from = if restore {
            let last = last.context("没有检查点")?;
            workspace::check_checkpoint_restore(&task.path, &last)?;
            Some(last)
        } else {
            None
        };
        let turn: i64 = self.db()?.query_row(
            "SELECT COUNT(*)+1 FROM checkpoints WHERE task_id=?",
            [key],
            |row| row.get(0),
        )?;
        // 引用带唯一 id（issue #137）：只用 turn 时，DB 登记失败后重试
        // 会复用同一 turn/ref，静默覆盖未登记的安全快照。唯一引用让
        // 孤儿快照原样保留，重试另建新引用；workspace::checkpoint 的
        // update-ref 旧值守卫再兜底拒绝覆盖任何已有引用。
        let checkpoint = id();
        let reference = format!("refs/vela/checkpoints/{key}/{turn}-{checkpoint}");
        workspace::checkpoint(&task.path, &reference, false)?;
        let registered = (|| -> Result<()> {
            let mut db = self.db()?;
            let tx = db.transaction()?;
            append(
                &tx,
                key,
                "checkpoint.created",
                json!({"checkpointId":checkpoint,"gitRef":reference,"turnIndex":turn}),
            )?;
            tx.execute("INSERT INTO checkpoints(id,task_id,turn_index,git_ref,event_seq,created_at) VALUES(?,?,?,?,?,?)",params![checkpoint,key,turn,reference,tx.last_insert_rowid(),now()])?;
            tx.commit()?;
            Ok(())
        })();
        registered.with_context(|| {
            format!("检查点快照已保留在 {reference}，但登记失败；重试会创建新快照，不会覆盖它")
        })?;
        self.changed();
        if let Some(last) = restore_from {
            self.check_checkpoint_worktree(&task)?;
            workspace::checkpoint(&task.path, &last, true)?;
        }
        Ok(reference)
    }
}

fn activity_label(event: &Event) -> String {
    let text = |key: &str| {
        event
            .data
            .get(key)
            .and_then(|value| value.as_str())
            .unwrap_or("")
    };
    let plain = |value: &str| -> String {
        let trimmed = value.trim();
        let mut out: String = trimmed.chars().take(80).collect();
        if trimmed.chars().count() > 80 {
            out.push('…');
        }
        out
    };
    match event.kind.as_str() {
        "tool.call" => {
            let label = text("summaryLabel");
            let name = text("name");
            let raw = if !label.is_empty() { label } else { name };
            if raw.is_empty() {
                "工具调用".into()
            } else {
                plain(raw)
            }
        }
        "message.delta" => {
            if text("role") == "user" {
                "发送了消息".into()
            } else {
                let first = text("chunk")
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .unwrap_or("");
                if first.is_empty() {
                    "正在回复".into()
                } else {
                    plain(first)
                }
            }
        }
        "permission.request" => "等待批准".into(),
        "prompt.queued" => "排队中".into(),
        "prompt.dispatching" => "正在启动".into(),
        _ => String::new(),
    }
}
