//! 合并队列：把受管任务分支按入队顺序集成到主仓库当前分支。
//!
//! 快照显示目标分支的首父提交图、每个任务分支相对目标的提交与增删统计，
//! 以及状态（`merged` / `conflicts` / `missing` / `merging` / `queued` / `ready`）。
//! 归档任务只参与图展示（`active: false`，`task` 与 `title` 为 `None`）：
//! 只有未归档的受管任务可以入队、审批和集成。审批同时绑定目标 HEAD 与
//! 分支 HEAD，集成前复核队列成员、当前分支与被忽略文件碰撞。所有 Git 调用
//! 都经 `workspace` 包装器，审批必须显式通过，绝不删除用户分支或工作树。

use crate::{
    delivery, event_log, jobs,
    turn_lifecycle::{cancel_channel, CancelSignal},
    workspace::{self, git},
    Core, Task,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::HashSet, fs, path::Path, sync::Arc, time::Duration};

const MAX_TARGET_COMMITS: usize = 48;
const MAX_BRANCH_COMMITS: usize = 16;
const MAX_CONFLICT_FILES: usize = 20;
const MAX_SNAPSHOT_BRANCHES: usize = 24;
const MAX_REPORT_LINES: usize = 8;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeQueueCommit {
    pub sha: String,
    pub subject: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeQueueEntry {
    pub task: Option<String>,
    pub title: Option<String>,
    pub active: bool,
    pub branch: String,
    pub head: String,
    pub base: String,
    pub base_index: usize,
    pub commits: Vec<MergeQueueCommit>,
    pub commit_count: u64,
    pub additions: u64,
    pub deletions: u64,
    pub status: String,
    pub conflict_files: Vec<String>,
    pub position: Option<u64>,
    pub lane: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeQueueSnapshot {
    pub repo: String,
    pub target: String,
    pub target_head: String,
    pub merging: Option<String>,
    pub target_commits: Vec<MergeQueueCommit>,
    pub entries: Vec<MergeQueueEntry>,
    pub message: Option<String>,
}

fn parse_log(stdout: &str) -> Result<Vec<MergeQueueCommit>> {
    let mut commits = Vec::new();
    for line in stdout.lines() {
        let (sha, subject) = line
            .split_once('\x1f')
            .with_context(|| format!("Git log 输出格式异常：{line}"))?;
        ensure!(
            !sha.is_empty() && sha.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Git log 输出 commit 异常：{sha}"
        );
        commits.push(MergeQueueCommit {
            sha: sha.to_owned(),
            subject: subject.to_owned(),
        });
    }
    Ok(commits)
}

/// 解析 `git diff --numstat` 输出：二进制文件的两列是 `-`，跳过不计数。
fn parse_numstat(stdout: &str) -> Result<(u64, u64)> {
    let mut additions = 0u64;
    let mut deletions = 0u64;
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut fields = line.split_whitespace();
        let (Some(add), Some(del), Some(_path)) = (fields.next(), fields.next(), fields.next())
        else {
            bail!("Git diff --numstat 输出格式异常：{line}");
        };
        if add != "-" {
            additions = additions.saturating_add(
                add.parse::<u64>()
                    .with_context(|| format!("numstat 新增数无效：{add}"))?,
            );
        }
        if del != "-" {
            deletions = deletions.saturating_add(
                del.parse::<u64>()
                    .with_context(|| format!("numstat 删除数无效：{del}"))?,
            );
        }
    }
    Ok((additions, deletions))
}

/// `git merge-tree --write-tree --name-only` 第一行是树对象，随后是冲突文件
/// 列表（以空行结束，空行后是 informational 信息），最多保留 20 个文件。
fn parse_merge_tree_conflicts(stdout: &str) -> Result<Vec<String>> {
    let mut lines = stdout.lines();
    let tree = lines.next().context("Git merge-tree 输出缺少树对象")?;
    ensure!(
        !tree.is_empty() && tree.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Git merge-tree 输出树对象异常：{tree}"
    );
    let mut files = Vec::new();
    for line in lines {
        if line.trim().is_empty() || files.len() >= MAX_CONFLICT_FILES {
            break;
        }
        files.push(line.to_owned());
    }
    Ok(files)
}

fn merge_tree_conflicts(root: &Path, target: &str, branch: &str) -> Result<Vec<String>> {
    let output = workspace::git_raw_output(
        root,
        &["merge-tree", "--write-tree", "--name-only", target, branch],
    )?;
    let code = output.status.code();
    // 0 = 无冲突，1 = 有冲突（冲突文件在 stdout），其它退出码是异常。
    ensure!(
        matches!(code, Some(0) | Some(1)),
        "Git merge-tree 失败（退出码 {code:?}）：{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let stdout = String::from_utf8(output.stdout).context("Git merge-tree 输出不是 UTF-8")?;
    let files = parse_merge_tree_conflicts(&stdout)?;
    ensure!(
        code != Some(1) || !files.is_empty(),
        "Git merge-tree 报告冲突但未给出冲突文件"
    );
    Ok(files)
}

fn is_ancestor(root: &Path, branch: &str, target: &str) -> Result<bool> {
    let output = workspace::git_raw_output(root, &["merge-base", "--is-ancestor", branch, target])?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        code => bail!(
            "Git merge-base --is-ancestor 失败（退出码 {code:?}）：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
}

fn derive_status(ancestor: bool, conflicts: bool, queued: bool, merging: bool) -> &'static str {
    if merging {
        "merging"
    } else if ancestor {
        "merged"
    } else if conflicts {
        "conflicts"
    } else if queued {
        "queued"
    } else {
        "ready"
    }
}

fn assign_lanes(entries: &mut [MergeQueueEntry]) {
    // 稳定顺序：活跃任务优先，其次入队顺序，最后按分支名定序。lane 从 1 开始。
    entries.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then(
                a.position
                    .unwrap_or(u64::MAX)
                    .cmp(&b.position.unwrap_or(u64::MAX)),
            )
            .then(a.branch.cmp(&b.branch))
    });
    for (index, entry) in entries.iter_mut().enumerate() {
        entry.lane = index + 1;
    }
}

