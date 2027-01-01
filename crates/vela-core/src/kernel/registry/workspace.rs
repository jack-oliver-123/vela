use super::{Binding, ToolEntry};
use crate::kernel::{
    hidden_from_model, read_regular_bytes, safe_path, safe_read_path, sensitive_write_path, Turn,
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::BinaryHeap,
    fs,
    ops::ControlFlow,
    path::Path,
    time::{Duration, Instant},
};

/// 单文件读取上限（`read_file` 与 `grep` 共用）。
const MAX_FILE_BYTES: u64 = 1_048_576;
/// `glob` / `grep` 返回条目上限；恰好达到不算截断。
const RESULT_CAP: usize = 1000;
/// 扫描预算（issue #124）：全树遍历必须有界，大仓库或特殊文件不能
/// 把工具调用挂死。任一预算耗尽即停扫，已收集结果照常返回并标记
/// `truncated: true`，不静默假装扫完。
const MAX_SCAN_ENTRIES: usize = 50_000;
const MAX_SCAN_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SCAN_DURATION: Duration = Duration::from_secs(10);
/// 取消检查间隔（按已见 entry 数）：足够及时，又不让每次检查的
/// 锁与克隆压过扫描本身。
const CANCEL_CHECK_INTERVAL: usize = 128;

pub(super) const TOOLS: &[ToolEntry] = &[
    ToolEntry::new(
        "read_file",
        "Read a UTF-8 text file inside the task worktree.",
        |_| json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
        Binding::File(|root, args, _cancelled| {
            let path = args["path"].as_str().context("缺少 path")?;
            let path = safe_read_path(root, path)?;
            // 只读普通文件：FIFO 长度为 0、设备文件长度不可信，
            // 只查长度会让 read 永久阻塞（issue #124）。
            let bytes = read_regular_bytes(root, &path, MAX_FILE_BYTES, "文件过大")?;
            let text = String::from_utf8(bytes).context("文件不是 UTF-8 文本")?;
            // Result-level truncation is reported by the tool itself;
            // exactly 100_000 chars is complete, not truncated.
            let truncated = text.chars().count() > 100_000;
            Ok(json!({"text":text.chars().take(100_000).collect::<String>(),"truncated":truncated}))
        }),
    ),
    ToolEntry::new(
        "glob",
        "Find files by filename pattern inside the task worktree.",
        |_| json!({"type":"object","properties":{"pattern":{"type":"string"}},"required":["pattern"]}),
        Binding::File(|root, args, cancelled| {
            let pattern = args["pattern"].as_str().unwrap_or_default();
            ensure!(
                !pattern.is_empty() && !pattern.contains("..") && !pattern.starts_with('/'),
                "无效模式"
            );
            glob(root, pattern, cancelled, &mut ScanBudget::new())
        }),
    ),
    ToolEntry::new(
        "grep",
        "Search for literal text inside the task worktree.",
        |_| json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}),
        Binding::File(|root, args, cancelled| {
            let query = args["query"].as_str().unwrap_or_default();
            ensure!(!query.is_empty(), "无效模式");
            grep(root, query, cancelled, &mut ScanBudget::new())
        }),
    ),
    ToolEntry::new(
        "write_file",
        "Write a file inside the task worktree; requires user approval before execution.",
        |_| json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}),
        Binding::Write(|turn, args, call, timeout| {
            let path = args["path"]
                .as_str()
                .context("缺少 path")?
                .replace('\\', "/");
            let content = args["content"].as_str().context("缺少 content")?;
            safe_path(turn.cwd, &path)?;
            let sensitive = sensitive_write_path(&path);
            turn.approve_detailed(
                call,
                &format!("kernel:write_file:{path}"),
                timeout,
                Some(crate::content_approval_detail(
                    "write_file",
                    content,
                    sensitive,
                )),
                !sensitive,
                false,
                true,
            )?;
            turn.write(&path, content)
        }),
    ),
];

/// 一次扫描的预算：已见 entry 数、已读字节数与截止时刻。
/// `charge_*` 返回 false 表示预算耗尽，调用方应停扫并标记截断。
struct ScanBudget {
    max_entries: usize,
    max_bytes: u64,
    deadline: Instant,
    entries: usize,
    bytes: u64,
}

impl ScanBudget {
    fn new() -> Self {
        Self::with_limits(MAX_SCAN_ENTRIES, MAX_SCAN_BYTES, MAX_SCAN_DURATION)
    }

