//! 内置命令注册表与只读状态命令。
//!
//! 注册表是命令名、说明与参数形态的唯一真相源；`command()` 只做查表，
//! 分发仍在 `Turn::run`。四个状态命令只报告现有状态，不建 Skill / Hook /
//! SubAgent 系统（分别归 1011 / 1012 / 1013），无配置时返回明确空态。

use anyhow::Result;
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, io, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub takes_args: bool,
}

const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "status",
        description: "查看上下文与用量",
        takes_args: false,
    },
    CommandSpec {
        name: "compact",
        description: "压缩对话历史",
        takes_args: false,
    },
    CommandSpec {
        name: "mcp",
        description: "列出或调用 MCP 工具",
        takes_args: true,
    },
    CommandSpec {
        name: "skills",
        description: "列出已安装技能",
        takes_args: false,
    },
    CommandSpec {
        name: "hooks",
        description: "查看仓库钩子配置",
        takes_args: false,
    },
    CommandSpec {
        name: "agents",
        description: "列出可用引擎",
        takes_args: false,
    },
    CommandSpec {
        name: "memory",
        description: "查看记忆状态",
        takes_args: false,
    },
];

pub fn commands() -> &'static [CommandSpec] {
    COMMANDS
}

/// 识别内置命令：无参命令只接受精确匹配，带参命令接受 `/name` 或
/// `/name <args>`（与原 `/mcp` 语义一致，仅空格分隔）。未知斜杠文本返回 `None`。
pub fn command(text: &str) -> Option<&'static str> {
    let rest = text.trim().strip_prefix('/')?;
    COMMANDS
        .iter()
        .find(|spec| {
            rest == spec.name
                || (spec.takes_args
                    && rest
                        .strip_prefix(spec.name)
                        .is_some_and(|args| args.starts_with(' ')))
        })
        .map(|spec| spec.name)
}

/// `/skills`：列出技能目录（`~/.vela/skills`）下的条目名；目录不存在即空态。
pub fn skills(dir: &Path) -> Result<Value> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(json!({"skills": []}));
        }
        Err(error) => return Err(error.into()),
    };
    let mut names = Vec::new();
    for entry in entries {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(json!({"skills": names}))
}

/// `/hooks`：只报告两个钩子是否已配置与仓库是否已信任，不回显钩子命令。
pub fn hooks(configured: &BTreeMap<String, String>, trusted: bool) -> Value {
    json!({
        "PreTaskExec": configured.contains_key("PreTaskExec"),
        "PostTaskExec": configured.contains_key("PostTaskExec"),
        "trusted": trusted,
    })
}

/// `/agents`：列出可用引擎的 id、名称与状态，不回显命令、参数与环境变量。
pub fn agents(engines: &[crate::Engine]) -> Value {
    json!({
        "agents": engines
            .iter()
            .map(|engine| json!({"id": engine.id, "name": engine.name, "status": engine.status}))
            .collect::<Vec<_>>(),
    })
}

/// `/memory`：报告记忆开关与个人 / 项目索引是否存在。
pub fn memory(enabled: bool, personal_index: bool, project_index: bool) -> Value {
    json!({
        "enabled": enabled,
        "personalIndex": personal_index,
        "projectIndex": project_index,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn registry_names_are_unique_and_complete() {
        let names: Vec<_> = commands().iter().map(|spec| spec.name).collect();
        assert_eq!(
            names,
            ["status", "compact", "mcp", "skills", "hooks", "agents", "memory"]
        );
        assert_eq!(names.iter().collect::<BTreeSet<_>>().len(), names.len());
        assert!(commands().iter().all(|spec| !spec.description.is_empty()));
        let with_args: Vec<_> = commands()
            .iter()
            .filter(|spec| spec.takes_args)
            .map(|spec| spec.name)
            .collect();
        assert_eq!(with_args, ["mcp"]);
    }

    #[test]
    fn parsing_preserves_exact_and_args_semantics() {
        for name in ["status", "compact", "skills", "hooks", "agents", "memory"] {
            assert_eq!(command(&format!("/{name}")), Some(name));
            assert_eq!(command(&format!("  /{name}  ")), Some(name));
            // 无参命令带参数不再是命令，落回普通消息。
            assert_eq!(command(&format!("/{name} x")), None);
        }
        assert_eq!(command("/mcp"), Some("mcp"));
        assert_eq!(command("/mcp srv tool {}"), Some("mcp"));
        assert_eq!(command("/mcp  srv"), Some("mcp"));
        // 原语义仅空格分隔参数，制表符不算。
        assert_eq!(command("/mcp\tsrv"), None);
    }

    #[test]
    fn parsing_rejects_unknown_case_and_prefixes() {
        for text in [
            "",
            "hello",
            "/",
            "/help",
            "/Status",
            "/STATUS",
            "/MCP srv",
            "/Skills",
            "/statusx",
            "/mcpx srv",
            "/memoryy",
            "x/status",
        ] {
            assert_eq!(command(text), None, "{text:?}");
        }
    }

    #[test]
    fn skills_missing_dir_is_empty_state() {
        let home = tempfile::tempdir().unwrap();
        let content = skills(&home.path().join("skills")).unwrap();
        assert_eq!(content, json!({"skills": []}));
    }

    #[test]
    fn skills_lists_entries_sorted() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("skills");
        fs::create_dir_all(dir.join("beta")).unwrap();
        fs::create_dir_all(dir.join("alpha")).unwrap();
        assert_eq!(skills(&dir).unwrap(), json!({"skills": ["alpha", "beta"]}));
    }

    #[test]
    fn hooks_empty_and_configured_states() {
        assert_eq!(
            hooks(&BTreeMap::new(), false),
            json!({"PreTaskExec": false, "PostTaskExec": false, "trusted": false})
        );
        let configured = BTreeMap::from([("PreTaskExec".to_string(), "echo hi".to_string())]);
        assert_eq!(
            hooks(&configured, true),
            json!({"PreTaskExec": true, "PostTaskExec": false, "trusted": true})
        );
    }

    #[test]
    fn agents_empty_and_listed_states() {
        assert_eq!(agents(&[]), json!({"agents": []}));
        let engine = crate::Engine {
            id: "vela-builtin".into(),
            name: "Vela 自研内核".into(),
            command: None,
            args: vec![],
            env: BTreeMap::new(),
            status: "verified".into(),
            protocol: None,
            version: None,
            digest: "builtin".into(),
            reason: String::new(),
        };
        assert_eq!(
            agents(&[engine]),
            json!({"agents": [{"id": "vela-builtin", "name": "Vela 自研内核", "status": "verified"}]})
        );
    }

    #[test]
    fn memory_states() {
        assert_eq!(
            memory(false, false, false),
            json!({"enabled": false, "personalIndex": false, "projectIndex": false})
        );
        assert_eq!(
            memory(true, true, false),
            json!({"enabled": true, "personalIndex": true, "projectIndex": false})
        );
    }
}
