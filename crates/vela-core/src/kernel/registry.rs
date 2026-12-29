//! Each built-in tool binds its schema to an executable handler. The binding
//! supplies its policy metadata and the registry preserves declaration order.
//! Only the model-facing fields of a declaration enter the cache prefix.

mod personal;
pub(in crate::kernel) mod product;
mod vela;
mod workspace;

use super::Turn;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{path::Path, sync::LazyLock, time::Duration};

/// Whether a tool only reads or can mutate state.
///
/// Serialized lowercase (`"read"` / `"write"`). The default is the
/// conservative `Write`, so a `ToolSpec` deserialized from an older
/// payload without the field is never mistaken for a read-only tool by
/// the permission system.
///
/// Read-only tools may disclose other tasks' data. Handlers check the
/// target before granting access, including for [`ToolScope::Vela`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolRisk {
    Read,
    #[default]
    Write,
}

/// What a tool primarily acts on: the task worktree, Vela itself, or an
/// external system (MCP server).
///
/// Serialized lowercase (`"workspace"` / `"vela"` / `"external"`). The
/// default is the conservative `External` for the same reason as
/// [`ToolRisk`].
///
/// Scope describes the primary target. A Vela tool can also affect the
/// workspace (e.g. `vela_create` creates a worktree and branch) or disclose
/// other tasks' data (e.g. `vela_approvals` lists pending approvals).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolScope {
    Workspace,
    Vela,
    #[default]
    External,
}

/// Public handler group for policy inspection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolHandler {
    /// Read-only workspace file tools.
    File,
    /// Approval-gated workspace write (`Turn::write`).
    Write,
    /// Vela's own task/event surface.
    Vela,
    Skill,
    Memory,
    /// External MCP server call (`Core::mcp_call`).
    Mcp,
    /// Domain-grouped product management tools (`registry::product`).
    Product,
}

/// When a tool is offered to the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolAvailability {
    /// Always present in `tools()`.
    Always,
    /// Only when the repository is trusted and has MCP servers enabled;
    /// its schema embeds the sorted server list, so it is materialized
    /// by `tools_for()` instead of `tools()`.
    TrustedMcpServers,
}

/// Model-facing tool declaration plus internal `risk` / `scope` marking.
///
/// `risk` and `scope` default on deserialization so payloads written
/// before v0.1.1009 (name / description / schema only) still parse.
/// They are `skip_serializing`: the marking is internal policy metadata
/// for v0.1.1010, read in-process from the registry or these fields, and
/// must never leak into a serialized declaration sent to the model
/// (where it would also churn the stable context prefix). No current
/// consumer serializes `ToolSpec` expecting the marking back; a future
/// one that needs it persisted must serialize it explicitly, not via
/// this struct.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub schema: Value,
    #[serde(default, skip_serializing)]
    pub risk: ToolRisk,
    #[serde(default, skip_serializing)]
    pub scope: ToolScope,
}

/// Builds a tool's input schema. The argument is the sorted list of
/// enabled MCP servers, only meaningful for `mcp_call`; every other
/// tool ignores it and returns a fixed schema.
type SchemaBuilder = fn(Option<&[String]>) -> Value;

/// One registration entry: declaration + marking + dispatch routing.
#[derive(Clone, Copy, Debug)]
pub struct ToolEntry {
    pub name: &'static str,
    pub description: &'static str,
    pub risk: ToolRisk,
    pub scope: ToolScope,
    pub handler: ToolHandler,
    pub availability: ToolAvailability,
    /// Whether calls count toward the bounded per-turn tool-call limit.
    /// `vela_create` is exempt (user decision 2026-12-14: task creation
    /// is governed by the request and available worktree slots, not by
    /// the per-turn cap); every other tool counts.
    pub counts_toward_call_limit: bool,
    schema: SchemaBuilder,
    binding: Binding,
}

