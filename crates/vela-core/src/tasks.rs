//! 任务生命周期：投影查询、创建、休眠/唤醒、提交与检查点（issue #240 从 lib.rs 拆出）。

use super::{
    agent, append,
    catalog::{ensure_writable_dir, port_open},
    event_log, id, now, projection, transition, workspace, Core, Event, Task, TaskActivity,
};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::MutexGuard,
};
use workspace::{git, Config, Ports};

impl Core {
    pub fn diff(&self, task: &str) -> Result<String> {
        let entry = self.repo(&self.task(task)?.repo)?;
        ensure!(entry.is_git, "当前目录不是 Git 仓库，不支持 Diff");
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
        // helper 已退出的终端不算打开（issue #327），清理上报由
        // 下一次终端操作完成，这里只读投影不落事件。
        let live_terminals: std::collections::HashSet<String> = terminals
            .iter()
            .filter(|(_, (_, terminal))| !terminal.is_exited())
            .map(|(key, _)| key.clone())
            .collect();
        let mut states: HashMap<String, projection::RuntimeState> = HashMap::new();
        for (key, entry) in active.iter() {
            let mut state = projection::RuntimeState::live(
                entry
                    .work
                    .as_ref()
                    .is_some_and(|work| work.accepts_follow_up()),
                live_terminals.contains(key),
            );
            state.accepting_steers = Some(
                entry
                    .work
                    .as_ref()
                    .is_some_and(|work| entry.step_steering || work.accepts_steer()),
            );
            states.insert(key.clone(), state);
        }
        for key in live_terminals {
            states
                .entry(key)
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
        let mut rows = event_log::activity_rows(&*self.db()?)?;
        {
            let active = self.active()?;
            for row in &mut rows {
                if let Some(started) = active.get(&row.task).and_then(|entry| entry.started_at) {
                    row.started = started;
                }
            }
        }
        // 数据库锁和运行时锁均已释放，再解析事件、生成文案。
        let timestamp = now();
        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            let event = Event {
                task: row.task,
                seq: row.seq,
                kind: row.kind,
                data: serde_json::from_str(&row.payload)?,
            };
            result.push(TaskActivity {
                label: activity_label(&event),
                task: event.task,
                seq: event.seq,
                kind: event.kind,
                elapsed_ms: timestamp.saturating_sub(row.started).max(0),
            });
        }
        Ok(result)
    }

