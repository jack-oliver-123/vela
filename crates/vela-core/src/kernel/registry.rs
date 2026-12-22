//! Unified tool registry for the built-in kernel (v0.1.1009 item A).
//!
//! One entry per tool carries the model-facing declaration (name,
//! description, input schema), the `risk` / `scope` marking consumed by
//! the v0.1.1010 permission system, and the dispatch routing
//! ([`ToolHandler`]). `tools()`, `tools_for()` and the handler routing
//! in `Turn::tool` all derive from this table.
//!
//! Guarantee level, stated precisely: declaration and handler-group
//! routing cannot drift, because both come from the same entry. The
//! implementation bodies inside the `File` / `Vela` groups still select
//! by tool name (via the `file_tool` / `vela_tool_kind` classifiers in
//! `kernel.rs`), so adding a tool is two edits: one entry here plus one
//! classifier arm and body arm there. That second edit is enforced, not
//! optional: a registered name with no inner arm fails the
//! dispatch-coverage probe test in this module (and is rejected by
//! `Turn::tool` at runtime instead of being misrouted), and a classifier
//! variant with no body arm is a compile error because the body matches
//! are exhaustive over the classifier enums.
//!
//! Marking only: nothing in this module gates execution. `risk` / `scope`
//! are internal metadata and are deliberately kept out of the
//! model-facing schema serialization (see `context_prefix`) and out of
//! `ToolSpec`'s own serialization.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Whether a tool only reads or can mutate state.
///
/// Serialized lowercase (`"read"` / `"write"`). The default is the
/// conservative `Write`, so a `ToolSpec` deserialized from an older
/// payload without the field is never mistaken for a read-only tool by
/// the future permission system.
///
/// Warning for v0.1.1010: `Read` means "does not mutate", not "safe to
/// auto-allow". The read-only `vela_*` tools disclose state across task
/// boundaries (`vela_diff` reads any task's diff, `vela_approvals` lists
/// every pending approval, `vela_events` / `vela_task` read any task),
/// so auto-allowing on `Read` (or `Read` + [`ToolScope::Vela`]) alone
/// would systematically widen access beyond the calling task. See
/// [`ToolScope`] for the full boundary warning.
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
/// Warning for v0.1.1010: this is the tool's primary surface, **not** an
/// effect or disclosure boundary, and it must not be consumed as one.
/// The `vela_*` group is cross-task information disclosure despite its
/// `Vela` scope: `vela_diff` reads any task's diff, `vela_approvals`
/// lists all pending approvals across tasks, and `vela_events` /
/// `vela_task` / `vela_tasks` read other tasks' state. Effects also
/// cross the named surface: `vela_create` is scoped `Vela` but creates
/// a worktree and branch in the workspace. A permission rule of the
/// form "auto-allow `Read` / `Vela`" built on this marking alone would
/// therefore auto-allow cross-task disclosure; 1010 must add its own
/// per-tool or per-target checks (e.g. same-task vs other-task) before
/// auto-allowing any `vela_*` tool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolScope {
    Workspace,
    Vela,
    #[default]
    External,
}

/// Which implementation body a tool dispatches to in `Turn::tool`.
/// The bodies themselves stay where they are (`run_tool`, `Turn::write`,
/// `Turn::vela_tool`, `Core::mcp_call`); the registry owns routing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolHandler {
    /// Read-only workspace file tools (`run_tool`).
    File,
    /// Approval-gated workspace write (`Turn::write`).
    Write,
    /// Vela's own task/event surface (`Turn::vela_tool`).
    Vela,
    Skill,
    Memory,
    /// External MCP server call (`Core::mcp_call`).
    Mcp,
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
}