type TurnHandler = fn(&Turn<'_>, &Value, &str, Duration) -> Result<Value>;
type QueryHandler = fn(&Turn<'_>, &Value, &str, &str, Duration) -> Result<Value>;

/// File reads receive the workspace root plus a cancellation probe
/// (long scans check it periodically, issue #124). Vela queries also
/// receive the registered name for their cross-task approval target.
#[derive(Clone, Copy, Debug)]
enum Binding {
    File(fn(&Path, &Value, &dyn Fn() -> bool) -> Result<Value>),
    Write(TurnHandler),
    VelaRead(QueryHandler),
    VelaWrite(TurnHandler),
    Skill(TurnHandler),
    Memory(TurnHandler),
    Mcp(TurnHandler),
    Product(QueryHandler),
}

impl Binding {
    const fn policy(self) -> (ToolRisk, ToolScope, ToolHandler) {
        use ToolRisk::{Read, Write};
        use ToolScope::{External, Vela, Workspace};
        match self {
            Self::File(_) => (Read, Workspace, ToolHandler::File),
            Self::Write(_) => (Write, Workspace, ToolHandler::Write),
            Self::VelaRead(_) => (Read, Vela, ToolHandler::Vela),
            Self::VelaWrite(_) => (Write, Vela, ToolHandler::Vela),
            Self::Skill(_) => (Read, Vela, ToolHandler::Skill),
            Self::Memory(_) => (Write, Vela, ToolHandler::Memory),
            Self::Mcp(_) => (Write, External, ToolHandler::Mcp),
            Self::Product(_) => (Write, Vela, ToolHandler::Product),
        }
    }
}

impl ToolEntry {
    const fn new(
        name: &'static str,
        description: &'static str,
        schema: SchemaBuilder,
        binding: Binding,
    ) -> Self {
        let (risk, scope, handler) = binding.policy();
        Self {
            name,
            description,
            schema,
            risk,
            scope,
            handler,
            binding,
            availability: ToolAvailability::Always,
            counts_toward_call_limit: true,
        }
    }

    const fn without_call_limit(mut self) -> Self {
        self.counts_toward_call_limit = false;
        self
    }

    pub(super) fn args_preview(&self, args: &Value) -> Value {
        match self.binding {
            Binding::Skill(_) => args["name"]
                .as_str()
                .filter(|name| crate::skills::valid_name(name))
                .map_or(Value::Null, |name| json!(name)),
            Binding::Memory(_) => Value::Null,
            Binding::VelaWrite(_) => args["title"].clone(),
            Binding::VelaRead(_) => args["task"].clone(),
            Binding::Product(_) => {
                if args["task"].is_string() {
                    args["task"].clone()
                } else {
                    args["action"].clone()
                }
            }
            Binding::File(_) | Binding::Write(_) | Binding::Mcp(_) => args["path"].clone(),
        }
    }

    pub(super) fn dispatch(
        &self,
        turn: &Turn<'_>,
        args: &Value,
        call: &str,
        timeout: Duration,
    ) -> Result<Value> {
        ensure!(
            (self.risk, self.scope, self.handler) == self.binding.policy(),
            "未定义工具权限：{}",
            self.name
        );
        if self.handler == ToolHandler::Vela {
            ensure!(args.is_object(), "工具参数必须为 JSON 对象");
        }
        match self.binding {
            Binding::File(run) => run(turn.cwd, args, &|| turn.cancelled()),
            Binding::VelaRead(run) | Binding::Product(run) => {
                run(turn, args, self.name, call, timeout)
            }
            Binding::Write(run)
            | Binding::VelaWrite(run)
            | Binding::Skill(run)
            | Binding::Memory(run)
            | Binding::Mcp(run) => run(turn, args, call, timeout),
        }
    }

    /// Materialize the declaration for this entry. `mcp_servers` is the
    /// sorted enabled-server list, required for `mcp_call` and ignored
    /// by all other tools.
    pub fn spec(&self, mcp_servers: Option<&[String]>) -> ToolSpec {
        ToolSpec {
            name: self.name.into(),
            description: self.description.into(),
            schema: (self.schema)(mcp_servers),
            risk: self.risk,
            scope: self.scope,
        }
    }
}

const MCP_CALL: ToolEntry = ToolEntry {
    availability: ToolAvailability::TrustedMcpServers,
    ..ToolEntry::new(
        "mcp_call",
        "Invoke an enabled MCP tool. Vela verifies authorization for each call.",
        |servers| {
            let servers: &[String] = servers.unwrap_or_default();
            json!({"type":"object","properties":{"server":{"enum":servers},"tool":{"type":"string"},"arguments":{"type":"object"}},"required":["server","tool","arguments"]})
        },
        Binding::Mcp(|turn, args, _, _| {
            turn.core.mcp_call(
                turn.task,
                args["server"].as_str().context("缺少 MCP 服务")?,
                args["tool"].as_str().context("缺少 MCP 工具")?,
                &args["arguments"],
            )
        }),
    )
};

static REGISTRY: LazyLock<Vec<ToolEntry>> = LazyLock::new(|| {
    [
        personal::TOOLS,
        workspace::TOOLS,
        vela::TOOLS,
        product::TOOLS,
        &[MCP_CALL],
    ]
    .concat()
});

#[cfg(test)]
pub(crate) fn run_tool(root: &Path, name: &str, args: &Value) -> Result<Value> {
    match lookup(name).map(|entry| entry.binding) {
        Some(Binding::File(run)) => run(root, args, &|| false),
        _ => anyhow::bail!("未知内置工具：{name}"),
    }
}

/// Every registered tool, in registration order. Model-facing order is
/// not this order: `context_prefix` sorts by name for a stable prefix.
pub fn registry() -> &'static [ToolEntry] {
    &REGISTRY
}

/// Look up a tool by name. `None` means unknown; callers must fail
/// loudly rather than fall through to a default handler.
pub fn lookup(name: &str) -> Option<&'static ToolEntry> {
    REGISTRY.iter().find(|entry| entry.name == name)
}