    fn with_limits(max_entries: usize, max_bytes: u64, duration: Duration) -> Self {
        Self {
            max_entries,
            max_bytes,
            deadline: Instant::now() + duration,
            entries: 0,
            bytes: 0,
        }
    }

    fn charge_entry(&mut self) -> bool {
        self.entries += 1;
        self.entries <= self.max_entries && Instant::now() < self.deadline
    }

    fn charge_bytes(&mut self, bytes: u64) -> bool {
        self.bytes = self.bytes.saturating_add(bytes);
        self.bytes <= self.max_bytes && Instant::now() < self.deadline
    }
}

/// 有界结果收集：只保留排序最小的 `RESULT_CAP + 1` 条（多留一条
/// 判定是否截断），内存不随命中数增长；输出仍是排序后的前
/// `RESULT_CAP` 条，与全量收集再截断一致，恰好达上限不算截断。
struct Bounded<T: Ord> {
    kept: BinaryHeap<T>,
    total: usize,
}

impl<T: Ord> Bounded<T> {
    fn new() -> Self {
        Self {
            kept: BinaryHeap::new(),
            total: 0,
        }
    }

    fn push(&mut self, item: T) {
        self.total += 1;
        self.kept.push(item);
        if self.kept.len() > RESULT_CAP + 1 {
            self.kept.pop();
        }
    }

    fn into_sorted(self) -> (Vec<T>, bool) {
        let truncated = self.total > RESULT_CAP;
        let mut items = self.kept.into_vec();
        items.sort();
        items.truncate(RESULT_CAP);
        (items, truncated)
    }
}

struct ScanOutcome {
    /// 预算耗尽或有 entry 出错被跳过：结果可能不完整。
    truncated: bool,
    /// 被跳过的 entry / 子目录数（出错或非普通文件等）。
    skipped: usize,
}

fn glob(
    root: &Path,
    pattern: &str,
    cancelled: &dyn Fn() -> bool,
    budget: &mut ScanBudget,
) -> Result<Value> {
    let mut files = Bounded::new();
    let outcome = visit_files(root, budget, cancelled, |path, filename, _, _| {
        if simple_match(pattern, filename) {
            if let Ok(relative) = path.strip_prefix(root) {
                files.push(relative.to_string_lossy().into_owned());
            }
        }
        Ok(ControlFlow::Continue(()))
    })?;
    let (files, capped) = files.into_sorted();
    Ok(json!({
        "files": files,
        "truncated": capped || outcome.truncated,
        "skipped": outcome.skipped,
    }))
}

fn grep(
    root: &Path,
    query: &str,
    cancelled: &dyn Fn() -> bool,
    budget: &mut ScanBudget,
) -> Result<Value> {
    let mut matches = Bounded::new();
    let mut scan_truncated = false;
    let mut skipped = 0usize;
    let outcome = visit_files(root, budget, cancelled, |path, _, metadata, budget| {
        // 只读普通文件：FIFO / 设备 / 套接字直接跳过，绝不打开
        // 读取（FIFO 打开即阻塞，issue #124）。
        if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
            skipped += 1;
            return Ok(ControlFlow::Continue(()));
        }
        if !budget.charge_bytes(metadata.len()) {
            scan_truncated = true;
            return Ok(ControlFlow::Break(()));
        }
        // 单个文件读失败（权限、扫描中被删、被换成特殊文件等）
        // 只跳过该文件，不让整次搜索失败。
        let Ok(bytes) = read_regular_bytes(root, path, MAX_FILE_BYTES, "文件过大") else {
            skipped += 1;
            return Ok(ControlFlow::Continue(()));
        };
        let Ok(text) = String::from_utf8(bytes) else {
            skipped += 1;
            return Ok(ControlFlow::Continue(()));
        };
        let mut lines = text.lines();
        let hits = lines
            .by_ref()
            .take(2000)
            .filter(|line| line.contains(query))
            .count();
        scan_truncated |= lines.next().is_some();
        if hits > 0 {
            if let Ok(relative) = path.strip_prefix(root) {
                matches.push((relative.to_string_lossy().into_owned(), hits));
            }
        }
        Ok(ControlFlow::Continue(()))
    })?;
    let (matches, capped) = matches.into_sorted();
    let matches: Vec<Value> = matches
        .into_iter()
        .map(|(path, hits)| json!({"path": path, "hits": hits}))
        .collect();
    Ok(json!({
        "matches": matches,
        "truncated": capped || scan_truncated || outcome.truncated,
        "skipped": skipped + outcome.skipped,
    }))
}

