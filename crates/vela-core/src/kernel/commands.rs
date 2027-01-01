//! 内置命令注册表与只读状态命令。
//!
//! 注册表是命令名、说明与参数形态的唯一真相源；`command()` 只做查表，
//! 分发仍在 `Turn::run`。状态命令只报告现有状态，无配置时返回明确空态。

use anyhow::Result;
use serde_json::{json, Value};
use std::collections::BTreeMap;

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

/// 显式调用仍走模型轮次，不能被 `command` 当作本地命令从历史移除。
pub fn skill_invocation(text: &str) -> Result<Option<(&str, &str)>> {
    let Some(input) = text.trim().strip_prefix("/skill:") else {
        return Ok(None);
    };
    let (name, query) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
    anyhow::ensure!(crate::skills::valid_name(name), "技能名称无效");
    Ok(Some((name, query.trim_start())))
}

pub fn skills(items: &[crate::SkillStatus]) -> Value {
    let mut sorted: Vec<_> = items.iter().collect();
    sorted.sort_unstable_by_key(|s| &s.name);
    let mut result = json!({"skills": sorted.iter().take(100).map(|s| json!({
        "name":s.name,"version":s.version,"source":s.source,"valid":s.valid,
        "trusted":s.trusted,"enabled":s.enabled,"externalOnly":s.external_only,"reason":s.reason
    })).collect::<Vec<_>>()});
    if sorted.len() > 100 {
        result["total"] = json!(sorted.len());
        result["truncated"] = json!(true);
    }
    result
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

/// `/memory`：报告记忆开关，以及个人 / 项目索引的位置与条目数
/// （条目数 = 索引非空行数，位置为相对 `~/.vela` 的路径）。
pub fn memory(
    enabled: bool,
    personal: &crate::MemoryStatus,
    project: &crate::MemoryStatus,
) -> Value {
    let mut result = json!({
        "enabled":enabled, "personalEntries":personal.entries, "personalLocation":personal.location,
        "projectEntries":project.entries, "projectLocation":project.location,
    });
    let warnings: Vec<_> = [personal, project]
        .into_iter()
        .filter(|s| s.warning || s.oversized)
        .collect();
    if !warnings.is_empty() {
        result["warnings"] = json!(warnings);
    }
    result
}

/// `/memory`（Bot 任务）：只有 Bot 作用域一层，报告 Bot
/// 路径与条目数，不再显示个人/项目共享位置（issue #477）。
pub fn memory_bot(enabled: bool, bot: &crate::MemoryStatus) -> Value {
    let mut result = json!({
        "enabled":enabled, "botEntries":bot.entries, "botLocation":bot.location,
    });
    if bot.warning || bot.oversized {
        result["warnings"] = json!([bot]);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeSet, fs};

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
        let core = crate::Core::open(home.path().to_owned()).unwrap();
        let content = skills(&core.skills(None).unwrap());
        assert_eq!(content, json!({"skills": []}));
    }

    #[test]
    fn skills_lists_only_skill_md_dirs_sorted_and_capped() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("skills");
        for name in ["beta", "alpha"] {
            fs::create_dir_all(dir.join(name)).unwrap();
            fs::write(dir.join(name).join("SKILL.md"), "# skill\n").unwrap();
        }
        // 无 SKILL.md 的目录与普通文件不算技能。
        fs::create_dir_all(dir.join("empty-dir")).unwrap();
        fs::write(dir.join("stray.txt"), "stray\n").unwrap();
        let core = crate::Core::open(home.path().to_owned()).unwrap();
        let initial = skills(&core.skills(None).unwrap());
        assert_eq!(initial["skills"].as_array().unwrap().len(), 2);
        assert_eq!(initial["skills"][0]["name"], "alpha");
        assert_eq!(initial["skills"][0]["valid"], false);
        assert!(initial["skills"][0].get("description").is_none());

        for index in 0..101 {
            let name = format!("skill-{index:03}");
            fs::create_dir_all(dir.join(&name)).unwrap();
            fs::write(dir.join(&name).join("SKILL.md"), "# skill\n").unwrap();
        }
        let listed = skills(&core.skills(None).unwrap());
        assert_eq!(listed["total"], 103);
        assert_eq!(listed["truncated"], true);
        let names = listed["skills"].as_array().unwrap();
        assert_eq!(names.len(), 100);
        assert_eq!(names[0]["name"], "alpha");
        assert_eq!(names[99]["name"], "skill-097");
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
            name: "Vela".into(),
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
            json!({"agents": [{"id": "vela-builtin", "name": "Vela", "status": "verified"}]})
        );
    }

    /// 发送一条 prompt 并等轮次结束，返回该轮 agent / system 文本。
    fn prompt_text(
        core: &std::sync::Arc<crate::Core>,
        task: &str,
        text: &str,
    ) -> Result<(String, String)> {
        let cursor = core
            .events(task, 0)?
            .last()
            .map(|event| event.seq)
            .unwrap_or(0);
        core.prompt(task, text)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while core.task(task)?.state != "READY_FOR_REVIEW" {
            assert!(std::time::Instant::now() < deadline, "{text} 轮次未结束");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut agent = String::new();
        let mut system = String::new();
        for event in core.events(task, cursor)? {
            if event.kind != "message.delta" {
                continue;
            }
            let chunk = event.data["chunk"].as_str().unwrap_or_default();
            match event.data["role"].as_str() {
                Some("agent") => agent.push_str(chunk),
                Some("system") => system.push_str(chunk),
                _ => {}
            }
        }
        Ok((agent, system))
    }

    fn prompt_json(core: &std::sync::Arc<crate::Core>, task: &str, text: &str) -> Result<Value> {
        let (agent, system) = prompt_text(core, task, text)?;
        assert!(system.is_empty(), "{text} 不应中断：{system}");
        assert!(!agent.trim().contains('\n'), "{text} 应为一行：{agent}");
        let name = text.trim_start_matches('/');
        Ok(serde_json::from_str(
            agent
                .strip_prefix(&format!("{name} "))
                .unwrap_or_else(|| panic!("{text} 输出形态异常：{agent}")),
        )?)
    }

    /// 接线层：曾信任仓库配置变更后，只读诊断命令仍可达且报告 trusted:false；
    /// /mcp 仍被信任校验挡住。覆盖路径、哈希比较与参数顺序。
    #[test]
    fn prompt_commands_stay_reachable_after_trusted_config_changes() -> Result<()> {
        use anyhow::Context as _;
        let repo = tempfile::tempdir()?;
        let hook = repo.path().join(".vela/hooks/PreTaskExec");
        fs::create_dir_all(hook.parent().unwrap())?;
        fs::write(&hook, "echo secret-hook-command\n")?;

        let home = tempfile::tempdir()?;
        fs::create_dir_all(home.path().join("skills/alpha"))?;
        fs::write(
            home.path().join("skills/alpha/SKILL.md"),
            "---\nname: alpha\ndescription: secret-description\n---\n# alpha\n",
        )?;
        fs::create_dir_all(home.path().join("skills/empty-dir"))?;
        fs::write(home.path().join("skills/stray.txt"), "stray\n")?;
        let core = crate::Core::open(home.path().to_owned())?;
        // 直接落仓库 / 任务 / 会话行：命令路径不调用 Git，而 Linux 下 Git
        // 经原生 helper 执行，单测环境没有该 helper。信任与 prompt 走真实路径。
        let repo_id = "repo-commands";
        let task = "task-commands";
        let root = repo.path().to_string_lossy().into_owned();
        core.db()?
            .execute(
                "INSERT INTO repositories(id,name,root_path,env_kind,default_base_ref,created_at)
             VALUES(?1,'repo',?2,?3,'HEAD',0)",
                (
                    repo_id,
                    &root,
                    if cfg!(windows) { "windows" } else { "wsl" },
                ),
            )
            .context("seed repository")?;
        core.db()?
            .execute(
                "INSERT INTO tasks(id,repo_id,mode,exec_mode,sandbox_tier,engine_id,title,
             branch_name,base_ref,worktree_path,owns_worktree,slot,ports_json,state,
             created_at,updated_at)
             VALUES(?1,?2,'vela','local','workspaceWrite',?3,'命令','main','HEAD',?4,
             0,0,'{}','READY_FOR_REVIEW',0,0)",
                (task, repo_id, crate::kernel::ENGINE_ID, &root),
            )
            .context("seed task")?;
        core.db()?
            .execute(
                "INSERT INTO sessions(id,task_id,engine_id,created_at) VALUES(?1,?2,?3,0)",
                (format!("session-{task}"), task, crate::kernel::ENGINE_ID),
            )
            .context("seed session")?;
        core.trust(repo_id, &core.preview(repo_id)?.0)
            .context("trust")?;
        core.set_memory(task, true).context("set_memory")?;
        core.save_memory(task, false, "", "个人甲\n个人乙\n")?;
        core.save_memory(task, true, "", "项目丙\n")?;

        // 信任有效时哈希比较为真。
        assert_eq!(
            prompt_json(&core, task, "/hooks")?,
            json!({"PreTaskExec": true, "PostTaskExec": false, "trusted": true})
        );

        // 配置变更使已存哈希失效：诊断命令必须仍可达并报告 trusted:false。
        fs::write(&hook, "echo changed-secret-hook\n")?;
        assert_eq!(
            prompt_json(&core, task, "/hooks")?,
            json!({"PreTaskExec": true, "PostTaskExec": false, "trusted": false})
        );
        let report = prompt_json(&core, task, "/skills")?;
        let alpha = &report["skills"][0];
        assert_eq!(alpha["name"], "alpha");
        assert_eq!(alpha["trusted"], false);
        assert!(alpha["reason"].is_string());
        assert!(!report.to_string().contains("secret-description"));
        assert_eq!(
            prompt_json(&core, task, "/memory")?,
            json!({
                "enabled": true,
                "personalEntries": 2,
                "personalLocation": "memory/INDEX.md",
                "projectEntries": 1,
                "projectLocation": format!("projects/{repo_id}/memory/INDEX.md"),
            })
        );
        let status = prompt_json(&core, task, "/status")?;
        assert_eq!(status["engine"], crate::kernel::ENGINE_ID);
        assert_eq!(status["tools"], crate::kernel::tools().len());

        fs::write(home.path().join("memory/INDEX.md"), "x".repeat(16385))?;
        let report = prompt_json(&core, task, "/memory")?;
        assert!(report["personalEntries"].is_null());
        assert_eq!(report["warnings"][0]["oversized"], true);
        assert_eq!(
            prompt_json(&core, task, "/status")?["engine"],
            crate::kernel::ENGINE_ID
        );
        assert_eq!(
            prompt_json(&core, task, "/compact")?["historyRetainedOnDisk"],
            true
        );
        // /mcp 会执行工具，信任校验不得被诊断路径放宽。
        let (agent, system) = prompt_text(&core, task, "/mcp")?;
        assert!(agent.is_empty(), "/mcp 不应在未信任时返回结果：{agent}");
        assert!(
            system.contains("仓库未信任或配置已变更"),
            "/mcp 应被信任校验挡住：{system}"
        );

        // 钩子命令原文不得出现在任何事件文本中。
        for event in core.events(task, 0)? {
            let text = event.data.to_string();
            assert!(!text.contains("secret-hook"), "钩子命令泄漏：{text}");
        }
        Ok(())
    }

    #[test]
    fn memory_states() {
        let status = |location: &str, entries| crate::MemoryStatus {
            location: location.into(),
            entries: Some(entries),
            bytes: 0,
            oversized: false,
            warning: false,
        };
        // 空态仍是一行 JSON，计数为 0、位置照常报告。
        assert_eq!(
            memory(
                false,
                &status("memory/INDEX.md", 0),
                &status("projects/repo-1/memory/INDEX.md", 0),
            ),
            json!({
                "enabled": false,
                "personalEntries": 0,
                "personalLocation": "memory/INDEX.md",
                "projectEntries": 0,
                "projectLocation": "projects/repo-1/memory/INDEX.md",
            })
        );
        assert_eq!(
            memory(
                true,
                &status("memory/INDEX.md", 2),
                &status("projects/repo-1/memory/INDEX.md", 1),
            ),
            json!({
                "enabled": true,
                "personalEntries": 2,
                "personalLocation": "memory/INDEX.md",
                "projectEntries": 1,
                "projectLocation": "projects/repo-1/memory/INDEX.md",
            })
        );
        // Bot 任务只报告 Bot 作用域路径（issue #477）。
        assert_eq!(
            memory_bot(
                true,
                &status("bots/bot-1/projects/repo-1/memory/INDEX.md", 3),
            ),
            json!({
                "enabled": true,
                "botEntries": 3,
                "botLocation": "bots/bot-1/projects/repo-1/memory/INDEX.md",
            })
        );
    }
}
