## 1. 依赖与协议类型准备

- [x] 1.1 在 `crates/vela-core/Cargo.toml` 为已有 `tokio` 开启 `net` feature，并在 `[target.'cfg(windows)'.dependencies]` 中添加 SDDL/Token 所需的 `windows-sys` features（仅复用成熟 crate，零新增第三方 IPC 框架）
- [x] 1.2 在 `crates/vela-core/src/lib.rs` 定义可序列化的 `PromptDispatchResult`（`Dispatched { turn }`、`PendingApproval { req_id, rule, reason }`、`Denied { rule, reason }`），并在 `crates/vela-core/src/bridge.rs` 的 `operations!` 宏中接入 `prompt_from_mcp(task, text)` 以同时支持 `Endpoint::Local` 与 `Endpoint::Wsl`

## 2. Core 策略裁决与异步审批状态机

- [x] 2.1 在 `crates/vela-core/src/lib.rs` 实现 `Core::prompt_from_mcp` 前置校验（消息非空、预算检查、任务存在未归档、已唤醒 `slot.is_some()`、未在 `active` 中运行或待审），不满足时直接报错且无副作用
- [x] 2.2 实现 `target = format!("mcp:prompt_send:{task}")` 的策略评估：复用 `matching_policy` 与 `session_grants` 物理分表；命中 L3 `Deny` 时直接返回 `Denied { rule, reason }` 且不改任务状态、不写 `message.delta`；命中 `Allow` 或有效 `session_grant` 时直接调用 `prompt_locked`
- [x] 2.3 实现默认 `Ask` 异步审批：在 `Active` 中支持 `work: None` 的预审批占位并记录回退空闲态 `idle_state = if current.state == "WORKING" { "READY_FOR_REVIEW" } else { current.state }`，写入 `permission.request`、切至 `NEEDS_YOU` 并立即返回 `PendingApproval { req_id, rule, reason }`
- [x] 2.4 适配 `Core::decide` 与后台等待线程：人工拒绝或 L3 重查覆盖为 `deny` 时直接移除占位并恢复 `idle_state`（新建未运行的 `WORKING` 初始态落至 `READY_FOR_REVIEW`，不切 `WORKING`）；人工批准（`allow_once` / `allow_session`）后在 `workspace_lock` 下原子替换占位并调用 `prompt_locked`（若前置条件已失效则写系统错误事件并恢复 `idle_state`）
- [x] 2.5 实现 5 分钟审批超时收口（写入 `permission.decision(deny, timeout)` 并恢复 `idle_state`），并确认 `Core::stop` 与重启恢复路径（`lib.rs:281`）能安全结算悬挂预审批且不重放旧 prompt

## 3. Windows Named Pipe 本机写入通道

- [x] 3.1 新增 Windows Named Pipe 服务端与客户端模块（管道名按 `VELA_HOME` 规范路径 SHA-256 前缀派生为 `\\.\pipe\vela-mcp-<16-hex>`，UTF-8 单行 JSON 帧，上限 1 MiB、超时 8s）
- [x] 3.2 服务端启用 `first_pipe_instance(true)` 与 `reject_remote_clients(true)`，通过 `windows-sys` 读取当前进程 Token 用户 SID 构造 SDDL `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;<USER_SID>)` 并用 RAII guard 释放 `LocalFree`；客户端启用 `SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION`，桌面端未运行时返回「请先启动 Vela 桌面端」
- [x] 3.3 在 `apps/native/src/ui.rs` 持有 `Arc<Endpoint>` 的生命周期内启动/停止 Named Pipe 服务端（桌面审批卡本身复用既有事件流，零 UI 组件改动）

## 4. `vela-mcp` 写工具、审计与内置 Skill

- [x] 4.1 在 `crates/vela-core/src/bin/vela-mcp.rs` 与 `crates/vela-core/src/mcp_server.rs` 新增 `--allow-write` 参数：默认模式仍仅注册 6 个只读工具（调用 `prompt_send` 返回未注册工具错误），开启 `--allow-write` 后额外注册 `prompt_send`（不注册 `approval_decide` / `commit_create`）
- [x] 4.2 扩展 `mcp_server::audit`：保持只读工具写 `read_only` 且审计失败阻断返回；`prompt_send` 按真实结果写入 `allowed` / `pending_approval` / `denied` / `error`，在 `command_or_target` 中记录规则名/原因与文本长度摘要（不落完整敏感 prompt 文本）
- [x] 4.3 更新 `mcp_server::skill_text()` 与 `generate_skill()`：在 `~/.vela/skills/vela/SKILL.md` 中清晰区分默认 6 只读工具与 `--allow-write` 开启的 `prompt_send`（含经 `approvals_list` / `events_query` 追踪审批与执行的说明），不提及 A3 未开放工具，保留 `sha256` 覆盖保护

## 5. 自动化验证与工程红线检查

- [x] 5.1 补充 `Core` 单元测试：覆盖 L3 `Deny` 无副作用透传、新建未运行任务（初始 `WORKING` 无 `active`）允许首轮派发、默认 `Ask` 异步返回、人工 `allow_once` / `allow_session` 自动派发且 `operator_policies` 未被改写、人工拒绝 / L3 重查拒绝 / 超时恢复为非 `WORKING` 空闲态（含新建任务落至 `READY_FOR_REVIEW`）、未唤醒或内存有 `active` 时直接拒绝
- [x] 5.2 补充 `mcp_server` 与 Named Pipe 集成测试：覆盖默认只读拒绝 `prompt_send`、`--allow-write` 注册 7 工具、桌面端未运行时拒写但保留只读、Named Pipe 端到端转发、写入审计落库与审计失败阻断、更新后 `SKILL.md` 内容与覆盖保护
- [x] 5.3 运行 `cargo fmt --check`、`cargo clippy --workspace --all-targets`、`cargo test -p vela-core`、`cargo build --workspace`，并核验 `openspec validate v0-1-1007-mcp-prompt-send` 通过且无新增 Node / WebView2 / Chromium 运行依赖

## 6. 本机实机验收（需人工介入）

- [ ] 6.1 启动真实 `Vela.exe` 与外部 MCP 客户端（`vela-mcp.exe serve --allow-write`），实测「`prompt_send` → 桌面审批卡弹窗 → 点击拒绝（恢复空闲态）/ 点击会话允许（自动派发且二次免弹窗）→ `events_query` 追踪回复」全闭环并记录实测证据