impl ToolEntry {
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

fn task_id_schema() -> Value {
    json!({"type":"string","minLength":1,"description":"Vela 任务 ID"})
}

static REGISTRY: [ToolEntry; 13] = [
    ToolEntry {
        name: "skill_read",
        description: "按名称激活本轮目录中的技能，或通过 path 读取已激活技能的支持文件。",
        risk: ToolRisk::Read,
        scope: ToolScope::Vela,
        handler: ToolHandler::Skill,
        availability: ToolAvailability::Always,
        counts_toward_call_limit: true,
        schema: |_| json!({"type":"object","properties":{"name":{"type":"string"},"path":{"type":"string"}},"required":["name"],"additionalProperties":false}),
    },
    ToolEntry {
        name: "memory_suggest",
        description: "提出一条待用户确认的记忆建议，不写入文件。",
        risk: ToolRisk::Write,
        scope: ToolScope::Vela,
        handler: ToolHandler::Memory,
        availability: ToolAvailability::Always,
        counts_toward_call_limit: true,
        schema: |_| json!({"type":"object","properties":{"text":{"type":"string"}},"required":["text"],"additionalProperties":false}),
    },
    ToolEntry {
        name: "read_file",
        description: "读取任务工作区内的 UTF-8 文本文件。",
        risk: ToolRisk::Read,
        scope: ToolScope::Workspace,
        handler: ToolHandler::File,
        availability: ToolAvailability::Always,
        counts_toward_call_limit: true,
        schema: |_| {
            json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]})
        },
    },
    ToolEntry {
        name: "glob",
        description: "在任务工作区内按文件名模式查找文件。",
        risk: ToolRisk::Read,
        scope: ToolScope::Workspace,
        handler: ToolHandler::File,
        availability: ToolAvailability::Always,
        counts_toward_call_limit: true,
        schema: |_| {
            json!({"type":"object","properties":{"pattern":{"type":"string"}},"required":["pattern"]})
        },
    },
    ToolEntry {
        name: "grep",
        description: "在任务工作区内按字面量搜索文本。",
        risk: ToolRisk::Read,
        scope: ToolScope::Workspace,
        handler: ToolHandler::File,
        availability: ToolAvailability::Always,
        counts_toward_call_limit: true,
        schema: |_| {
            json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"]})
        },
    },
    ToolEntry {
        name: "write_file",
        description: "写入任务工作区内文件，执行前必须审批。",
        risk: ToolRisk::Write,
        scope: ToolScope::Workspace,
        handler: ToolHandler::Write,
        availability: ToolAvailability::Always,
        counts_toward_call_limit: true,
        schema: |_| {
            json!({"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]})
        },
    },
    ToolEntry {
        name: "vela_tasks",
        description: "只读列出 Vela 的受管任务摘要。需要工作树绝对路径时指定 includePaths。",
        risk: ToolRisk::Read,
        scope: ToolScope::Vela,
        handler: ToolHandler::Vela,
        availability: ToolAvailability::Always,
        counts_toward_call_limit: true,
        schema: |_| {
            json!({"type":"object","properties":{"includePaths":{"type":"boolean","default":false}},"additionalProperties":false})
        },
    },
    ToolEntry {
        name: "vela_task",
        description: "只读查询指定 Vela 任务的状态、引擎与工作树详情。",
        risk: ToolRisk::Read,
        scope: ToolScope::Vela,
        handler: ToolHandler::Vela,
        availability: ToolAvailability::Always,
        counts_toward_call_limit: true,
        schema: |_| {
            json!({"type":"object","properties":{"task":task_id_schema()},"required":["task"],"additionalProperties":false})
        },
    },
    ToolEntry {
        name: "vela_events",
        description: "只读查询指定 Vela 任务在 cursor 之后的事件，使用 nextCursor 续读。",
        risk: ToolRisk::Read,
        scope: ToolScope::Vela,
        handler: ToolHandler::Vela,
        availability: ToolAvailability::Always,
        counts_toward_call_limit: true,
        schema: |_| {
            json!({"type":"object","properties":{"task":task_id_schema(),"cursor":{"type":"integer","minimum":0,"default":0},"limit":{"type":"integer","minimum":1,"maximum":500,"default":200}},"required":["task"],"additionalProperties":false})
        },
    },
    ToolEntry {
        name: "vela_diff",
        description: "只读查询 Vela 任务的 Git 差异，超过 256 KiB 时标记 truncated。",
        risk: ToolRisk::Read,
        scope: ToolScope::Vela,
        handler: ToolHandler::Vela,
        availability: ToolAvailability::Always,
        counts_toward_call_limit: true,
        schema: |_| {
            json!({"type":"object","properties":{"task":task_id_schema()},"required":["task"],"additionalProperties":false})
        },
    },
    ToolEntry {
        name: "vela_approvals",
        description: "只读列出 Vela 待审请求，可按任务筛选。",
        risk: ToolRisk::Read,
        scope: ToolScope::Vela,
        handler: ToolHandler::Vela,
        availability: ToolAvailability::Always,
        counts_toward_call_limit: true,
        schema: |_| {
            json!({"type":"object","properties":{"task":task_id_schema()},"additionalProperties":false})
        },
    },
    ToolEntry {
        name: "vela_create",
        description: "写入 Vela，创建受管任务和独立工作树，不派发指令。默认使用当前仓库和内置引擎，可指定仓库 ID 和已验证的引擎 ID。",
        risk: ToolRisk::Write,
        scope: ToolScope::Vela,
        handler: ToolHandler::Vela,
        availability: ToolAvailability::Always,
        // Exempt from the bounded per-turn call limit; see field docs.
        counts_toward_call_limit: false,
        schema: |_| {
            json!({"type":"object","properties":{"repo":{"type":"string","minLength":1},"title":{"type":"string","minLength":1},"engine":{"type":"string","minLength":1,"default":super::ENGINE_ID}},"required":["title"],"additionalProperties":false})
        },
    },
    ToolEntry {
        name: "mcp_call",
        description: "调用已启用的 MCP 工具，每次由 Vela 校验授权。",
        // Conservative: an MCP tool may do anything its server allows,
        // so it is marked write/external until per-tool marking exists.
        risk: ToolRisk::Write,
        scope: ToolScope::External,
        handler: ToolHandler::Mcp,
        availability: ToolAvailability::TrustedMcpServers,
        counts_toward_call_limit: true,
        schema: |servers| {
            let servers: &[String] = servers.unwrap_or_default();
            json!({"type":"object","properties":{"server":{"enum":servers},"tool":{"type":"string"},"arguments":{"type":"object"}},"required":["server","tool","arguments"]})
        },
    },
];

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

    /// (name, risk, scope, handler) for every registered tool. This
    /// table is the expectation the registry is checked against; adding
    /// a tool without updating it fails `registry_matches_expected_table`.
    const EXPECTED: [(&str, ToolRisk, ToolScope, ToolHandler); 13] = [
        (
            "skill_read",
            ToolRisk::Read,
            ToolScope::Vela,
            ToolHandler::Skill,
        ),
        (
            "memory_suggest",
            ToolRisk::Write,
            ToolScope::Vela,
            ToolHandler::Memory,
        ),
        (
            "read_file",
            ToolRisk::Read,
            ToolScope::Workspace,
            ToolHandler::File,
        ),
        (
            "glob",
            ToolRisk::Read,
            ToolScope::Workspace,
            ToolHandler::File,
        ),
        (
            "grep",
            ToolRisk::Read,
            ToolScope::Workspace,
            ToolHandler::File,
        ),
        (
            "write_file",
            ToolRisk::Write,
            ToolScope::Workspace,
            ToolHandler::Write,
        ),
        (
            "vela_tasks",
            ToolRisk::Read,
            ToolScope::Vela,
            ToolHandler::Vela,
        ),
        (
            "vela_task",
            ToolRisk::Read,
            ToolScope::Vela,
            ToolHandler::Vela,
        ),
        (
            "vela_events",
            ToolRisk::Read,
            ToolScope::Vela,
            ToolHandler::Vela,
        ),
        (
            "vela_diff",
            ToolRisk::Read,
            ToolScope::Vela,
            ToolHandler::Vela,
        ),
        (
            "vela_approvals",
            ToolRisk::Read,
            ToolScope::Vela,
            ToolHandler::Vela,
        ),
        (
            "vela_create",
            ToolRisk::Write,
            ToolScope::Vela,
            ToolHandler::Vela,
        ),
        (
            "mcp_call",
            ToolRisk::Write,
            ToolScope::External,
            ToolHandler::Mcp,
        ),
    ];

    #[test]
    fn registry_names_are_unique() {
        let names: HashSet<&str> = registry().iter().map(|entry| entry.name).collect();
        assert_eq!(names.len(), registry().len(), "duplicate tool names");
    }

    #[test]
    fn registry_matches_expected_table() {
        assert_eq!(registry().len(), EXPECTED.len());
        for (name, risk, scope, handler) in EXPECTED {
            let entry = lookup(name).unwrap_or_else(|| panic!("{name} not registered"));
            assert_eq!(entry.risk, risk, "{name} risk");
            assert_eq!(entry.scope, scope, "{name} scope");
            assert_eq!(entry.handler, handler, "{name} handler routing");
            assert!(!entry.description.is_empty(), "{name} description");
            assert_eq!(entry.spec(None).schema["type"], "object", "{name} schema");
        }
        assert!(lookup("vela_prompt").is_none());
        assert!(lookup("terminal_open").is_none());
        assert!(lookup("").is_none());
    }

    #[test]
    fn all_six_vela_tools_are_registered_with_expected_marking() {
        let vela: Vec<&ToolEntry> = registry()
            .iter()
            .filter(|entry| entry.handler == ToolHandler::Vela)
            .collect();
        assert_eq!(vela.len(), 6);
        for entry in vela {
            assert!(entry.name.starts_with("vela_"), "{}", entry.name);
            assert_eq!(entry.scope, ToolScope::Vela, "{}", entry.name);
            let expected_risk = if entry.name == "vela_create" {
                ToolRisk::Write
            } else {
                ToolRisk::Read
            };
            assert_eq!(entry.risk, expected_risk, "{}", entry.name);
        }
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
    fn every_registered_tool_is_dispatchable_through_its_handler() {
        // Dispatch-coverage probe: resolve every declared name through
        // registry lookup -> handler group -> inner match arm, with no
        // side effects. A new File/Vela entry whose inner classifier arm
        // was forgotten (or a new Write/Mcp entry with no body of its
        // own) fails here instead of only erroring at runtime.
        for entry in registry() {
            assert!(
                super::super::dispatch_probe(entry.name),
                "{} is declared and routes to {:?} but has no inner dispatch arm",
                entry.name,
                entry.handler
            );
        }
        assert!(!super::super::dispatch_probe("vela_prompt"));
        assert!(!super::super::dispatch_probe("terminal_open"));
        assert!(!super::super::dispatch_probe(""));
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
