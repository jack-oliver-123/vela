use super::{catalog::port_open, event_log, transition, workspace, Core, Task};
use crate::workspace::git;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{fs, io::ErrorKind, path::Path, time::Duration};

/// Local entries Git ignores, which `git status` hides and
/// `git worktree remove` would silently delete along with the worktree.
/// Ignored directories are collapsed to one entry each. Empty ignored
/// directories and links (shared-directory junctions/symlinks whose target
/// lives outside the worktree) lose nothing when removed, so they do not
/// block archiving.
fn ignored_local_entries(path: &Path) -> Result<Vec<String>> {
    let listed = git(
        path,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ],
    )?;
    filter_ignored_entries(path, &listed)
}

fn filter_ignored_entries(path: &Path, listed: &str) -> Result<Vec<String>> {
    let mut entries = Vec::new();
    for entry in listed.split_terminator('\0') {
        // A trailing slash would make symlink_metadata follow a link to its
        // target instead of reporting the link itself.
        let full = path.join(entry.trim_end_matches('/'));
        match full.symlink_metadata() {
            Ok(meta) if workspace::linked(&meta) => continue,
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
        if entry.ends_with('/') && !directory_has_local_content(&full)? {
            continue;
        }
        entries.push(entry.to_owned());
    }
    Ok(entries)
}

/// Tracked files whose local modifications `git status` hides because
/// they are marked skip-worktree (`S` in `ls-files -v`) or
/// assume-unchanged (lowercase tag). `git worktree remove` would delete
/// those modifications silently, like the ignored files above. Marked
/// files that still match the index do not block archiving, and neither
/// do absent ones: sparse-checkout leaves skip-worktree files out of the
/// worktree, so there is no local content left to lose.
fn hidden_tracked_changes(path: &Path) -> Result<Vec<String>> {
    let listed = git(path, &["ls-files", "-v", "-z"])?;
    let mut changed = Vec::new();
    for entry in listed.split_terminator('\0') {
        let bytes = entry.as_bytes();
        if bytes.len() < 3 || bytes[1] != b' ' {
            continue;
        }
        let tag = bytes[0] as char;
        if tag != 'S' && !tag.is_ascii_lowercase() {
            continue;
        }
        let file = &entry[2..];
        if tracked_file_differs(path, file)? && !changed.iter().any(|seen| seen == file) {
            changed.push(file.to_owned());
        }
    }
    Ok(changed)
}

fn tracked_file_differs(path: &Path, file: &str) -> Result<bool> {
    let full = path.join(file);
    let meta = match full.symlink_metadata() {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let staged = git(path, &["ls-files", "-s", "-z", "--", file])?;
    let mut entries = staged.split_terminator('\0');
    let Some(entry) = entries.next() else {
        return Ok(true);
    };
    if entries.next().is_some() {
        // Unmerged stages: never treat the worktree copy as disposable.
        return Ok(true);
    }
    let Some((mode, rest)) = entry.split_once(' ') else {
        return Ok(true);
    };
    let Some((oid, _)) = rest.split_once(' ') else {
        return Ok(true);
    };
    match mode {
        "120000" => {
            if !meta.file_type().is_symlink() {
                return Ok(true);
            }
            let target = fs::read_link(&full)?;
            let blob = git(path, &["cat-file", "blob", oid])?;
            Ok(target.to_string_lossy() != blob)
        }
        "160000" => gitlink_differs(&full, oid),
        "100644" | "100755" => {
            if !meta.is_file() {
                return Ok(true);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let executable = meta.permissions().mode() & 0o111 != 0;
                if executable != (mode == "100755") {
                    return Ok(true);
                }
            }
            // --path applies the same clean filters and EOL conversion
            // `git add` would, so an untouched file hashes to the index oid.
            let path_arg = format!("--path={file}");
            let hashed = git(path, &["hash-object", &path_arg, "--", file])?;
            Ok(hashed != oid)
        }
        _ => Ok(true),
    }
}

fn gitlink_differs(full: &Path, oid: &str) -> Result<bool> {
    if full.join(".git").symlink_metadata().is_err() {
        // Deinitialized submodule: only an empty directory may remain.
        // Anything else inside is local content removal would delete.
        if !full.is_dir() {
            return Ok(true);
        }
        return directory_has_local_content(full);
    }
    if git(full, &["rev-parse", "HEAD"])? != oid {
        return Ok(true);
    }
    Ok(!git(full, &["status", "--porcelain", "--untracked-files=all"])?.is_empty())
}

fn summarize_paths(paths: &[String]) -> String {
    format!(
        "{}{}",
        paths
            .iter()
            .take(5)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("、"),
        if paths.len() > 5 {
            format!(" 等 {} 项", paths.len())
        } else {
            String::new()
        }
    )
}

fn directory_has_local_content(path: &Path) -> Result<bool> {
    let mut stack = vec![path.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let meta = entry.path().symlink_metadata()?;
            if workspace::linked(&meta) {
                continue;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

impl Core {
    pub fn archive(&self, key: &str) -> Result<()> {
        // Wait for the task's ports to close before taking
        // `workspace_lock`, so the sleep cannot starve stop or other
        // workspace operations; rechecked under the lock below.
        if let Ok(task) = self.task(key) {
            for _ in 0..10 {
                if !task.ports.values().any(port_open) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let _guard = self.workspace_lock()?;
        let task = self.task(key)?;
        ensure!(!self.active()?.contains_key(key), "请先停止任务");
        ensure!(!self.has_live_terminal(key)?, "请先关闭终端");
        if !task.managed {
            return self.finish_archive(key);
        }
        if !task.path.try_exists()? {
            return self.archive_missing_worktree(&task);
        }
        // 目录已重现：此前针对「目录消失 + 当时不符原因」的强制收尾
        // 警告随之失效，之后目录再消失也必须重新警告（issue #315）。
        self.invalidate_archive_force_warning(key)?;
        let root = self.repo(&task.repo)?.root;
        self.check_worktree(&task)?;
        ensure!(
            git(
                &task.path,
                &["status", "--porcelain", "--untracked-files=all"]
            )?
            .is_empty(),
            "存在未提交更改，保留工作树"
        );
        let ignored = ignored_local_entries(&task.path)?;
        ensure!(
            ignored.is_empty(),
            "存在被 Git 忽略的本地文件，归档会将其一并删除，保留工作树：{}。请先移走或备份后再归档",
            summarize_paths(&ignored)
        );
        let hidden = hidden_tracked_changes(&task.path)?;
        ensure!(
            hidden.is_empty(),
            "存在被 skip-worktree/assume-unchanged 标记隐藏的本地修改，归档会将其一并删除，保留工作树：{}。请先备份，或清除标记后处理再归档",
            summarize_paths(&hidden)
        );
        ensure!(
            !task.ports.values().any(port_open),
            "任务端口仍被占用，未删除工作树"
        );
        let head = git(&task.path, &["rev-parse", "HEAD"])?;
        self.event(
            key,
            "worktree.archive_started",
            json!({
                "root":root, "path":task.path, "branch":task.branch, "head":head
            }),
        )?;
        if let Err(error) = git(&root, &["worktree", "remove", &task.path.to_string_lossy()]) {
            self.event(
                key,
                "worktree.archive_aborted",
                json!({"reason":error.to_string()}),
            )?;
            return Err(error);
        }
        ensure!(!task.path.try_exists()?, "目录未释放");
        self.finish_archive(key)
    }

    fn finish_archive(&self, key: &str) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        transition(&tx, key, "SLEEPING_DONE", "已归档")?;
        tx.execute(
            "UPDATE tasks SET slot=NULL,worktree_path=NULL,ports_json='{}' WHERE id=?",
            [key],
        )?;
        // 归档任务不会再参与合并队列：清理残留条目，避免归档后卡住队首。
        tx.execute(
            "DELETE FROM merge_queue WHERE repo_id=(SELECT repo_id FROM tasks WHERE id=?1) \
             AND branch=(SELECT branch_name FROM tasks WHERE id=?1)",
            [key],
        )?;
        tx.commit()?;
        self.changed();
        Ok(())
    }

    pub(super) fn recover_archives(&self) -> Result<()> {
        let pending = event_log::archive_recovery_candidates(&*self.db()?)?;
        for key in pending {
            let task = self.task(&key)?;
            if let Err(error) = self.reconcile_archive(&task) {
                // 无论目录是否还在，都落 archive_aborted 结束自动重试：
                // 目录已消失但对账不符（分支移动、端口占用、Git 仍登记、
                // 证据不符）时若不落 aborted，每次启动都会重复同一失败，
                // 且手动归档走同一对账，任务既不能归档也不能唤醒。
                // aborted 后保留资源记录，人工处置见 archive_missing_worktree。
                let (missing, reason, chunk) = match task.path.symlink_metadata() {
                    Ok(_) => (
                        false,
                        format!("工作树仍存在：{error:#}"),
                        format!(
                            "归档恢复失败，工作树仍存在，保留资源记录，可修复后手动重试归档：{error:#}"
                        ),
                    ),
                    Err(metadata) if metadata.kind() == ErrorKind::NotFound => (
                        true,
                        format!("工作树目录已消失但对账不符：{error:#}"),
                        format!(
                            "归档恢复失败，保留资源记录：{error:#}。手动归档时会先展示不符原因，确认无误后再次归档可强制收尾（仅清除资源记录，不删除分支）"
                        ),
                    ),
                    Err(metadata) => (
                        false,
                        format!("无法确认工作树目录状态：{metadata}；{error:#}"),
                        format!(
                            "归档恢复失败，无法确认工作树目录状态，保留资源记录：{error:#}"
                        ),
                    ),
                };
                // 启动恢复落的 aborted 不是手动警告：不带 forceWarning，
                // 重启后第一次手动归档仍须先展示原因警告一次（#315）。
                self.event(
                    &key,
                    "worktree.archive_aborted",
                    json!({"reason":reason, "worktreeMissing":missing, "source":"recovery"}),
                )?;
                self.event(
                    &key,
                    "message.delta",
                    json!({
                        "role":"system", "chunk":chunk, "turnId":crate::id()
                    }),
                )?;
            }
        }
        Ok(())
    }

    /// 手动归档一个目录已消失的受管工作树。
    ///
    /// 先按证据对账；对账不符时不直接清记录，而是落一条手动警告
    /// （带 `forceWarning` 的 archive_aborted）并报错，把不符原因告诉
    /// 用户。警告绑定最近一次 archive_started 的 seq 与当时的不符
    /// 指纹（对账错误、分支当前 head、占用端口、Git 登记状态等）：
    /// 只有警告仍是该任务最新一条事件、且当前不符指纹与警告时完全
    /// 一致，再次手动归档才视为确认强制收尾——只清除
    /// slot/worktree_path/ports 记录，不删除分支、不触碰仍占用的端口
    /// 进程与 Git 登记（分支保留，可人工恢复或 prune）。
    /// 警告之后出现任何其他事件（新的 archive_started、状态变化、
    /// 目录重现被归档尝试观察到等），或不符原因/状态已变化，旧警告
    /// 一律失效，必须重新警告（issue #315）。启动恢复落的 aborted
    /// 不带 `forceWarning`，不算手动警告；旧事件没有这些字段时同样
    /// 按未警告处理（fail-closed）。
    /// 没有 archive_started 证据（目录被外部移除）时永不强制收尾；
    /// 目录仍存在时也不走强制路径，避免误清仍在用的工作树。
    fn archive_missing_worktree(&self, task: &Task) -> Result<()> {
        let error = match self.reconcile_archive(task) {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        let missing = matches!(
            task.path.symlink_metadata(),
            Err(metadata) if metadata.kind() == ErrorKind::NotFound
        );
        // 证据只认最近一次 archive_started，不认任意历史记录。
        let started = event_log::latest(&*self.db()?, &task.id, &["worktree.archive_started"])?;
        let Some(started) = started.filter(|_| missing) else {
            return Err(error);
        };
        let mismatch = self.archive_mismatch_fingerprint(task, &error);
        if self.archive_force_warned(&task.id, started.seq, &mismatch)? {
            self.event(&task.id, "message.delta", json!({
                "role":"system",
                "chunk":format!("对账仍不符，按确认强制收尾，仅清除资源记录，分支保留：{error:#}"),
                "turnId":crate::id()
            }))?;
            return self.finish_archive(&task.id);
        }
        self.event(
            &task.id,
            "worktree.archive_aborted",
            json!({
                "reason":format!("工作树目录已消失但对账不符：{error:#}"),
                "worktreeMissing":true,
                "forceWarning":true,
                "archiveStartedSeq":started.seq,
                "mismatch":mismatch
            }),
        )?;
        Err(error.context(
            "工作树目录已消失但对账不符，保留资源记录；确认无误后再次归档将强制收尾（仅清除资源记录，不删除分支）",
        ))
    }

    /// 当前对账不符的可观测状态指纹。警告时落盘、再次归档时重算
    /// 比对：分支再移动、端口占用变化、Git 登记变化等都会让指纹
    /// 不同，旧警告随之失效。取不到的值把错误本身计入指纹，不让
    /// 指纹计算失败掩盖原始对账错误。
    fn archive_mismatch_fingerprint(&self, task: &Task, error: &anyhow::Error) -> Value {
        let branch = format!("refs/heads/{}", task.branch);
        let (branch_head, git_registered) = match self.repo(&task.repo) {
            Ok(repo) => {
                let head = match git(&repo.root, &["rev-parse", "--verify", &branch]) {
                    Ok(head) => json!(head),
                    Err(head_error) => json!({"error":format!("{head_error:#}")}),
                };
                let path = task.path.to_string_lossy().replace('\\', "/");
                let registered = match git(&repo.root, &["worktree", "list", "--porcelain", "-z"]) {
                    Ok(trees) => json!(trees.split('\0').any(|field| {
                        field.strip_prefix("branch ") == Some(&branch)
                            || field.strip_prefix("worktree ").is_some_and(|registered| {
                                registered.replace('\\', "/").eq_ignore_ascii_case(&path)
                            })
                    })),
                    Err(list_error) => json!({"error":format!("{list_error:#}")}),
                };
                (head, registered)
            }
            Err(repo_error) => {
                let repo_error = json!({"error":format!("{repo_error:#}")});
                (repo_error.clone(), repo_error)
            }
        };
        json!({
            "error":format!("{error:#}"),
            "branchHead":branch_head,
            "gitRegistered":git_registered,
            "openPorts":task.ports.iter()
                .filter(|(_, port)| port_open(port))
                .map(|(name, port)| json!({"name":name, "port":port}))
                .collect::<Vec<_>>(),
            "slot":task.slot,
            "ports":task.ports,
            "path":task.path,
            "branch":task.branch
        })
    }

    /// 是否已有与当前证据和不符指纹完全对应的手动警告，且警告之后
    /// 没有发生任何其他事件（警告必须是该任务最新一条事件）。
    fn archive_force_warned(&self, key: &str, started_seq: i64, mismatch: &Value) -> Result<bool> {
        let latest = event_log::latest_any(&*self.db()?, key)?;
        Ok(matches!(
            latest,
            Some(event)
                if event.kind == "worktree.archive_aborted"
                    && event.data["worktreeMissing"] == json!(true)
                    && event.data["forceWarning"] == json!(true)
                    && event.data["archiveStartedSeq"].as_i64() == Some(started_seq)
                    && &event.data["mismatch"] == mismatch
        ))
    }

    /// 目录重现时使待确认的强制收尾警告失效：落一条非警告的
    /// aborted 成为最新事件，旧警告不再满足强制条件。
    fn invalidate_archive_force_warning(&self, key: &str) -> Result<()> {
        let latest = event_log::latest_any(&*self.db()?, key)?;
        let warned = matches!(
            latest,
            Some(event)
                if event.kind == "worktree.archive_aborted"
                    && event.data["worktreeMissing"] == json!(true)
                    && event.data["forceWarning"] == json!(true)
        );
        if warned {
            self.event(
                key,
                "worktree.archive_aborted",
                json!({
                    "reason":"工作树目录已重现，旧的强制收尾警告失效",
                    "worktreeMissing":false,
                    "warningInvalidated":true
                }),
            )?;
        }
        Ok(())
    }

    fn reconcile_archive(&self, task: &Task) -> Result<()> {
        // 证据只认最近一次 archive_started；archive_aborted 是失败/警告
        // 记录，不作证据，否则落了 aborted 后手动重试永远对不上账。
        let evidence: Value =
            event_log::latest(&*self.db()?, &task.id, &["worktree.archive_started"])?
                .map(|event| event.data)
                .context("目录已丢失，缺少归档记录")?;
        let root = self.repo(&task.repo)?.root;
        ensure!(
            task.path == self.home.join("wt").join(&task.id)
                && task.branch == format!("vela/task-{}", task.id)
                && evidence["root"] == json!(root)
                && evidence["path"] == json!(task.path)
                && evidence["branch"] == task.branch,
            "归档记录与工作树归属不符"
        );
        ensure!(
            task.path
                .symlink_metadata()
                .is_err_and(|error| error.kind() == ErrorKind::NotFound),
            "无法确认工作树目录已释放"
        );
        ensure!(!task.ports.values().any(port_open), "任务端口仍被占用");
        let branch = format!("refs/heads/{}", task.branch);
        ensure!(
            evidence["head"] == git(&root, &["rev-parse", "--verify", &branch])?,
            "归档分支已变化"
        );
        let path = task.path.to_string_lossy().replace('\\', "/");
        let trees = git(&root, &["worktree", "list", "--porcelain", "-z"])?;
        ensure!(
            !trees.split('\0').any(|field| {
                field.strip_prefix("branch ") == Some(&branch)
                    || field.strip_prefix("worktree ").is_some_and(|registered| {
                        registered.replace('\\', "/").eq_ignore_ascii_case(&path)
                    })
            }),
            "工作树或分支仍被 Git 占用"
        );
        self.finish_archive(&task.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignored_entries_keep_files_and_nonempty_dirs_but_skip_empty_dirs() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("output.log"), "local output\n").unwrap();
        fs::create_dir_all(dir.path().join("build/nested")).unwrap();
        fs::write(dir.path().join("build/nested/artifact.bin"), "bin").unwrap();
        fs::create_dir_all(dir.path().join("empty-cache/inner")).unwrap();
        let listed = "output.log\0build/\0empty-cache/\0gone.log\0";
        assert_eq!(
            filter_ignored_entries(dir.path(), listed).unwrap(),
            ["output.log", "build/"]
        );
        assert!(filter_ignored_entries(dir.path(), "").unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn ignored_entries_skip_links_to_outside_the_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("shared.txt"), "shared").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("node_modules")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("shared.txt"),
            dir.path().join("linked.env"),
        )
        .unwrap();
        let listed = "node_modules/\0linked.env\0";
        assert!(filter_ignored_entries(dir.path(), listed)
            .unwrap()
            .is_empty());
    }
}
