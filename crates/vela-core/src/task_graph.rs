//! Pure dependency planning; this module never executes or persists a task.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const MAX_NODES: usize = 50;
const MAX_ID_BYTES: usize = 64;
const MAX_TITLE_CHARS: usize = 160;
const MAX_ROLE_CHARS: usize = 64;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskGraphNode {
    pub(crate) id: String,
    title: String,
    role: String,
    pub(crate) depends_on: Vec<String>,
}

impl TaskGraphNode {
    /// Batch verification copies the task title into the node title, but task
    /// titles have no length cap and a batch only ever looks steps up by id.
    /// Normalize instead of rejecting, so existing long-titled tasks can
    /// still be verified: trim, cap at `MAX_TITLE_CHARS` characters (not
    /// bytes, so multibyte titles stay valid UTF-8), and fall back to the id
    /// when nothing but whitespace remains.
    pub(crate) fn normalize_title(&mut self) {
        let trimmed = self.title.trim();
        self.title = if trimmed.is_empty() {
            self.id.clone()
        } else {
            trimmed.chars().take(MAX_TITLE_CHARS).collect()
        };
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct TaskGraphPreview {
    pub layers: Vec<Vec<String>>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

pub fn preview_task_graph(nodes: &[TaskGraphNode]) -> Result<TaskGraphPreview> {
    ensure!(nodes.len() <= MAX_NODES, "最多 {MAX_NODES} 个步骤");
    let mut index = HashMap::with_capacity(nodes.len());
    for (position, node) in nodes.iter().enumerate() {
        let row = position + 1;
        ensure!(
            valid_id(&node.id),
            "第 {row} 个步骤的 ID 必须是 1–{MAX_ID_BYTES} 个字母、数字或 - _ ."
        );
        ensure!(
            index.insert(node.id.as_str(), position).is_none(),
            "步骤 ID 重复：{}",
            node.id
        );
        ensure!(
            !node.title.trim().is_empty() && node.title.chars().count() <= MAX_TITLE_CHARS,
            "步骤 {} 的标题不能为空，且最多 {MAX_TITLE_CHARS} 个字符",
            node.id
        );
        ensure!(
            node.role.chars().count() <= MAX_ROLE_CHARS,
            "步骤 {} 的角色最多 {MAX_ROLE_CHARS} 个字符",
            node.id
        );
    }

    let mut successors = vec![Vec::new(); nodes.len()];
    let mut pending = vec![0; nodes.len()];
    for (position, node) in nodes.iter().enumerate() {
        ensure!(
            node.depends_on.len() <= MAX_NODES,
            "步骤 {} 最多填写 {MAX_NODES} 个依赖",
            node.id
        );
        let mut seen = HashSet::with_capacity(node.depends_on.len());
        for dependency in &node.depends_on {
            ensure!(valid_id(dependency), "步骤 {} 有无效的依赖 ID", node.id);
            ensure!(dependency != &node.id, "步骤 {} 不能依赖自身", node.id);
            ensure!(
                seen.insert(dependency.as_str()),
                "步骤 {} 重复依赖 {dependency}",
                node.id
            );
            let Some(&predecessor) = index.get(dependency.as_str()) else {
                anyhow::bail!("步骤 {} 依赖不存在的步骤 {dependency}", node.id);
            };
            successors[predecessor].push(position);
            pending[position] += 1;
        }
    }

    // A layer contains every currently ready node. Nodes released by this batch
    // belong to the next layer even if they were immediately encountered.
    let mut ready: Vec<usize> = (0..nodes.len()).filter(|&idx| pending[idx] == 0).collect();
    let mut layers = Vec::new();
    let mut visited = 0;
    while !ready.is_empty() {
        layers.push(ready.iter().map(|&idx| nodes[idx].id.clone()).collect());
        visited += ready.len();
        let mut next = Vec::new();
        for predecessor in ready {
            for &dependent in &successors[predecessor] {
                pending[dependent] -= 1;
                if pending[dependent] == 0 {
                    next.push(dependent);
                }
            }
        }
        next.sort_unstable();
        ready = next;
    }
    ensure!(visited == nodes.len(), "依赖形成循环，无法预览");
    Ok(TaskGraphPreview { layers })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: &str, depends_on: &[&str]) -> TaskGraphNode {
        TaskGraphNode {
            id: id.into(),
            title: id.into(),
            role: String::new(),
            depends_on: depends_on.iter().map(|id| (*id).into()).collect(),
        }
    }

    fn assert_invalid(nodes: &[TaskGraphNode], message: &str) {
        let error = preview_task_graph(nodes).unwrap_err().to_string();
        assert!(error.contains(message), "{error}");
    }

    #[test]
    fn dependency_preview_accepts_forward_references_and_preserves_source_order_in_each_layer() {
        let nodes = [
            node("report", &["test", "inspect"]),
            node("test", &["change-b"]),
            node("change-a", &[]),
            node("inspect", &["change-a"]),
            node("change-b", &[]),
            node("design", &[]),
        ];
        let preview = preview_task_graph(&nodes).unwrap();
        assert_eq!(
            serde_json::to_value(preview).unwrap(),
            json!({"layers":[["change-a","change-b","design"],["test","inspect"],["report"]]})
        );
        assert!(preview_task_graph(&[]).unwrap().layers.is_empty());
    }

    #[test]
    fn dependency_preview_rejects_duplicate_unknown_self_and_cyclic_edges() {
        assert_invalid(&[node("a", &[]), node("a", &[])], "ID 重复");
        assert_invalid(&[node("a", &["missing"])], "不存在");
        assert_invalid(&[node("a", &["a"])], "不能依赖自身");
        assert_invalid(&[node("a", &[]), node("b", &["a", "a"])], "重复依赖");
        assert_invalid(
            &[node("free", &[]), node("a", &["b"]), node("b", &["a"])],
            "依赖形成循环",
        );
    }

    #[test]
    fn dependency_preview_rejects_invalid_and_oversized_input() {
        assert_invalid(&[node("", &[])], "步骤的 ID");
        assert_invalid(&[node("not allowed", &[])], "步骤的 ID");
        assert_invalid(&[node("a", &["not allowed"])], "无效的依赖 ID");
        assert_invalid(&[node(&"a".repeat(65), &[])], "步骤的 ID");
        let mut long_title = node("a", &[]);
        long_title.title = "界".repeat(161);
        assert_invalid(&[long_title], "标题");
        let mut blank_title = node("a", &[]);
        blank_title.title = " ".into();
        assert_invalid(&[blank_title], "标题");
        let mut long_role = node("a", &[]);
        long_role.role = "测".repeat(65);
        assert_invalid(&[long_role], "角色");
        assert_invalid(&[node("a", &["x"; 51])], "填写 50");
        let many: Vec<_> = (0..51).map(|i| node(&i.to_string(), &[])).collect();
        assert_invalid(&many, "最多 50 个");
    }

    #[test]
    fn normalize_title_caps_long_titles_and_falls_back_to_id() {
        // A long multibyte task title copied into a batch node is capped by
        // characters, not bytes, and then passes preview validation.
        let mut long = node("a", &[]);
        long.title = "界".repeat(200);
        long.normalize_title();
        assert_eq!(long.title, "界".repeat(MAX_TITLE_CHARS));
        assert!(preview_task_graph(&[long]).is_ok());

        // Leading whitespace must not eat the whole budget: trimming first
        // keeps the real title instead of leaving an all-blank node title.
        let mut padded = node("b", &[]);
        padded.title = format!("{}标题{}", " ".repeat(200), "长".repeat(200));
        padded.normalize_title();
        assert!(padded.title.starts_with("标题"));
        assert_eq!(padded.title.chars().count(), MAX_TITLE_CHARS);
        assert!(preview_task_graph(&[padded]).is_ok());

        let mut blank = node("c", &[]);
        blank.title = "   ".into();
        blank.normalize_title();
        assert_eq!(blank.title, "c");
        assert!(preview_task_graph(&[blank]).is_ok());
    }

    #[test]
    fn dependency_preview_matches_the_ipc_json_shape() {
        let nodes: Vec<TaskGraphNode> = serde_json::from_value(json!([
            {"id":"prepare","title":"准备","role":"research","dependsOn":[]},
            {"id":"test","title":"验收","role":"","dependsOn":["prepare"]}
        ]))
        .unwrap();
        assert_eq!(
            serde_json::to_value(preview_task_graph(&nodes).unwrap()).unwrap(),
            json!({"layers":[["prepare"],["test"]]})
        );
    }
}