/// 当前检出分支；游离 HEAD 返回 `"HEAD"`，避免把目标显示成默认分支却快进到游离提交。
fn target_branch(root: &Path) -> Result<String> {
    let current = git(root, &["branch", "--show-current"])?;
    if !current.is_empty() && !current.starts_with('-') {
        return Ok(current);
    }
    Ok("HEAD".to_owned())
}

fn current_branch(root: &Path) -> Result<String> {
    git(root, &["branch", "--show-current"])
}

/// 只解析本地 `refs/heads/<branch>`，避免分支名与标签或任意修订冲突。
fn resolve_branch_head(root: &Path, branch: &str) -> Result<String> {
    git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("refs/heads/{branch}"),
        ],
    )
}

fn queued_branches(db: &Connection, repo_id: &str) -> Result<Vec<String>> {
    let mut stmt =
        db.prepare("SELECT branch FROM merge_queue WHERE repo_id=?1 ORDER BY position, branch")?;
    let rows = stmt
        .query_map([repo_id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn is_queued(core: &Core, repo_id: &str, branch: &str) -> Result<bool> {
    Ok(core.db()?.query_row(
        "SELECT EXISTS(SELECT 1 FROM merge_queue WHERE repo_id=?1 AND branch=?2)",
        params![repo_id, branch],
        |row| row.get::<_, bool>(0),
    )?)
}

fn queue_positions(
    db: &Connection,
    repo_id: &str,
) -> Result<std::collections::HashMap<String, u64>> {
    let mut stmt = db.prepare("SELECT branch, position FROM merge_queue WHERE repo_id=?1")?;
    let rows = stmt.query_map([repo_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, u64>(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

struct BranchSource {
    branch: String,
    task: Option<String>,
    title: Option<String>,
    active: bool,
}

/// 活跃任务在前、归档任务在后；同名分支保留先出现的一条（活跃优先）。
/// 归档任务只用于图展示，因此 `task`/`title` 为 `None`。
fn branch_sources(db: &Connection, repo_id: &str) -> Result<Vec<BranchSource>> {
    let mut stmt = db.prepare(
        "SELECT id, branch_name, title, (worktree_path IS NOT NULL) FROM tasks \
         WHERE repo_id=?1 AND branch_name IS NOT NULL \
         ORDER BY (worktree_path IS NOT NULL) DESC, updated_at DESC, id",
    )?;
    let rows = stmt.query_map([repo_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, bool>(3)?,
        ))
    })?;
    let mut sources = Vec::new();
    let mut seen = HashSet::new();
    for (id, branch, title, active) in rows.collect::<rusqlite::Result<Vec<_>>>()? {
        if !seen.insert(branch.clone()) {
            continue;
        }
        sources.push(BranchSource {
            branch,
            task: active.then_some(id),
            title: active.then_some(title),
            active,
        });
    }
    Ok(sources)
}

/// 入队分支与活跃任务优先展示，防止归档任务挤占上限导致队首不可见。
fn select_snapshot_sources(
    mut sources: Vec<BranchSource>,
    positions: &std::collections::HashMap<String, u64>,
) -> (Vec<BranchSource>, bool) {
    sources.sort_by(|a, b| {
        let rank = |source: &BranchSource| match positions.get(&source.branch) {
            Some(position) => (0u8, *position),
            None if source.active => (1, 0),
            None => (2, 0),
        };
        rank(a).cmp(&rank(b)).then(a.branch.cmp(&b.branch))
    });
    let truncated = sources.len() > MAX_SNAPSHOT_BRANCHES;
    sources.truncate(MAX_SNAPSHOT_BRANCHES);
    (sources, truncated)
}

fn active_task_for_branch(core: &Core, repo_id: &str, branch: &str) -> Result<Option<Task>> {
    Ok(core
        .tasks()?
        .into_iter()
        .find(|task| task.repo == repo_id && task.branch == branch && task.managed))
}

/// 集成检查步骤先于审批解析：审批文案只承诺真实会执行的检查。
fn merge_queue_steps(config: &workspace::Config) -> Result<&[workspace::Step]> {
    if config.verify.contains_key("integration") {
        delivery::integration_steps(config)
    } else {
        Ok(&[])
    }
}

fn approval_target(
    branch: &str,
    branch_head: &str,
    target: &str,
    target_head: &str,
    steps: &[workspace::Step],
) -> String {
    let checks = if steps.is_empty() {
        "合并".to_owned()
    } else {
        format!(
            "合并 + {}",
            steps
                .iter()
                .map(|step| step.name.as_str())
                .collect::<Vec<_>>()
                .join(" + ")
        )
    };
    format!("merge-queue:{branch}@{branch_head} → {target}@{target_head}：{checks}")
}

/// 本地被 Git 忽略的未跟踪文件（展开忽略目录，逐文件列出）。
fn ignored_untracked_paths(root: &Path) -> Result<HashSet<String>> {
    let listed = git(
        root,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "-z",
        ],
    )?;
    Ok(listed
        .split_terminator('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

fn changed_paths(root: &Path, old: &str, new: &str) -> Result<HashSet<String>> {
    let listed = git(root, &["diff", "--name-only", "-z", old, new])?;
    Ok(listed
        .split_terminator('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

/// 快进会覆盖与被忽略本地文件同名的路径；命中时响亮报错，绝不静默覆盖。
fn ensure_no_ignored_collisions(root: &Path, old: &str, new: &str) -> Result<()> {
    let ignored = ignored_untracked_paths(root)?;
    if ignored.is_empty() {
        return Ok(());
    }
    let changed = changed_paths(root, old, new)?;
    let mut hits: Vec<String> = ignored.intersection(&changed).cloned().collect();
    hits.sort();
    ensure!(
        hits.is_empty(),
        "以下被忽略的本地文件会被合并覆盖，请先备份或移走：{}",
        hits.iter()
            .take(MAX_CONFLICT_FILES)
            .cloned()
            .collect::<Vec<_>>()
            .join("、")
    );
    Ok(())
}

fn dequeue_by_branch(core: &Core, repo_id: &str, branch: &str) -> Result<()> {
    let removed = core.db()?.execute(
        "DELETE FROM merge_queue WHERE repo_id=?1 AND branch=?2",
        params![repo_id, branch],
    )?;
    ensure!(removed == 1, "分支不在合并队列中：{branch}");
    if let Some(task) = active_task_for_branch(core, repo_id, branch)? {
        core.event(&task.id, "merge_queue.dequeued", json!({"branch":branch}))?;
    }
    Ok(())
}

impl Core {
    pub fn merge_queue(&self, repo: &str) -> Result<MergeQueueSnapshot> {
        // 纯只读快照：不持有 workspace_lock，逐个分支的 Git 读取不会阻塞提交或归档。
        let repository = self.repo(repo)?;
        let root = repository.root;
        let target = target_branch(&root)?;
        let target_head = git(&root, &["rev-parse", "HEAD"])?;
        let log = git(
            &root,
            &[
                "log",
                "--first-parent",
                "--format=%h%x1f%s",
                "-n",
                &MAX_TARGET_COMMITS.to_string(),
                &target,
            ],
        )?;
        let mut target_commits = parse_log(&log)?;
        target_commits.reverse();

        let merging = self
            .merge_merging
            .lock()
            .map_err(|_| anyhow!("合并队列锁异常"))?
            .as_ref()
            .filter(|(id, branch)| id == &repository.id && !branch.is_empty())
            .map(|(_, branch)| branch.clone());

        let (sources, positions) = {
            let db = self.db()?;
            let mut sources = branch_sources(&db, &repository.id)?;
            let positions = queue_positions(&db, &repository.id)?;
            for branch in positions.keys() {
                if !sources.iter().any(|source| source.branch == *branch) {
                    sources.push(BranchSource {
                        branch: branch.clone(),
                        task: None,
                        title: None,
                        active: false,
                    });
                }
            }
            (sources, positions)
        };
        let (sources, truncated) = select_snapshot_sources(sources, &positions);

        let mut entries = Vec::with_capacity(sources.len());
        for source in sources {
            let position = positions.get(&source.branch).copied();
            let head = match resolve_branch_head(&root, &source.branch) {
                Ok(head) => head,
                // 已删分支若仍在队列中，保留占位行以便出队，绝不卡住队首。
                Err(_) if position.is_some() => {
                    entries.push(MergeQueueEntry {
                        task: source.task,
                        title: source.title,
                        active: source.active,
                        branch: source.branch,
                        head: String::new(),
                        base: String::new(),
                        base_index: 0,
                        commits: Vec::new(),
                        commit_count: 0,
                        additions: 0,
                        deletions: 0,
                        status: "missing".into(),
                        conflict_files: Vec::new(),
                        position,
                        lane: 0,
                    });
                    continue;
                }
                Err(_) => continue,
            };
            let base = match git(&root, &["merge-base", &target, &head]) {
                Ok(base) => base,
                Err(_) => continue,
            };
            let commit_count = git(&root, &["rev-list", "--count", &format!("{base}..{head}")])?
                .parse::<u64>()
                .context("rev-list --count 输出无效")?;
            let numstat = git(&root, &["diff", "--numstat", &base, &head])?;
            let (additions, deletions) = parse_numstat(&numstat)?;
            let log = git(
                &root,
                &[
                    "log",
                    "--format=%h%x1f%s",
                    "-n",
                    &MAX_BRANCH_COMMITS.to_string(),
                    &format!("{base}..{head}"),
                ],
            )?;
            let mut commits = parse_log(&log)?;
            commits.reverse();
            let base_short = git(&root, &["rev-parse", "--short", &base])?;
            let base_index = target_commits
                .iter()
                .position(|commit| commit.sha == base_short)
                .unwrap_or(0);

            let ancestor = is_ancestor(&root, &head, &target)?;
            let conflict_files = if ancestor {
                Vec::new()
            } else {
                merge_tree_conflicts(&root, &target, &head)?
            };
            let status = derive_status(
                ancestor,
                !conflict_files.is_empty(),
                position.is_some(),
                merging.as_deref() == Some(source.branch.as_str()),
            )
            .to_owned();
            entries.push(MergeQueueEntry {
                task: source.task,
                title: source.title,
                active: source.active,
                branch: source.branch,
                head,
                base,
                base_index,
                commits,
                commit_count,
                additions,
                deletions,
                status,
                conflict_files,
                position,
                lane: 0,
            });
        }
        assign_lanes(&mut entries);
        let mut message = event_log::latest_merge_queue_report(&*self.db()?, &repository.id)?;
        if truncated {
            let note = format!("仅显示前 {MAX_SNAPSHOT_BRANCHES} 个分支");
            message = Some(match message {
                Some(report) => format!("{report}（{note}）"),
                None => note,
            });
        }
        Ok(MergeQueueSnapshot {
            repo: repository.id,
            target,
            target_head,
            merging,
            target_commits,
            entries,
            message,
        })
    }

    pub fn merge_queue_enqueue(&self, task: &str) -> Result<()> {
        let _guard = self.workspace_lock()?;
        let task = self.commit_task(task)?;
        ensure!(
            task.managed && task.slot.is_some() && task.state != "SLEEPING_DONE",
            "只有活跃的受管任务可以入队"
        );
        let root = self.repo(&task.repo)?.root;
        ensure!(
            workspace::local_branch_refs(&root)?.contains(&format!("refs/heads/{}", task.branch)),
            "任务分支不存在：{}",
            task.branch
        );
        let position = {
            let db = self.db()?;
            db.execute(
                "INSERT OR IGNORE INTO merge_queue(repo_id, branch, position, enqueued_at) \
                 SELECT ?1, ?2, COALESCE(MAX(position),0)+1, ?3 FROM merge_queue WHERE repo_id=?1",
                params![task.repo, task.branch, crate::now()],
            )?;
            db.query_row(
                "SELECT position FROM merge_queue WHERE repo_id=?1 AND branch=?2",
                params![task.repo, task.branch],
                |row| row.get::<_, u64>(0),
            )?
        };
        self.event(
            &task.id,
            "merge_queue.enqueued",
            json!({"branch":task.branch,"position":position}),
        )?;
        Ok(())
    }

    /// 接受任务 ID 或分支名：归档任务与已删分支的残留条目也能出队，不卡住队首。
    pub fn merge_queue_dequeue(&self, key: &str) -> Result<()> {
        let _guard = self.workspace_lock()?;
        if let Some(task) = self.tasks()?.into_iter().find(|task| task.id == key) {
            return dequeue_by_branch(self, &task.repo, &task.branch);
        }
        let repo_ids = {
            let db = self.db()?;
            let mut stmt =
                db.prepare("SELECT DISTINCT repo_id FROM merge_queue WHERE branch=?1")?;
            let rows = stmt
                .query_map([key], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        ensure!(!repo_ids.is_empty(), "任务或分支不在合并队列中：{key}");
        for repo_id in repo_ids {
            dequeue_by_branch(self, &repo_id, key)?;
        }
        Ok(())
    }

    pub fn merge_queue_run(self: &Arc<Self>, repo: &str) -> Result<()> {
        let repository = self.repo(repo)?;
        let root = repository.root;
        let first = {
            let _guard = self.workspace_lock()?;
            queued_branches(&*self.db()?, &repository.id)?
                .into_iter()
                .next()
        };
        {
            let mut merging = self
                .merge_merging
                .lock()
                .map_err(|_| anyhow!("合并队列锁异常"))?;
            ensure!(merging.is_none(), "合并队列正在运行");
            // 空队列也占位（空分支名不对外显示），避免并发启动两次运行。
            *merging = Some((repository.id.clone(), first.unwrap_or_default()));
        }
        let core = self.clone();
        let repo_id = repository.id;
        std::thread::spawn(move || {
            if let Err(error) = core.run_merge_queue(&repo_id, &root) {
                eprintln!("合并队列运行失败：{error:#}");
            }
        });
        Ok(())
    }

    fn run_merge_queue(self: &Arc<Self>, repo_id: &str, root: &Path) -> Result<()> {
        let mut last_task: Option<String> = None;
        let outcome = (|| -> Result<(bool, Vec<String>)> {
            let target = target_branch(root)?;
            ensure!(target != "HEAD", "主仓库处于游离 HEAD，请先切回目标分支");
            let initial = {
                let _guard = self.workspace_lock()?;
                queued_branches(&*self.db()?, repo_id)?
            };
            if initial.is_empty() {
                return Ok((true, vec!["合并队列为空".into()]));
            }
            let mut reports = Vec::new();
            for branch in initial {
                // 每处理一个分支都复核队列成员，运行中出队立即生效。
                if !is_queued(self, repo_id, &branch)? {
                    reports.push(format!("{branch} 已出队，跳过"));
                    continue;
                }
                *self
                    .merge_merging
                    .lock()
                    .map_err(|_| anyhow!("合并队列锁异常"))? =
                    Some((repo_id.to_owned(), branch.clone()));
                let result = merge_one(self, repo_id, root, &target, &branch);
                if let Some(task) = &result.task {
                    last_task = Some(task.clone());
                }
                if !result.conflict_files.is_empty() {
                    if let Some(task) = &result.task {
                        self.event(
                            task,
                            "merge_queue.conflict",
                            json!({"branch":branch,"conflictFiles":result.conflict_files}),
                        )?;
                    }
                }
                let ok = result.ok;
                reports.push(result.report);
                if !ok {
                    return Ok((false, reports));
                }
            }
            Ok((true, reports))
        })();
        *self
            .merge_merging
            .lock()
            .map_err(|_| anyhow!("合并队列锁异常"))? = None;
        let (ok, report) = match outcome {
            Ok((ok, reports)) => {
                let report = if reports.len() > MAX_REPORT_LINES {
                    format!(
                        "…\n{}",
                        reports[reports.len() - MAX_REPORT_LINES..].join("\n")
                    )
                } else {
                    reports.join("\n")
                };
                (ok, report)
            }
            Err(error) => (false, format!("合并队列运行失败：{error:#}")),
        };
        // 无论是否有可归属任务，运行报告都要落盘供快照展示（不吞失败）。
        if let Err(error) = self.db()?.execute(
            "INSERT INTO merge_queue_report(repo_id, ok, report, updated_at) \
             VALUES (?1,?2,?3,?4) ON CONFLICT(repo_id) DO UPDATE SET \
             ok=excluded.ok, report=excluded.report, updated_at=excluded.updated_at",
            params![repo_id, ok as i64, report, crate::now()],
        ) {
            eprintln!("合并队列报告保存失败：{error:#}");
        }
        if let Some(task) = last_task {
            if let Err(error) = self.event(
                &task,
                "merge_queue.finished",
                json!({"ok":ok,"report":report}),
            ) {
                eprintln!("合并队列结果保存失败：{error:#}");
            }
        }
        self.changed();
        Ok(())
    }
}

struct MergeOutcome {
    ok: bool,
    report: String,
    task: Option<String>,
    conflict_files: Vec<String>,
}

fn failure(report: String, task: Option<String>) -> MergeOutcome {
    MergeOutcome {
        ok: false,
        report,
        task,
        conflict_files: Vec::new(),
    }
}

fn merge_one(
    core: &Arc<Core>,
    repo_id: &str,
    root: &Path,
    target: &str,
    branch: &str,
) -> MergeOutcome {
    let task = match active_task_for_branch(core, repo_id, branch) {
        Ok(Some(task)) => task,
        Ok(None) => {
            return failure(
                format!("分支 {branch} 没有活跃的受管任务，已停止合并队列（不绕过审批）"),
                None,
            )
        }
        Err(error) => return failure(format!("读取任务失败：{error:#}"), None),
    };
    let checked = (|| -> Result<(String, String, Vec<String>)> {
        let _guard = core.workspace_lock()?;
        let target_head = git(root, &["rev-parse", "HEAD"])?;
        let branch_head = resolve_branch_head(root, branch)
            .with_context(|| format!("分支 {branch} 不存在，请先出队或恢复分支"))?;
        let files = merge_tree_conflicts(root, &target_head, &branch_head)?;
        Ok((target_head, branch_head, files))
    })();
    let (current_head, branch_head, conflicts) = match checked {
        Ok(value) => value,
        Err(error) => return failure(format!("{branch} 冲突检查失败：{error:#}"), Some(task.id)),
    };
    if !conflicts.is_empty() {
        if let Err(error) = core.state(&task.id, "NEEDS_YOU", "合并队列存在冲突") {
            return MergeOutcome {
                ok: false,
                report: format!("{branch} 存在冲突，状态保存失败：{error:#}"),
                task: Some(task.id),
                conflict_files: conflicts,
            };
        }
        return MergeOutcome {
            ok: false,
            report: format!("{branch} 与 {target} 存在冲突，请解决后重新入队"),
            task: Some(task.id),
            conflict_files: conflicts,
        };
    }
    let config = match core.trusted_config(&task.repo) {
        Ok(config) => config,
        Err(error) => {
            return failure(
                format!("{branch} 读取仓库配置失败：{error:#}"),
                Some(task.id),
            )
        }
    };
    let steps = match merge_queue_steps(&config) {
        Ok(steps) => steps,
        Err(error) => {
            return failure(
                format!("{branch} 集成检查配置无效：{error:#}"),
                Some(task.id),
            )
        }
    };

    let (work, cancelled, done) = cancel_channel();
    let turn = crate::id();
    if let Err(error) = core.begin_turn(&task.id, Box::new(work), turn.clone(), false) {
        drop(done);
        return failure(
            format!("{branch} 无法开始审批回合：{error:#}（不绕过审批）"),
            Some(task.id),
        );
    }
    let result = (|| -> Result<String> {
        let target_text = approval_target(branch, &branch_head, target, &current_head, steps);
        let decision = core
            // 用户本人发起的合并，不受 Bot「仅讨论」权限限制。
            .request_approval(&task.id, Some(&turn), &crate::id(), &target_text, false)?
            .blocking_recv()
            .context("审批取消")?;
        ensure!(
            matches!(decision.as_str(), "allow_once" | "allow_session"),
            "合并未获批准"
        );
        ensure!(!cancelled.is_cancelled(), "操作已取消");
        ensure!(is_queued(core, repo_id, branch)?, "分支已出队，停止合并");
        let new_head = merge_branch_in_temp(
            core,
            &task,
            &config,
            root,
            &MergePlan {
                target,
                target_head: &current_head,
                branch_head: &branch_head,
                steps,
            },
            &cancelled,
        )?;
        core.db()?.execute(
            "DELETE FROM merge_queue WHERE repo_id=?1 AND branch=?2",
            params![repo_id, branch],
        )?;
        core.settle_turn(&task.id, &turn, |core| {
            core.event(
                &task.id,
                "merge_queue.merged",
                json!({"branch":branch,"commit":new_head,"target":target}),
            )?;
            core.state(&task.id, "READY_FOR_REVIEW", "合并队列完成")
        })?;
        Ok(format!("{branch} 已合并到 {target} @ {new_head}"))
    })();
    drop(done);
    match result {
        Ok(text) => MergeOutcome {
            ok: true,
            report: text,
            task: Some(task.id),
            conflict_files: Vec::new(),
        },
        Err(error) => {
            if let Err(settle_error) = core.settle_turn(&task.id, &turn, |core| {
                core.state(&task.id, "NEEDS_YOU", "合并队列失败")
            }) {
                eprintln!("合并队列回合结算失败：{settle_error:#}");
            }
            failure(
                format!("{branch} 合并失败，保留本地分支，可重试：{error:#}"),
                Some(task.id),
            )
        }
    }
}

/// 临时合并区 RAII 清理：无论合并或检查在哪一步失败，都不残留孤立的 worktree 注册。
struct TempWorktree<'a> {
    root: &'a Path,
    folder: &'a Path,
    path: std::path::PathBuf,
    directory: String,
    removed: bool,
}

impl TempWorktree<'_> {
    fn verify_ownership(&self) -> Result<()> {
        ensure!(
            self.path.parent() == Some(self.folder)
                && !workspace::linked(&self.path.symlink_metadata()?)
                && fs::canonicalize(&self.path)?.parent()
                    == Some(fs::canonicalize(self.folder)?.as_path()),
            "无法确认临时合并区归属：{}",
            self.directory
        );
        Ok(())
    }

    fn remove(&mut self) -> Result<()> {
        if self.removed {
            return Ok(());
        }
        self.verify_ownership()?;
        git(
            self.root,
            &["worktree", "remove", "--force", &self.directory],
        )?;
        self.removed = true;
        Ok(())
    }
}

impl Drop for TempWorktree<'_> {
    fn drop(&mut self) {
        if !self.removed {
            let _ = self.remove();
        }
    }
}

/// 已审批的合并计划：目标分支、目标 HEAD、固定分支 HEAD 与实际会跑的集成步骤。
struct MergePlan<'a> {
    target: &'a str,
    target_head: &'a str,
    branch_head: &'a str,
    steps: &'a [workspace::Step],
}

/// 在临时合并区合并已审批的固定分支提交，执行已配置的集成检查，最后快进目标分支。
fn merge_branch_in_temp(
    core: &Core,
    task: &Task,
    config: &workspace::Config,
    root: &Path,
    plan: &MergePlan<'_>,
    cancel: &CancelSignal,
) -> Result<String> {
    let target = plan.target;
    let target_head = plan.target_head;
    let branch_head = plan.branch_head;
    let steps = plan.steps;
    let folder = workspace::safe_path(&core.home, "wt")?;
    let path = folder.join(&crate::id()[..8]);
    ensure!(!path.try_exists()?, "临时合并区已存在");
    let directory = path.to_str().context("合并区路径无效")?.to_owned();
    {
        let _guard = core.workspace_lock()?;
        ensure!(!cancel.is_cancelled(), "操作已取消");
        ensure!(
            is_queued(core, &task.repo, &task.branch)?,
            "审批期间分支已出队，停止合并"
        );
        ensure!(
            git(root, &["status", "--porcelain"])?.is_empty(),
            "主仓库有未提交改动，无法更新 {target}"
        );
        ensure!(
            git(root, &["rev-parse", "HEAD"])? == target_head && current_branch(root)? == target,
            "审批后目标分支已变化，请重新确认"
        );
        ensure!(
            resolve_branch_head(root, &task.branch)? == branch_head,
            "审批后分支内容已变化，请重新确认"
        );
        ensure!(
            merge_tree_conflicts(root, target_head, branch_head)?.is_empty(),
            "审批后合并出现冲突，请重新确认"
        );
        git(
            root,
            &["worktree", "add", "--detach", &directory, target_head],
        )?;
    }
    let mut temp = TempWorktree {
        root,
        folder: &folder,
        path: path.clone(),
        directory: directory.clone(),
        removed: false,
    };
    let merged = (|| -> Result<String> {
        git(
            &path,
            &[
                "-c",
                "user.name=Vela",
                "-c",
                "user.email=vela@localhost",
                "merge",
                "--no-ff",
                "--no-edit",
                branch_head,
            ],
        )
        .context("Git 合并冲突或执行失败")?;
        for step in steps {
            ensure!(!cancel.is_cancelled(), "合并检查已停止");
            let cwd = match step.cwd.as_deref() {
                None | Some(".") => path.clone(),
                Some(cwd) => workspace::safe_path(&path, cwd)?,
            };
            let logs = tempfile::tempdir()?;
            // Verify/integration script: Build tier (toolchain
            // homes, no credential/session handles, issue #274).
            let mut command =
                workspace::job_with_tier(&cwd, "shell", workspace::ChildEnvTier::Build)?;
            command.envs(config.environment(task)).arg(&step.run);
            let (status, tail, code) = jobs::run(
                &mut command,
                Duration::from_secs(step.timeout_sec.unwrap_or(300)),
                cancel,
                logs.path(),
            )?;
            ensure!(
                status == "passed",
                "Git 合并无冲突，但 {} {status} ({code:?})：\n{tail}",
                step.name
            );
        }
        git(&path, &["rev-parse", "HEAD"])
    })();
    temp.remove()
        .with_context(|| format!("临时合并区清理失败：{directory}，结果：{merged:?}"))?;
    let new_head = merged?;
    {
        let _guard = core.workspace_lock()?;
        ensure!(!cancel.is_cancelled(), "操作已取消");
        ensure!(
            is_queued(core, &task.repo, &task.branch)?,
            "审批期间分支已出队，停止合并"
        );
        ensure!(
            git(root, &["status", "--porcelain"])?.is_empty(),
            "主仓库有未提交改动，无法更新 {target}"
        );
        ensure!(
            git(root, &["rev-parse", "HEAD"])? == target_head && current_branch(root)? == target,
            "审批后目标分支或当前分支已变化，请重新确认"
        );
        ensure!(
            resolve_branch_head(root, &task.branch)? == branch_head,
            "审批后分支内容已变化，请重新确认"
        );
        ensure_no_ignored_collisions(root, target_head, &new_head)?;
        git(root, &["merge", "--ff-only", &new_head])?;
    }
    Ok(new_head)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(branch: &str, active: bool, position: Option<u64>) -> MergeQueueEntry {
        MergeQueueEntry {
            task: active.then(|| format!("task-{branch}")),
            title: active.then(|| format!("Title {branch}")),
            active,
            branch: branch.to_owned(),
            head: "deadbeef".into(),
            base: "cafebabe".into(),
            base_index: 0,
            commits: Vec::new(),
            commit_count: 1,
            additions: 1,
            deletions: 0,
            status: "ready".into(),
            conflict_files: Vec::new(),
            position,
            lane: 0,
        }
    }

    #[test]
    fn numstat_ignores_binary_entries_and_sums_counts() {
        assert_eq!(
            parse_numstat("12\t3\tREADME.md\n-\t-\tlogo.png\n4\t0\tfile with spaces.txt\n")
                .unwrap(),
            (16, 3)
        );
        assert_eq!(parse_numstat("").unwrap(), (0, 0));
        assert!(parse_numstat("12\t3").is_err());
        assert!(parse_numstat("x\t3\tREADME.md").is_err());
    }

    #[test]
    fn merge_tree_conflict_output_parses_file_list() {
        let stdout = format!(
            "{}\nfirst.rs\nsecond.rs\n\nAuto-merging first.rs\nCONFLICT (content): Merge conflict in first.rs\n",
            "a".repeat(40)
        );
        assert_eq!(
            parse_merge_tree_conflicts(&stdout).unwrap(),
            ["first.rs", "second.rs"]
        );
        assert_eq!(
            parse_merge_tree_conflicts(&format!("{}\n", "a".repeat(40))).unwrap(),
            Vec::<String>::new()
        );
        // 超过上限时只保留前 20 个冲突文件。
        let many = format!(
            "{}\n{}\n",
            "a".repeat(40),
            (0..30)
                .map(|index| format!("file-{index}.rs"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        assert_eq!(parse_merge_tree_conflicts(&many).unwrap().len(), 20);
        assert!(parse_merge_tree_conflicts("not-a-tree\na.rs\n").is_err());
        assert!(parse_merge_tree_conflicts("").is_err());
    }

    #[test]
    fn log_format_parses_commits() {
        let commits = parse_log("abc1234\x1f第一提交\ndef5678\x1fsecond\n").unwrap();
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].sha, "abc1234");
        assert_eq!(commits[0].subject, "第一提交");
        assert_eq!(commits[1].subject, "second");
        assert!(parse_log("missing-separator").is_err());
    }

    #[test]
    fn status_derivation_and_lane_ordering_are_stable() {
        assert_eq!(derive_status(false, false, false, false), "ready");
        assert_eq!(derive_status(false, false, true, false), "queued");
        assert_eq!(derive_status(false, true, true, false), "conflicts");
        assert_eq!(derive_status(true, false, false, false), "merged");
        assert_eq!(derive_status(false, true, true, true), "merging");

        let mut entries = vec![
            entry("vela/task-archived", false, None),
            entry("vela/task-c", true, Some(2)),
            entry("vela/task-a", true, Some(1)),
            entry("vela/task-ready", true, None),
        ];
        assign_lanes(&mut entries);
        let lanes = entries
            .iter()
            .map(|item| (item.branch.as_str(), item.lane))
            .collect::<Vec<_>>();
        assert_eq!(
            lanes,
            [
                ("vela/task-a", 1),
                ("vela/task-c", 2),
                ("vela/task-ready", 3),
                ("vela/task-archived", 4),
            ]
        );
    }

    #[test]
    fn snapshot_sources_cap_keeps_queue_head_and_active_tasks() {
        let mut sources: Vec<BranchSource> = (0..30)
            .map(|index| BranchSource {
                branch: format!("vela/task-{index:02}"),
                task: Some(format!("task-{index:02}")),
                title: None,
                active: index % 2 == 0,
            })
            .collect();
        sources.push(BranchSource {
            branch: "vela/task-queued".into(),
            task: None,
            title: None,
            active: false,
        });
        let mut positions = std::collections::HashMap::new();
        positions.insert("vela/task-queued".to_owned(), 1);
        let (selected, truncated) = select_snapshot_sources(sources, &positions);
        assert!(truncated);
        assert_eq!(selected.len(), MAX_SNAPSHOT_BRANCHES);
        // 入队分支排在最前，不会因上限被裁掉。
        assert_eq!(selected[0].branch, "vela/task-queued");
        assert!(selected[1].active);
    }

    #[test]
    fn approval_target_pins_both_heads_and_matches_steps() {
        let branch = "vela/task-a";
        let branch_sha = "a".repeat(40);
        let target_sha = "b".repeat(40);
        assert_eq!(
            approval_target(branch, &branch_sha, "main", &target_sha, &[]),
            format!("merge-queue:{branch}@{branch_sha} → main@{target_sha}：合并")
        );
        let steps = vec![
            workspace::Step {
                name: "build".into(),
                run: "echo build".into(),
                cwd: None,
                timeout_sec: None,
                when: Vec::new(),
                optional: false,
                artifacts: Vec::new(),
            },
            workspace::Step {
                name: "test".into(),
                run: "echo test".into(),
                cwd: None,
                timeout_sec: None,
                when: Vec::new(),
                optional: false,
                artifacts: Vec::new(),
            },
        ];
        assert_eq!(
            approval_target(branch, &branch_sha, "main", &target_sha, &steps),
            format!("merge-queue:{branch}@{branch_sha} → main@{target_sha}：合并 + build + test")
        );
    }
}