    pub fn events_tail(&self, task: &str, cursor: i64, limit: i64) -> Result<Vec<Event>> {
        crate::event_log::read_tail(&*self.db()?, task, cursor, limit.clamp(1, 5_000))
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
        let entry = self.repo(repo)?;
        ensure!(entry.is_git, "当前目录不是 Git 仓库，不支持分支操作");
        workspace::local_branch_refs(&entry.root)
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
        let entry = self.repo(repo)?;
        ensure!(
            !managed || entry.is_git,
            "普通文件夹不支持受管 Git 工作树，请关闭隔离模式"
        );
        let root = entry.root;
        let config = if managed {
            self.trusted(repo)?
        } else {
            Config::default()
        };
        // 普通文件夹没有 Git 工作树与分支；仅在 Git 仓库上启用隔离与基线分支。
        let base = if entry.is_git {
            workspace::worktree_base(&root, managed, base_ref)?
        } else {
            String::new()
        };
        let (slot, ports) = self.allocate(&config)?;
        let key = id()[..8].to_owned();
        let (path, branch, mode, exec) = if entry.is_git && managed {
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
                return Err(Self::with_create_cleanup(
                    error, &root, &target, &branch, &base,
                ));
            }
            (target, branch, "agents", "worktree")
        } else if entry.is_git {
            let branch = git(&root, &["branch", "--show-current"])?;
            (root.clone(), branch, "vela", "local")
        } else {
            ensure!(
                root.is_dir() && !workspace::linked(&root.symlink_metadata()?),
                "任务目录已丢失或被替换为链接"
            );
            // 注册时的写探针只证明当时可写：注册后目录变只读时，
            // 建任务必须当场拒绝，不能等执行阶段才失败（issue
            // #460）。仅普通文件夹分支复检，Git 分支不加。
            ensure_writable_dir(&root)?;
            (root.clone(), String::new(), "vela", "local")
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
            let selection = Self::default_model_in(&tx)?;
            tx.execute(
                "INSERT INTO sessions(id,task_id,engine_id,provider_id,model_id,created_at) VALUES('session-'||?1,?1,?2,?3,?4,?5)",
                params![
                    key,
                    engine,
                    selection.as_ref().map(|model| &model.provider_id),
                    selection.as_ref().map(|model| &model.model_id),
                    now()
                ],
            )?;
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
                return Err(Self::with_create_cleanup(
                    error, &root, &path, &branch, &base,
                ));
            }
            return Err(error);
        }
        self.changed();
        Ok(key)
    }

    /// 创建失败后清理本次新建的工作树与分支，保留原始错误
    /// （issue #169）。清理本身失败时把残留位置与原因附在原始
    /// 错误之后，不再像旧代码那样用清理错误掩盖原始错误。
    /// `expected_oid` 是本次创建的 base 提交：新建分支理应仍
    /// 指向它，清理据此核对所有权（issue #376）。
    pub(crate) fn with_create_cleanup(
        error: anyhow::Error,
        root: &Path,
        path: &Path,
        branch: &str,
        expected_oid: &str,
    ) -> anyhow::Error {
        let failures = Self::cleanup_failed_create(root, path, branch, expected_oid);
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

    pub(crate) fn cleanup_failed_create(
        root: &Path,
        path: &Path,
        branch: &str,
        expected_oid: &str,
    ) -> Vec<String> {
        let mut failures = Vec::new();
        let reference = format!("refs/heads/{branch}");
        // 预检（路径/分支不存在）与 `worktree add` 非原子，外部
        // 进程可在窗口内抢建同名目录或分支（issue #376）。清理
        // 前先核对所有权：只有登记表里该路径挂的正是本次分支，
        // 或目录内 `.git` 回指本仓登记时，才删除目录；确认不了
        // 的只报告残留，绝不按路径存在即删。
        // 分支仍指向 base 也是所有权证据之一，必须在任何破坏性
        // 删除之前核对（issue #490）：外部以同名分支登记工作树
        // 并推进分支（或 prepare 期间有人在该目录提交）时，旧
        // 顺序先 --force 删工作树、后核 oid，未提交文件已丢才
        // 发现不符。oid 不符、分支不存在或核对失败时整段只报告
        // 不删工作树（分支删除在下方另行复核）。核对与删除之间
        // 仍有 TOCTOU 窗口：窗口内推进分支仍可能被删，git 没有
        // 原子手段条件化 `worktree remove`，此处只能缩小窗口。
        let worktree_delete_blocked = match workspace::local_branch_refs(root) {
            Ok(refs) if refs.contains(&reference) => {
                match git(root, &["rev-parse", "--verify", "--quiet", &reference]) {
                    Ok(oid) if oid == expected_oid => None,
                    Ok(oid) => Some(format!(
                        "分支 {branch} 当前指向 {oid}，与本次创建的 {expected_oid} 不一致，未删除工作树目录"
                    )),
                    Err(error) => Some(format!(
                        "确认新建分支指向失败，未删除工作树目录：{error:#}"
                    )),
                }
            }
            Ok(_) => Some(format!(
                "分支 {branch} 不存在，无法确认工作树属于本次创建，未删除工作树目录"
            )),
            Err(error) => Some(format!(
                "确认新建分支状态失败，未删除工作树目录：{error:#}"
            )),
        };
        match Self::registered_worktree_branch(root, path) {
            Ok(Some(registered))
                if registered.as_deref() == Some(reference.as_str())
                    && worktree_delete_blocked.is_some() =>
            {
                if let Some(blocked) = &worktree_delete_blocked {
                    failures.push(blocked.clone());
                }
            }
            Ok(Some(registered)) if registered.as_deref() == Some(reference.as_str()) => {
                // prepare 可能已复制未跟踪文件（如 .env.local），
                // 普通 `worktree remove` 必被拒绝，必须 --force；
                // 目录已被手动删除时 --force 同样能清掉登记。
                if let Err(error) = git(
                    root,
                    &["worktree", "remove", "--force", &path.to_string_lossy()],
                ) {
                    // 登记与分支均属本次创建，残留目录可删（链接
                    // 只删链接本身），再重试 --force 清登记。
                    match path.symlink_metadata() {
                        Ok(meta) => {
                            let removed = if workspace::linked(&meta) {
                                fs::remove_dir(path).or_else(|_| fs::remove_file(path))
                            } else {
                                fs::remove_dir_all(path)
                            };
                            match removed {
                                Ok(()) => {
                                    // 重试仍失败（如登记被 lock）时
                                    // 登记残留，必须报告，不能吞掉
                                    // （PR #484 审核 P2）：否则下方
                                    // 条件删分支会把仍被残留登记
                                    // 检出的分支删掉，留 HEAD 悬空
                                    // 的孤儿登记且无任何说明。
                                    if let Err(retry_error) = git(
                                        root,
                                        &[
                                            "worktree",
                                            "remove",
                                            "--force",
                                            &path.to_string_lossy(),
                                        ],
                                    ) {
                                        failures.push(format!(
                                            "强制移除工作树失败：{error:#}；残留目录已删除，重试移除登记仍失败：{retry_error:#}"
                                        ));
                                    }
                                }
                                Err(remove_error) => failures.push(format!(
                                    "强制移除工作树失败：{error:#}；删除残留目录也失败：{remove_error}"
                                )),
                            }
                        }
                        Err(metadata_error)
                            if metadata_error.kind() == std::io::ErrorKind::NotFound =>
                        {
                            failures.push(format!("强制移除工作树失败：{error:#}"));
                        }
                        Err(metadata_error) => failures.push(format!(
                            "强制移除工作树失败：{error:#}；无法确认残留目录状态：{metadata_error}"
                        )),
                    }
                }
            }
            Ok(Some(registered)) => {
                failures.push(format!(
                    "工作树路径已被其他登记占用（{}），未删除该目录",
                    registered.as_deref().unwrap_or("游离 HEAD")
                ));
            }
            Ok(None) => match path.symlink_metadata() {
                // 未登记残留同样先核 oid（issue #490）：`.git`
                // 回指本仓登记但分支已被推进时，只报告不删。
                Ok(meta)
                    if !workspace::linked(&meta)
                        && meta.is_dir()
                        && Self::worktree_dir_belongs_to_repo(root, path, &reference)
                        && worktree_delete_blocked.is_some() =>
                {
                    if let Some(blocked) = &worktree_delete_blocked {
                    failures.push(blocked.clone());
                }
                }
                // add 部分失败可能留下未登记的残缺目录：`.git`
                // 回指本仓登记才证明是本次创建的残留，可删。
                Ok(meta)
                    if !workspace::linked(&meta)
                        && meta.is_dir()
                        && Self::worktree_dir_belongs_to_repo(root, path, &reference) =>
                {
                    match fs::remove_dir_all(path) {
                        Ok(()) => {
                            // 删目录不清 `.git/worktrees/` 登记：
                            // 若登记仍在（prunable 孤儿），报告
                            // 残留位置，不静默留下（PR #484
                            // 审核 P3）。不跑 `worktree prune`，
                            // 它会连带清掉其他 prunable 登记。
                            match Self::branch_checked_out_at(root, &reference) {
                                Ok(Some(registered)) => failures.push(format!(
                                    "残留目录已删除，但工作树登记仍残留（{}），未清理登记",
                                    registered.display()
                                )),
                                Ok(None) => {}
                                Err(error) => failures.push(format!(
                                    "残留目录已删除，确认工作树登记状态失败：{error:#}"
                                )),
                            }
                        }
                        Err(remove_error) => {
                            failures.push(format!("删除残留目录失败：{remove_error}"));
                        }
                    }
                }
                Ok(_) => failures
                    .push("残留路径无法确认属于本次创建（无本仓登记或 .git 回指），未删除".into()),
                // 路径与登记都不存在：add 在建目录前已失败，
                // 没有残留可清。
                Err(metadata_error) if metadata_error.kind() == std::io::ErrorKind::NotFound => {}
                Err(metadata_error) => {
                    failures.push(format!("无法确认残留目录状态：{metadata_error}"));
                }
            },
            Err(error) => {
                failures.push(format!("确认工作树登记失败，未删除残留目录：{error:#}"));
            }
        }
        // 分支只在仍指向本次创建的 base 提交时才条件删除
        // （issue #376）：外部抢建同名分支、或在失败窗口内用
        // update-ref 推进了该分支时，指向已变，只报告不删；
        // `update-ref -d <ref> <oid>` 的旧值条件同时关掉核对
        // 与删除之间的竞态。add 在建分支前失败则无分支可删。
        // plumbing 删除没有旧 `branch -D` 的检出保护：删前用
        // porcelain 复查无任何工作树仍检出该分支（自有登记
        // 移除失败的残留、或外部在别处检出），有则只报告
        // 不删，避免把工作树 HEAD 删到悬空（PR #484 审核
        // P2）。登记已成功移除时复查无此分支，正常删除。
        match workspace::local_branch_refs(root) {
            Ok(refs) if refs.contains(&reference) => {
                match git(root, &["rev-parse", "--verify", "--quiet", &reference]) {
                    Ok(oid) if oid == expected_oid => {
                        match Self::branch_checked_out_at(root, &reference) {
                            Ok(Some(checked_out)) => failures.push(format!(
                                "分支 {branch} 仍被工作树 {} 检出，未删除分支",
                                checked_out.display()
                            )),
                            Ok(None) => {
                                if let Err(error) =
                                    git(root, &["update-ref", "-d", &reference, expected_oid])
                                {
                                    failures.push(format!("删除新建分支失败：{error:#}"));
                                }
                            }
                            Err(error) => failures
                                .push(format!("确认分支检出状态失败，未删除分支：{error:#}")),
                        }
                    }
                    Ok(oid) => failures.push(format!(
                        "分支 {branch} 当前指向 {oid}，与本次创建的 {expected_oid} 不一致，未删除"
                    )),
                    Err(error) => {
                        failures.push(format!("确认新建分支指向失败，未删除：{error:#}"));
                    }
                }
            }
            Ok(_) => {}
            Err(error) => failures.push(format!("确认新建分支状态失败：{error:#}")),
        }
        failures
    }

    /// 登记表全部条目（工作树路径，登记的完整分支引用；
    /// 游离 HEAD / bare 为 None）。
    fn registered_worktrees(root: &Path) -> Result<Vec<(PathBuf, Option<String>)>> {
        // `-z`：路径不做 C 风格引用转义（非 ASCII 路径在普通
        // porcelain 下会被引号/octal 转义，永远匹配不上），
        // 属性以 NUL 分隔、条目间为空段（PR #484 审核 P3）。
        let list = git(root, &["worktree", "list", "--porcelain", "-z"])?;
        let mut entries = Vec::new();
        let mut current_path: Option<PathBuf> = None;
        let mut current_branch: Option<String> = None;
        for line in list.split('\0').chain([""]) {
            if line.is_empty() {
                if let Some(registered) = current_path.take() {
                    entries.push((registered, current_branch.take()));
                } else {
                    current_branch = None;
                }
            } else if let Some(registered) = line.strip_prefix("worktree ") {
                current_path = Some(PathBuf::from(registered));
            } else if let Some(branch) = line.strip_prefix("branch ") {
                current_branch = Some(branch.to_owned());
            }
        }
        Ok(entries)
    }

    /// 登记表中 `path` 对应的工作树分支：`Ok(None)` 表示未
    /// 登记，`Ok(Some(None))` 表示登记为游离 HEAD / bare，
    /// `Ok(Some(Some(ref)))` 是登记的完整分支引用。
    fn registered_worktree_branch(root: &Path, path: &Path) -> Result<Option<Option<String>>> {
        for (registered, branch) in Self::registered_worktrees(root)? {
            if Self::same_path(&registered, path) {
                return Ok(Some(branch));
            }
        }
        Ok(None)
    }

    /// 登记表中检出 `reference` 的工作树路径（无则 None）。
    fn branch_checked_out_at(root: &Path, reference: &str) -> Result<Option<PathBuf>> {
        Ok(Self::registered_worktrees(root)?
            .into_iter()
            .find(|(_, branch)| branch.as_deref() == Some(reference))
            .map(|(path, _)| path))
    }

    fn same_path(left: &Path, right: &Path) -> bool {
        if let (Ok(left), Ok(right)) = (left.canonicalize(), right.canonicalize()) {
            return left == right;
        }
        if cfg!(windows) {
            Self::normalize_windows_path(left) == Self::normalize_windows_path(right)
        } else {
            left == right
        }
    }

    /// Windows 路径归一化：目录已被删时 canonicalize 双双
    /// 失败，而 `git worktree list --porcelain` 输出正斜杠
    /// 长名路径、target 是 `PathBuf::push` 拼出的反斜杠
    /// 路径（还可能含 8.3 短名组件，如 TEMP 下的
    /// `RUNNER~1`），只比小写永不相等，自有登记会被漏认
    /// 成未登记、清理静默漏报残留（PR #484 审核 P2）。
    /// 先对最长已存在祖先 canonicalize（解析短名/链接/
    /// 大小写）再拼回已删尾部，最后统一分隔符、去掉
    /// `\\?\` 前缀与尾部分隔符、小写比较。
    fn normalize_windows_path(path: &Path) -> String {
        let mut ancestor = path;
        let mut tail: Vec<std::ffi::OsString> = Vec::new();
        let resolved = loop {
            if let Ok(canonical) = ancestor.canonicalize() {
                let mut resolved = canonical;
                for component in tail.iter().rev() {
                    resolved.push(component);
                }
                break resolved;
            }
            match (ancestor.parent(), ancestor.file_name()) {
                (Some(parent), Some(name)) => {
                    tail.push(name.to_owned());
                    ancestor = parent;
                }
                _ => break path.to_owned(),
            }
        };
        let text = resolved.to_string_lossy().replace('/', "\\");
        let mut normalized = if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
            format!("\\\\{rest}")
        } else if let Some(rest) = text.strip_prefix("\\\\?\\") {
            rest.to_owned()
        } else {
            text
        };
        // 去尾部分隔符，但保留根路径本身（`c:\`、`\\`）。
        while normalized.len() > 1 && normalized.ends_with('\\') && !normalized.ends_with(":\\") {
            normalized.pop();
        }
        normalized.to_lowercase()
    }

    /// 未登记的残留目录是否属于本次创建：目录内 `.git` 文件
    /// 指向本仓 common dir 的 `worktrees/` 登记，登记的回指
    /// 文件指回该目录，且登记的 HEAD 正是本次分支，才算
    /// 证明（issue #376；HEAD 核对见 PR #484 审核 P3）。
    fn worktree_dir_belongs_to_repo(root: &Path, path: &Path, reference: &str) -> bool {
        let dot_git = path.join(".git");
        let Ok(meta) = dot_git.symlink_metadata() else {
            return false;
        };
        if workspace::linked(&meta) || !meta.is_file() {
            return false;
        }
        let Ok(content) = fs::read_to_string(&dot_git) else {
            return false;
        };
        let Some(gitdir) = content.trim().strip_prefix("gitdir:") else {
            return false;
        };
        let gitdir = gitdir.trim();
        if gitdir.is_empty() {
            return false;
        }
        let gitdir_path = if Path::new(gitdir).is_absolute() {
            PathBuf::from(gitdir)
        } else {
            path.join(gitdir)
        };
        let Ok(gitdir) = gitdir_path.canonicalize() else {
            return false;
        };
        let Ok(common) = git(
            root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        ) else {
            return false;
        };
        let Ok(common) = Path::new(&common).canonicalize() else {
            return false;
        };
        if !gitdir.starts_with(common.join("worktrees")) {
            return false;
        }
        let Ok(head) = fs::read_to_string(gitdir.join("HEAD")) else {
            return false;
        };
        if head.trim() != format!("ref: {reference}") {
            return false;
        }
        let Ok(back) = fs::read_to_string(gitdir.join("gitdir")) else {
            return false;
        };
        let Ok(back) = Path::new(back.trim()).canonicalize() else {
            return false;
        };
        let Ok(path) = path.canonicalize() else {
            return false;
        };
        back.parent() == Some(path.as_path())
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
        ensure!(
            self.repo(&task.repo)?.is_git,
            "当前目录不是 Git 仓库，不支持工作树操作"
        );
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

    /// 休眠/唤醒只校验任务目录本身，普通文件夹不要求 Git 工作树。
    /// `require_writable` 只给 wake：普通文件夹休眠后目录变只读，
    /// 唤醒必须当场拒绝（issue #460）；sleep 不要求可写，目录变
    /// 只读也要能休眠，不能把任务卡在无法收尾的状态。Git 分支
    /// 不做写探针，与建任务口径一致。
    pub(crate) fn check_task_directory(&self, task: &Task, require_writable: bool) -> Result<()> {
        let entry = self.repo(&task.repo)?;
        if entry.is_git {
            return self.check_worktree(task);
        }
        ensure!(
            task.path == entry.root
                && task.path.is_dir()
                && !workspace::linked(&task.path.symlink_metadata()?),
            "任务目录已丢失或被替换为链接"
        );
        if require_writable {
            ensure_writable_dir(&task.path)?;
        }
        Ok(())
    }

    pub fn sleep(&self, key: &str) -> Result<()> {
        let _guard = self.workspace_lock()?;
        let task = self.task(key)?;
        ensure!(!self.active()?.contains_key(key), "请先停止任务");
        ensure!(!self.has_live_terminal(key)?, "请先关闭终端");
        ensure!(task.state != "SLEEPING_DONE", "任务已休眠或归档");
        ensure!(
            !task.ports.values().any(port_open),
            "任务端口仍被占用，未休眠"
        );
        self.check_task_directory(&task, false)?;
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
        self.check_task_directory(&task, true)?;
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
        let entry = self.repo(&task.repo)?;
        ensure!(
            entry.is_git,
            "当前目录不是 Git 仓库，不支持 Checkpoint 与提交"
        );
        let root = entry.root;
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
        ensure!(!self.has_live_terminal(key)?, "请先关闭终端");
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