/// 有界遍历工作树：预算（entry 数 / 时长）耗尽即停并标记截断；
/// 定期检查取消，取消后报错终止；单个 entry 或子目录出错只跳过
/// 并计数，不让整次扫描失败。根目录本身读不了仍报错（无从扫描）。
/// `visit` 返回 `Break` 可提前停扫（如字节预算耗尽）。
fn visit_files(
    root: &Path,
    budget: &mut ScanBudget,
    cancelled: &dyn Fn() -> bool,
    mut visit: impl FnMut(&Path, &str, &fs::Metadata, &mut ScanBudget) -> Result<ControlFlow<()>>,
) -> Result<ScanOutcome> {
    let mut outcome = ScanOutcome {
        truncated: false,
        skipped: 0,
    };
    let mut seen = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if dir == root => return Err(error.into()),
            Err(_) => {
                outcome.skipped += 1;
                outcome.truncated = true;
                continue;
            }
        };
        for entry in entries {
            seen += 1;
            if seen % CANCEL_CHECK_INTERVAL == 1 && cancelled() {
                bail!("工具调用已取消");
            }
            if !budget.charge_entry() {
                outcome.truncated = true;
                return Ok(outcome);
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    outcome.skipped += 1;
                    outcome.truncated = true;
                    continue;
                }
            };
            let filename = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(_) => {
                    outcome.skipped += 1;
                    outcome.truncated = true;
                    continue;
                }
            };
            if hidden_from_model(&filename) || crate::workspace::linked(&metadata) {
                continue;
            }
            if metadata.is_dir() {
                if filename != "target" && filename != "node_modules" {
                    stack.push(path);
                }
            } else if visit(&path, &filename, &metadata, budget)?.is_break() {
                return Ok(outcome);
            }
        }
    }
    Ok(outcome)
}

fn simple_match(pattern: &str, name: &str) -> bool {
    let Some((prefix, suffix)) = pattern.split_once('*') else {
        return pattern == name;
    };
    name.strip_prefix(prefix)
        .is_some_and(|tail| tail.ends_with(suffix))
}

