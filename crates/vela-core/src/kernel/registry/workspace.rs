use super::{Binding, ToolEntry};
use crate::kernel::{hidden_from_model, safe_path, safe_read_path, sensitive_write_path, Turn};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{fs, path::Path};

pub(super) const TOOLS: &[ToolEntry] = &[
    ToolEntry::new(
        "read_file",
        "读取任务工作区内的 UTF-8 文本文件。",
        |_| json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
        Binding::File(|root, args| {
            let path = args["path"].as_str().context("缺少 path")?;
            let path = safe_read_path(root, path)?;
            ensure!(path.metadata()?.len() <= 1_048_576, "文件过大");
            let text = fs::read_to_string(path)?;
            // Result-level truncation is reported by the tool itself;
            // exactly 100_000 chars is complete, not truncated.
            let truncated = text.chars().count() > 100_000;
            Ok(json!({"text":text.chars().take(100_000).collect::<String>(),"truncated":truncated}))
        }),
    ),
    ToolEntry::new(
        "glob",
        "在任务工作区内按文件名模式查找文件。",
        |_| json!({"type":"object","properties":{"pattern":{"type":"string"}},"required":["pattern"]}),
        Binding::File(|root, args| {
            let pattern = args["pattern"].as_str().unwrap_or_default();
            ensure!(
                !pattern.is_empty() && !pattern.contains("..") && !pattern.starts_with('/'),
                "无效模式"
            );
            let mut files = Vec::new();
            visit_files(root, |path, filename, _| {
                if simple_match(pattern, filename) {
                    files.push(path.strip_prefix(root)?.to_string_lossy().into_owned());
                }
                Ok(())
            })?;
            files.sort();
            let truncated = files.len() > 1000;
            files.truncate(1000);
            Ok(json!({"files":files,"truncated":truncated}))
        }),
    ),
    ToolEntry::new(
        "grep",
        "在任务工作区内按字面量搜索文本。",
        |_| json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}),
        Binding::File(|root, args| {
            let query = args["query"].as_str().unwrap_or_default();
            ensure!(!query.is_empty(), "无效模式");
            let mut matches = Vec::new();
            let mut scan_truncated = false;
            visit_files(root, |path, _, metadata| {
                if metadata.len() > 1_048_576 {
                    return Ok(());
                }
                let Ok(text) = String::from_utf8(fs::read(path)?) else {
                    return Ok(());
                };
                let mut lines = text.lines();
                let hits = lines
                    .by_ref()
                    .take(2000)
                    .filter(|line| line.contains(query))
                    .count();
                scan_truncated |= lines.next().is_some();
                if hits > 0 {
                    matches.push(
                        json!({"path":path.strip_prefix(root)?.to_string_lossy(),"hits":hits}),
                    );
                }
                Ok(())
            })?;
            matches.sort_by(|left, right| left["path"].as_str().cmp(&right["path"].as_str()));
            let truncated = scan_truncated || matches.len() > 1000;
            matches.truncate(1000);
            Ok(json!({"matches":matches,"truncated":truncated}))
        }),
    ),
    ToolEntry::new(
        "write_file",
        "写入任务工作区内文件，执行前必须审批。",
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
            )?;
            turn.write(&path, content)
        }),
    ),
];

fn visit_files(
    root: &Path,
    mut visit: impl FnMut(&Path, &str, &fs::Metadata) -> Result<()>,
) -> Result<()> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let filename = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let metadata = entry.metadata()?;
            if hidden_from_model(&filename) || crate::workspace::linked(&metadata) {
                continue;
            }
            if metadata.is_dir() {
                if filename != "target" && filename != "node_modules" {
                    stack.push(path);
                }
            } else {
                visit(&path, &filename, &metadata)?;
            }
        }
    }
    Ok(())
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
