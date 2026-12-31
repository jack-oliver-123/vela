//! One declaration drives Endpoint, WSL dispatch and desktop registration.
//! Each argument lists the Endpoint type, owned transport type and optional
//! conversion. An empty command slot keeps a method off the frontend.
//! Remote options specify a non-Result or asynchronous adapter (mode),
//! a legacy WSL name (wire) or a read budget in seconds (timeout).
//! Local groups specify a WSL rejection message and optionally a platform
//! with its own error. They never enter the WSL dispatcher.

#[macro_export]
macro_rules! operation_catalog {
    ($emit:ident) => {
        $emit! {
            remote {
                repositories {
                    [vela_repositories] repositories() -> Vec<$crate::Repository>;
                    [vela_register] register(path: &Path => PathBuf; borrow) -> String;
                    [vela_session_workspace] session_workspace(hint: &str => String; borrow) -> String;
                    [vela_discard_session_workspace] discard_session_workspace(repo: &str => String; borrow) -> ();
                    [vela_preview] preview(repo: &str => String; borrow) -> (String, String);
                    [vela_trust] trust(repo: &str => String; borrow, hash: &str => String; borrow) -> ();
                    [vela_local_branch_refs] local_branch_refs(repo: &str => String; borrow) -> Vec<String>;
                }
                bots {
                    [vela_bots] bots() -> Vec<$crate::Bot>;
                    [vela_bot_tasks] bot_tasks() -> Vec<$crate::BotTask>;
                    [vela_bot_create] bot_create(name: &str => String; borrow, role: &str => String; borrow, model: Option<&str> => Option<String>; as_deref, permission: &str => String; borrow) -> $crate::Bot;
                    [vela_bot_update] bot_update(id: &str => String; borrow, name: &str => String; borrow, role: &str => String; borrow, model: Option<&str> => Option<String>; as_deref, permission: &str => String; borrow, enabled: bool => bool) -> $crate::Bot;
                    [vela_bot_delete] bot_delete(id: &str => String; borrow) -> ();
                    [vela_bot_chat] bot_chat(bot_id: &str => String; borrow, repo: &str => String; borrow) -> String;
                    [vela_bot_memory_status] bot_memory_status(bot_id: &str => String; borrow, repo: &str => String; borrow) -> $crate::MemoryStatus;
                    [vela_bot_memory] bot_memory(bot_id: &str => String; borrow, repo: &str => String; borrow) -> String;
                    [vela_bot_save_memory] bot_save_memory(bot_id: &str => String; borrow, repo: &str => String; borrow, expected: &str => String; borrow, content: &str => String; borrow) -> ();
                }
                tasks {
                    [vela_tasks] tasks() -> Vec<$crate::Task>;
                    [] activities() -> Vec<$crate::TaskActivity>;
                    [vela_events] events_page(task: &str => String; borrow, cursor: i64 => i64, limit: i64 => i64) -> Vec<$crate::Event>;
                    [vela_events_tail] events_tail(task: &str => String; borrow, cursor: i64 => i64, limit: i64 => i64) -> Vec<$crate::Event>;
                    [] create(repo: &str => String; borrow, title: &str => String; borrow, managed: bool => bool) -> String;
                    [] create_with_engine(
                        repo: &str => String; borrow,
                        title: &str => String; borrow,
                        managed: bool => bool,
                        engine: Option<&str> => Option<String>; as_deref
                    ) -> String;
                    [] create_at_branch(
                        repo: &str => String; borrow,
                        title: &str => String; borrow,
                        managed: bool => bool,
                        engine: Option<&str> => Option<String>; as_deref,
                        base_ref: &str => String; borrow
                    ) -> String;
                    [vela_sleep] sleep(task: &str => String; borrow) -> ();
                    [vela_wake] wake(task: &str => String; borrow) -> ();
                    [vela_archive] archive(task: &str => String; borrow) -> ();
                }
                engines {
                    [vela_engines] engines() -> Vec<$crate::Engine>;
                    [vela_add_engine] add_engine(
                        name: &str => String; borrow,
                        command: &Path => PathBuf; borrow,
                        args: &[String] => Vec<String>; borrow
                    ) -> String;
                    [vela_remove_engine] remove_engine(id: &str => String; borrow) -> ();
                    // Internal deadlines plus 60s for startup and profile checks.
                    [vela_probe_engine] probe_engine(id: &str => String; borrow) -> $crate::Engine, timeout 180;
                }
                providers {
                    [] providers() -> Vec<$crate::provider::Provider>;
                    [] save_provider(input: $crate::provider::ProviderInput => $crate::provider::ProviderInput) -> $crate::provider::Provider;
                    [] delete_provider(id: &str => String; borrow) -> ();
                    [] set_provider_api_key(id: &str => String; borrow, api_key: &str => String; borrow) -> ();
                    [] create_preset_provider(preset_id: &str => String; borrow, api_key: Option<String> => Option<String>) -> $crate::provider::Provider;
                    [] test_provider(id: &str => String; borrow) -> $crate::provider::ProviderTestResult, timeout 180;
                    [] default_model() -> Option<$crate::provider::ModelSelection>;
                    [] set_default_model(selection: $crate::provider::ModelSelection => $crate::provider::ModelSelection) -> ();
                    [] task_model(task: &str => String; borrow) -> Option<$crate::provider::ModelSelection>;
                    [] set_task_model(task: &str => String; borrow, selection: $crate::provider::ModelSelection => $crate::provider::ModelSelection) -> ();
                    [] task_reasoning_effort(task: &str => String; borrow) -> Option<String>;
                    [] set_task_reasoning_effort(task: &str => String; borrow, effort: Option<&str> => Option<String>; as_deref) -> ();
                    [] provider_api_key(id: &str => String; borrow) -> Option<String>;
                    [] sync_providers_from_host(
                        providers: Vec<$crate::provider::Provider> => Vec<$crate::provider::Provider>,
                        secrets: Vec<$crate::provider::ProviderSecret> => Vec<$crate::provider::ProviderSecret>,
                        default_model: Option<$crate::provider::ModelSelection> => Option<$crate::provider::ModelSelection>
                    ) -> ();
                }
                mcp {
                    [vela_mcp_servers] mcp_servers() -> Vec<$crate::McpServer>;
                    [vela_mcp_templates] mcp_templates() -> Vec<$crate::McpTemplate>, mode plain, wire "templates";
                    [vela_add_mcp_template] add_mcp_template(preset: &str => String; borrow) -> String;
                    [vela_remove_mcp] remove_mcp(id: &str => String; borrow) -> ();
                    // Internal deadlines plus 60s for startup and profile checks.
                    [vela_probe_mcp] probe_mcp(id: &str => String; borrow) -> $crate::McpServer, timeout 210;
                    [] prompt_from_mcp(task: &str => String; borrow, text: &str => String; borrow) -> $crate::PromptDispatchResult;
                }
                policy {
                    [vela_policies] policies() -> Vec<Value>;
                    [vela_set_policy] set_policy(
                        pattern: &str => String; borrow,
                        decision: &str => String; borrow,
                        reason: &str => String; borrow
                    ) -> String;
                    [vela_remove_policy] remove_policy(id: &str => String; borrow) -> ();
                    // Approval previews go directly to the GUI, never into events (#95).
                    [vela_pending_approval] pending_approval(task: &str => String; borrow) -> Option<$crate::Approval>;
                    [vela_decide] decide(request: &str => String; borrow, choice: &str => String; borrow) -> ();
                    [vela_decide_builtin_chat] decide_builtin_chat(
                        task: &str => String; borrow,
                        turn: &str => String; borrow,
                        request: &str => String; borrow,
                        text: &str => String; borrow
                    ) -> ();
                }
                conversation {
                    [vela_prompt] prompt(task: &str => String; borrow, text: &str => String; borrow) -> ();
                    [vela_steer] steer(task: &str => String; borrow, text: &str => String; borrow) -> ();
                    [vela_queue] queue(task: &str => String; borrow, text: &str => String; borrow) -> ();
                    [vela_stop] stop(task: &str => String; borrow) -> ();
                }
                workspace {
                    [vela_diff] diff(task: &str => String; borrow) -> String;
                    [vela_preview_commit] preview_commit(task: &str => String; borrow) -> $crate::workspace::CommitPreview;
                    [vela_commit] commit(
                        preview: &$crate::workspace::CommitPreview => $crate::workspace::CommitPreview; borrow,
                        message: &str => String; borrow
                    ) -> String;
                    [vela_checkpoint] checkpoint(task: &str => String; borrow, restore: bool => bool) -> String;
                    [vela_integration_preflight] integration_preflight(task: &str => String; borrow) -> $crate::IntegrationPreflight;
                    [vela_review_action] review_action(task: &str => String; borrow, action: &str => String; borrow) -> ();
                    [vela_merge_queue] merge_queue(repo: &str => String; borrow) -> $crate::merge_queue::MergeQueueSnapshot;
                    [vela_merge_queue_enqueue] merge_queue_enqueue(task: &str => String; borrow) -> ();
                    [vela_merge_queue_dequeue] merge_queue_dequeue(task: &str => String; borrow) -> ();
                    [vela_merge_queue_run] merge_queue_run(repo: &str => String; borrow) -> ();
                }
                verification {
                    [vela_verify] verify(task: String => String, tier: String => String) -> (), mode verify;
                    [vela_evidence] evidence(
                        task: &str => String; borrow,
                        run_id: &str => String; borrow,
                        step: u64 => u64,
                        name: &str => String; borrow
                    ) -> String;
                    [vela_evidence_index] evidence_index(
                        task: &str => String; borrow,
                        run_id: &str => String; borrow,
                        step: u64 => u64
                    ) -> Vec<$crate::EvidenceEntry>;
                    [vela_repair] repair(task: &str => String; borrow, run_id: &str => String; borrow) -> ();
                }
                memory {
                    [vela_memory_enabled] memory_enabled(task: &str => String; borrow) -> bool;
                    [vela_set_memory] set_memory(task: &str => String; borrow, enabled: bool => bool) -> ();
                    [vela_memory_status] memory_status(task: &str => String; borrow, project: bool => bool) -> $crate::MemoryStatus;
                    [vela_memory] memory(task: &str => String; borrow, project: bool => bool) -> String;
                    [vela_save_memory] save_memory(
                        task: &str => String; borrow,
                        project: bool => bool,
                        expected: &str => String; borrow,
                        content: &str => String; borrow
                    ) -> ();
                    [vela_memory_candidate] memory_candidate(
                        task: &str => String; borrow,
                        turn: &str => String; borrow
                    ) -> Option<String>;
                    [vela_resolve_memory_candidate] resolve_memory_candidate(
                        task: &str => String; borrow,
                        turn: &str => String; borrow,
                        save: Option<$crate::MemorySave> => Option<$crate::MemorySave>
                    ) -> ();
                }
                skills {
                    [vela_skills] skills(task: Option<&str> => Option<String>; as_deref) -> Vec<$crate::SkillStatus>;
                    [vela_preview_skill] preview_skill(name: &str => String; borrow) -> $crate::SkillPreview;
                    [vela_set_skill_enabled] set_skill_enabled(
                        task: Option<&str> => Option<String>; as_deref,
                        name: &str => String; borrow,
                        enabled: Option<bool> => Option<bool>
                    ) -> ();
                    [vela_trust_skill] trust_skill(
                        task: &str => String; borrow,
                        name: &str => String; borrow,
                        digest: Option<&str> => Option<String>; as_deref
                    ) -> ();
                    [vela_generate_skill] generate_skill() -> ();
                    [vela_skill_feedback] skill_feedback(
                        task: &str => String; borrow,
                        activation: i64 => i64,
                        useful: bool => bool
                    ) -> ();
                    [vela_preview_skill_install] preview_skill_install(
                        task: &str => String; borrow,
                        name: &str => String; borrow,
                        target: &str => String; borrow
                    ) -> $crate::SkillInstallPreview;
                    [vela_install_skill] install_skill(
                        task: &str => String; borrow,
                        preview: $crate::SkillInstallPreview => $crate::SkillInstallPreview
                    ) -> String;
                }
                overview {
                    [vela_today] today() -> String;
                    [vela_revision] revision() -> u64, mode plain;
                    // Doctor hashes every registered ACP/MCP profile file in
                    // the current environment; give it a probe-class budget
                    // instead of the ordinary one (issue #152). No frontend
                    // slot: the desktop command annotates environment and
                    // generation from its atomic capture.
                    [] doctor() -> Value, timeout 180;
                }
            }
            local {
                batch("批量验收仅支持本地工作树") {
                    [vela_verification_batch] batch_action(
                        action: $crate::bridge::BatchAction => $crate::bridge::BatchAction
                    ) -> Option<$crate::verification_batch::VerificationBatch>;
                }
                terminal("WSL 不支持 Windows ConPTY", windows, "当前平台不支持 Windows 终端") {
                    [vela_terminal_open] terminal_open(task: &str => String; borrow, rows: u16 => u16, cols: u16 => u16) -> u32;
                    [vela_terminal_write] terminal_write(task: &str => String; borrow, data: &[u8] => String; as_bytes) -> ();
                    [vela_terminal_resize] terminal_resize(task: &str => String; borrow, rows: u16 => u16, cols: u16 => u16) -> ();
                    [vela_terminal_snapshot] terminal_snapshot(task: &str => String; borrow) -> String;
                    [vela_terminal_frame] terminal_frame(task: &str => String; borrow) -> Option<$crate::TerminalFrame>;
                    [vela_terminal_close] terminal_close(task: &str => String; borrow, reason: &str => String; borrow) -> bool;
                }
            }
        }
    };
}