impl Turn<'_> {
    pub(in crate::kernel) fn write(&self, path: &str, content: &str) -> Result<Value> {
        let _guard = self.core.workspace_lock()?;
        ensure!(
            self.core.active_turn(self.task).as_deref() == Some(self.turn),
            "写入轮次已结束"
        );
        let current = self.core.task(self.task)?;
        ensure!(current.path == self.cwd, "审批后任务目录已变化");
        self.core.check_managed_task_directory(&current)?;
        let target = safe_path(self.cwd, path)?;
        let mut temporary =
            tempfile::NamedTempFile::new_in(target.parent().context("目标目录不存在")?)?;
        std::io::Write::write_all(&mut temporary, content.as_bytes())?;
        temporary.persist(&target)?;
        Ok(json!({"path":path,"bytes":content.len()}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(entries: usize, bytes: u64, duration: Duration) -> ScanBudget {
        ScanBudget::with_limits(entries, bytes, duration)
    }

    fn generous() -> ScanBudget {
        budget(usize::MAX, u64::MAX, Duration::from_secs(60))
    }

    #[test]
    fn bounded_keeps_smallest_cap_and_exact_cap_is_complete() {
        let mut kept = Bounded::new();
        for i in (0..1005).rev() {
            kept.push(format!("f{i:04}.txt"));
        }
        assert!(kept.kept.len() <= RESULT_CAP + 1);
        let (items, truncated) = kept.into_sorted();
        assert_eq!(items.len(), RESULT_CAP);
        assert_eq!(items[0], "f0000.txt");
        assert_eq!(items[RESULT_CAP - 1], "f0999.txt");
        assert!(truncated);

        let mut exact = Bounded::new();
        for i in 0..RESULT_CAP {
            exact.push(format!("f{i:04}.txt"));
        }
        let (items, truncated) = exact.into_sorted();
        assert_eq!(items.len(), RESULT_CAP);
        assert!(!truncated);
    }

    #[test]
    fn glob_entry_budget_stops_scan_and_marks_truncated() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for i in 0..20 {
            fs::write(dir.path().join(format!("f{i:02}.txt")), "x")?;
        }
        let result = glob(
            dir.path(),
            "*.txt",
            &|| false,
            &mut budget(5, u64::MAX, Duration::from_secs(60)),
        )?;
        assert_eq!(result["truncated"], true);
        assert!(result["files"].as_array().unwrap().len() <= 5);
        Ok(())
    }

    #[test]
    fn glob_time_budget_stops_scan_and_marks_truncated() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("a.txt"), "x")?;
        let result = glob(
            dir.path(),
            "*.txt",
            &|| false,
            &mut budget(usize::MAX, u64::MAX, Duration::ZERO),
        )?;
        assert_eq!(result["truncated"], true);
        assert_eq!(result["files"], json!([]));
        Ok(())
    }

    #[test]
    fn grep_byte_budget_stops_scan_and_marks_truncated() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for i in 0..10 {
            fs::write(dir.path().join(format!("f{i}.txt")), "probe\n".repeat(100))?;
        }
        // 每文件 600 字节，预算只够读第一个。
        let result = grep(
            dir.path(),
            "probe",
            &|| false,
            &mut budget(usize::MAX, 600, Duration::from_secs(60)),
        )?;
        assert_eq!(result["truncated"], true);
        assert_eq!(result["matches"].as_array().unwrap().len(), 1);
        Ok(())
    }

    #[test]
    fn scan_honours_cancellation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("a.txt"), "probe")?;
        let error = glob(dir.path(), "*.txt", &|| true, &mut generous()).unwrap_err();
        assert!(error.to_string().contains("取消"), "{error}");
        let error = grep(dir.path(), "probe", &|| true, &mut generous()).unwrap_err();
        assert!(error.to_string().contains("取消"), "{error}");
        Ok(())
    }

    #[test]
    fn grep_skips_non_utf8_and_oversize_without_failing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("bad.bin"), [0xff, 0xfe])?;
        fs::write(dir.path().join("big.txt"), "probe".repeat(300_000))?;
        fs::write(dir.path().join("ok.txt"), "probe\n")?;
        let result = grep(dir.path(), "probe", &|| false, &mut generous())?;
        assert_eq!(result["matches"], json!([{"path": "ok.txt", "hits": 1}]));
        assert_eq!(result["skipped"], 2);
        assert_eq!(result["truncated"], false);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn fifo_is_never_opened_for_reading() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let fifo = dir.path().join("pipe.txt");
        let status = std::process::Command::new("mkfifo").arg(&fifo).status()?;
        assert!(status.success(), "mkfifo failed");
        fs::write(dir.path().join("ok.txt"), "probe\n")?;

        // read_file 直接拒绝，不阻塞在 FIFO 打开上。
        let error =
            super::super::super::run_tool(dir.path(), "read_file", &json!({"path": "pipe.txt"}))
                .unwrap_err();
        assert!(error.to_string().contains("普通文件"), "{error}");

        // grep 跳过 FIFO，普通文件照常命中。
        let result = grep(dir.path(), "probe", &|| false, &mut generous())?;
        assert_eq!(result["matches"], json!([{"path": "ok.txt", "hits": 1}]));
        assert_eq!(result["skipped"], 1);
        assert_eq!(result["truncated"], false);

        // glob 只列名不读取，FIFO 照常列出。
        let result = glob(dir.path(), "*.txt", &|| false, &mut generous())?;
        assert_eq!(result["files"], json!(["ok.txt", "pipe.txt"]));

        // 不可读子目录：整次扫描不失败，跳过并注明（以 root 运行
        // 时权限不生效，子目录文件会被正常扫到，两种结果都接受）。
        let sub = dir.path().join("locked");
        fs::create_dir(&sub)?;
        fs::write(sub.join("inner.txt"), "probe\n")?;
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o000))?;
        let result = grep(dir.path(), "probe", &|| false, &mut generous());
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o755))?;
        let result = result?;
        let paths: Vec<&str> = result["matches"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["path"].as_str())
            .collect();
        assert!(paths.contains(&"ok.txt"), "{result}");
        if result["skipped"].as_u64().unwrap() > 1 {
            assert_eq!(result["truncated"], true);
            assert!(!paths.contains(&"locked/inner.txt"), "{result}");
        } else {
            assert!(paths.contains(&"locked/inner.txt"), "{result}");
        }
        Ok(())
    }
}