/// Whether a call to `name` counts toward the bounded per-turn
/// tool-call limit. Unknown names count (conservative; they error out
/// at dispatch anyway).
pub fn counts_toward_call_limit(name: &str) -> bool {
    lookup(name).is_none_or(|entry| entry.counts_toward_call_limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registry_names_are_unique_and_declarations_complete() {
        let mut names = HashSet::new();
        for entry in registry() {
            let name = entry.name;
            assert!(!name.is_empty());
            assert!(names.insert(name), "duplicate tool name: {name}");
            assert!(!entry.description.is_empty(), "{name} description");
            let schema = entry.spec(None).schema;
            assert_eq!(schema["type"], "object", "{name} schema");
            assert!(schema["properties"].is_object(), "{name} properties");
        }
        assert!(lookup("vela_prompt").is_none());
        assert!(lookup("terminal_open").is_none());
        assert!(lookup("").is_none());
    }

    #[test]
    fn existing_tools_keep_their_policy() {
        use ToolHandler as H;
        use ToolRisk::{Read, Write};
        use ToolScope::{External, Vela, Workspace};
        for (name, risk, scope, handler) in [
            ("skill_read", Read, Vela, H::Skill),
            ("memory_suggest", Write, Vela, H::Memory),
            ("read_file", Read, Workspace, H::File),
            ("glob", Read, Workspace, H::File),
            ("grep", Read, Workspace, H::File),
            ("write_file", Write, Workspace, H::Write),
            ("vela_tasks", Read, Vela, H::Vela),
            ("vela_task", Read, Vela, H::Vela),
            ("vela_events", Read, Vela, H::Vela),
            ("vela_diff", Read, Vela, H::Vela),
            ("vela_approvals", Read, Vela, H::Vela),
            ("vela_create", Write, Vela, H::Vela),
            ("vela_task_control", Write, Vela, H::Product),
            ("vela_workspace_ops", Write, Vela, H::Product),
            ("vela_catalog", Write, Vela, H::Product),
            ("vela_policy_ops", Write, Vela, H::Product),
            ("vela_memory_skills", Write, Vela, H::Product),
            ("vela_terminal_ops", Write, Vela, H::Product),
            ("vela_ops_status", Write, Vela, H::Product),
            ("mcp_call", Write, External, H::Mcp),
        ] {
            let entry = lookup(name).unwrap_or_else(|| panic!("{name} not registered"));
            if handler != H::Mcp {
                assert_eq!(entry.availability, ToolAvailability::Always, "{name}");
            }
            assert_eq!(
                (entry.risk, entry.scope, entry.handler),
                (risk, scope, handler),
                "{name}"
            );
        }
    }

    fn with_turn(test: impl FnOnce(&Turn<'_>) -> Result<()>) -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = tempfile::tempdir()?;
        let core = crate::Core::open(home.path().to_owned())?;
        test(&Turn {
            core: &core,
            task: "test-task",
            turn: "test-turn",
            cwd: root.path(),
            control: None,
        })
    }

    #[test]
    fn inconsistent_policy_is_rejected_before_execution() -> Result<()> {
        with_turn(|turn| {
            for mut entry in registry().iter().copied() {
                entry.risk = match entry.risk {
                    ToolRisk::Read => ToolRisk::Write,
                    ToolRisk::Write => ToolRisk::Read,
                };
                let error = entry
                    .dispatch(turn, &Value::Null, "bad", Duration::ZERO)
                    .unwrap_err();
                assert_eq!(error.to_string(), format!("未定义工具权限：{}", entry.name));
            }
            Ok(())
        })
    }

    #[test]
    fn file_bindings_use_the_workspace_and_respect_hidden_paths() -> Result<()> {
        with_turn(|turn| {
            std::fs::write(turn.cwd.join("note.txt"), "needle")?;
            std::fs::write(turn.cwd.join(".env"), "needle")?;
            let run = |name: &str, args: Value| {
                lookup(name)
                    .unwrap()
                    .dispatch(turn, &args, "test", Duration::ZERO)
            };
            assert_eq!(
                run("read_file", json!({"path":"note.txt"}))?["text"],
                "needle"
            );
            assert!(run("read_file", json!({"path":".env"})).is_err());
            assert_eq!(
                run("glob", json!({"pattern":"*"}))?["files"],
                json!(["note.txt"])
            );
            assert_eq!(
                run("grep", json!({"query":"needle"}))?["matches"],
                json!([{"path":"note.txt","hits":1}])
            );
            Ok(())
        })
    }

    #[test]
    fn vela_queries_apply_argument_checks_before_requesting_access() -> Result<()> {
        with_turn(|turn| {
            let run = |name: &str, args: Value| {
                lookup(name)
                    .unwrap()
                    .dispatch(turn, &args, "test", Duration::ZERO)
            };
            assert_eq!(
                run("vela_events", json!({"task":"other","cursor":-1}))
                    .unwrap_err()
                    .to_string(),
                "cursor 必须是非负整数"
            );
            assert_eq!(
                run("vela_approvals", json!({"task":turn.task}))?,
                json!({"approvals":[]})
            );
            assert_eq!(
                run("vela_create", Value::Null).unwrap_err().to_string(),
                "工具参数必须为 JSON 对象"
            );
            Ok(())
        })
    }

    #[test]
    fn tools_specs_exactly_match_registry() {
        let specs = super::super::tools();
        let always: Vec<&ToolEntry> = registry()
            .iter()
            .filter(|entry| entry.availability == ToolAvailability::Always)
            .collect();
        assert_eq!(specs.len(), always.len());
        for (spec, entry) in specs.iter().zip(&always) {
            assert_eq!(*spec, entry.spec(None), "spec drift for {}", entry.name);
        }
        // mcp_call is conditional on a trusted repo; never in tools().
        assert!(specs.iter().all(|spec| spec.name != "mcp_call"));
        let mcp = lookup("mcp_call").unwrap();
        assert_eq!(mcp.availability, ToolAvailability::TrustedMcpServers);
        let servers = vec!["alpha".to_string(), "beta".to_string()];
        let spec = mcp.spec(Some(&servers));
        assert_eq!(spec.risk, ToolRisk::Write);
        assert_eq!(spec.scope, ToolScope::External);
        assert_eq!(
            spec.schema["properties"]["server"]["enum"],
            json!(["alpha", "beta"])
        );
    }

    #[test]
    fn vela_create_is_exempt_from_the_call_limit_and_nothing_else_is() {
        for entry in registry() {
            assert_eq!(
                entry.counts_toward_call_limit,
                entry.name != "vela_create",
                "{} limit flag",
                entry.name
            );
            assert_eq!(
                counts_toward_call_limit(entry.name),
                entry.counts_toward_call_limit
            );
        }
        assert!(!counts_toward_call_limit("vela_create"));
        assert!(counts_toward_call_limit("write_file"));
        assert!(counts_toward_call_limit("no_such_tool"));
    }

    #[test]
    fn risk_and_scope_serialize_lowercase_and_default_conservatively() {
        assert_eq!(serde_json::to_string(&ToolRisk::Read).unwrap(), "\"read\"");
        assert_eq!(
            serde_json::to_string(&ToolRisk::Write).unwrap(),
            "\"write\""
        );
        assert_eq!(
            serde_json::to_string(&ToolScope::Workspace).unwrap(),
            "\"workspace\""
        );
        assert_eq!(serde_json::to_string(&ToolScope::Vela).unwrap(), "\"vela\"");
        assert_eq!(
            serde_json::to_string(&ToolScope::External).unwrap(),
            "\"external\""
        );
        // Pre-1009 payload without risk/scope still parses, conservatively.
        let legacy: ToolSpec = serde_json::from_value(json!({
            "name": "read_file",
            "description": "d",
            "schema": {"type": "object"}
        }))
        .unwrap();
        assert_eq!(legacy.risk, ToolRisk::Write);
        assert_eq!(legacy.scope, ToolScope::External);
        // The marking itself never serializes with the declaration, so a
        // ToolSpec serialized straight to the model cannot leak it (or
        // churn the context prefix). It is still read in-process.
        let spec = lookup("read_file").unwrap().spec(None);
        assert_eq!(spec.risk, ToolRisk::Read);
        assert_eq!(spec.scope, ToolScope::Workspace);
        let current = serde_json::to_value(&spec).unwrap();
        let keys: HashSet<&str> = current
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, HashSet::from(["name", "description", "schema"]));
        // A payload that does carry the marking still parses it.
        let marked: ToolSpec = serde_json::from_value(json!({
            "name": "read_file",
            "description": "d",
            "schema": {"type": "object"},
            "risk": "read",
            "scope": "workspace"
        }))
        .unwrap();
        assert_eq!(marked.risk, ToolRisk::Read);
        assert_eq!(marked.scope, ToolScope::Workspace);
    }

    #[test]
    fn context_prefix_is_byte_identical_and_order_independent() {
        let root = tempfile::tempdir().unwrap();
        let specs = super::super::tools();
        let first = serde_json::to_vec(&super::super::context_prefix(root.path(), &specs).unwrap())
            .unwrap();
        let second =
            serde_json::to_vec(&super::super::context_prefix(root.path(), &specs).unwrap())
                .unwrap();
        assert_eq!(first, second, "context_prefix not byte-stable");

        let mut shuffled = specs.clone();
        shuffled.reverse();
        shuffled.rotate_left(3);
        assert_ne!(
            shuffled.iter().map(|s| &s.name).collect::<Vec<_>>(),
            specs.iter().map(|s| &s.name).collect::<Vec<_>>(),
            "shuffle must actually reorder"
        );
        let shuffled_bytes =
            serde_json::to_vec(&super::super::context_prefix(root.path(), &shuffled).unwrap())
                .unwrap();
        assert_eq!(
            first, shuffled_bytes,
            "context_prefix depends on input order"
        );
    }

    #[test]
    fn context_prefix_keeps_risk_and_scope_out_of_the_model_schema() {
        let root = tempfile::tempdir().unwrap();
        let messages = super::super::context_prefix(root.path(), &super::super::tools()).unwrap();
        let schema: Value = serde_json::from_str(&messages[1].content).unwrap();
        let items = schema.as_array().unwrap();
        assert_eq!(items.len(), super::super::tools().len());
        let names: Vec<&str> = items
            .iter()
            .map(|item| item["name"].as_str().unwrap())
            .collect();
        let sorted = {
            let mut copy = names.clone();
            copy.sort_unstable();
            copy
        };
        assert_eq!(names, sorted, "tools not sorted by name in prefix");
        for item in items {
            let keys: HashSet<&str> = item
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(
                keys,
                HashSet::from(["name", "description", "inputSchema"]),
                "model-facing schema for {} leaked internal fields",
                item["name"]
            );
        }
    }
}
