use super::{git, port_open, transition, workspace, Core, Task};
use anyhow::{ensure, Context, Result};
use rusqlite::OptionalExtension;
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
        ensure!(
            !self
                .terminals
                .lock()
                .map_err(|_| anyhow::anyhow!("终端锁异常"))?
                .contains_key(key),
            "请先关闭终端"
        );
        if !task.managed {
            return self.finish_archive(key);
        }
        if !task.path.try_exists()? {
            return self.reconcile_archive(&task);
        }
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
            "存在被 Git 忽略的本地文件，归档会将其一并删除，保留工作树：{}{}。请先移走或备份后再归档",
            ignored
                .iter()
                .take(5)
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("、"),
            if ignored.len() > 5 {
                format!(" 等 {} 项", ignored.len())
            } else {
                String::new()
            }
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
        tx.commit()?;
        self.changed();
        Ok(())
    }

    pub(super) fn recover_archives(&self) -> Result<()> {
        let pending = self.db()?.prepare(
            "SELECT id FROM tasks WHERE owns_worktree=1 AND worktree_path IS NOT NULL AND
             (SELECT kind FROM events WHERE task_id=tasks.id AND kind IN
              ('worktree.archive_started','worktree.archive_aborted') ORDER BY seq DESC LIMIT 1)='worktree.archive_started'"
        )?.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for key in pending {
            let task = self.task(&key)?;
            if let Err(error) = self.reconcile_archive(&task) {
                if task.path.try_exists()? {
                    self.event(
                        &key,
                        "worktree.archive_aborted",
                        json!({"reason":"工作树仍存在"}),
                    )?;
                }
                self.event(&key, "message.delta", json!({
                    "role":"system", "chunk":format!("归档恢复失败，保留资源记录：{error:#}"), "turnId":crate::id()
                }))?;
            }
        }
        Ok(())
    }

    fn reconcile_archive(&self, task: &Task) -> Result<()> {
        let evidence: Value = self
            .db()?
            .query_row(
                "SELECT payload_json FROM events WHERE task_id=? AND kind IN
             ('worktree.archive_started','worktree.archive_aborted') ORDER BY seq DESC LIMIT 1",
                [&task.id],
                |row| super::json_column(row, 0),
            )
            .optional()?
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
