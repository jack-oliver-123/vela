## Context

`v0.1.1007` 轨道 A1（`v0-1-1007-agent-tooling`，已归档）交付了本机只读 stdio MCP Server（`vela-mcp.exe`），但出于 `native.lock` 独占锁约束，A1 的 `vela-mcp.exe` 不持有 `Core`，仅以 `SQLITE_OPEN_READ_ONLY` 查库并单独写 `audit_logs`。

轨道 A2 需要新增首个外部写入工具 `prompt_send`，它必须真正触发 `Core::prompt`（涉及 `workspace_lock`、`active` 内存态、引擎进程与 Windows Job Object、`events.seq` 写入），同时满足三项既有硬约束：

1. **与 `Vela.exe` 共存且零网络监听**：`Vela.exe` 运行时独占 `native.lock`（`crates/vela-core/src/lib.rs:258`），`vela-mcp` 不能调 `Core::open`，且 [agent-tool-surface/spec.md](../../specs/agent-tool-surface/spec.md) 明确禁止监听 TCP 或复用 `bridge.rs` 的 loopback TCP 通道。
2. **策略与审批红线**：`Core::prompt` 目前本身不做策略检查，而 `Core::request_approval`（`lib.rs:1250`）目前仅面向运行中任务（要求 `active.get_mut(task)` 存在）。外部 `prompt_send` 必须经 `operator_policies`（L3 全局 `Deny` 优先且透传规则名与原因）与 `session_grants` 物理分表裁决，`Ask` 档回到人。
3. **零 UI 改动复用既有审批卡**：`apps/native/src/ui.rs` 的审批卡完全由 `permission.request` 事件与 `task.state == "NEEDS_YOU"` 驱动，点击三选项直接调 `Endpoint::decide`（`ui.rs:1230`），无需改造桌面 UI 组件。

```text
  [External Agent] <-- stdio (rmcp =3.13.0) --> [vela-mcp.exe]
                                                   |       |
               6 个只读工具: SQLite 只读直连 --------+       | (--allow-write)
                                                           | prompt_send (单行 JSON 帧)
                                                           v
                                         Windows Named Pipe: \\.\pipe\vela-mcp-<home-hash>
                                         (tokio::net::windows::named_pipe + windows-sys SDDL)
                                                           |
                                                           v
  [Vela.exe] -- Endpoint (Local / Wsl) --> [Core::prompt_from_mcp]
                                               |
                         +---------------------+---------------------+
                         v                     v                     v
                    L3 Deny 命中          Allow / session_grant    默认 Ask
                  返回规则名+原因            立即 Core::prompt       写 permission.request
                  无状态变更/无写入           返回 dispatched        切 NEEDS_YOU 进审批卡
                                                                   立即返回 pending_approval
```

## Goals / Non-Goals

**Goals:**

- 在保留 A1 全部 6 个只读工具（含桌面端未运行时只读可用）的前提下，通过显式 `--allow-write` 开关提供 `prompt_send`。
- 用本机 Windows Named Pipe（同用户 SID ACL、拒绝远程客户端、首实例独占）将写请求安全转发给运行中的 `Vela.exe`，全程零网络监听。
- 让 `prompt_send` 走既有 `operator_policies` + `session_grants` 物理分表与桌面审批卡，L3 `Deny` 透传规则名与原因且无副作用，`Ask` 档异步返回 `pending_approval` + `reqId`，人工批准后自动派发。
- 复用既有桌面审批卡（零 UI 改动）、零数据库 schema 变更、零新增第三方 IPC 框架。
- 每次 `prompt_send` 调用在 `vela-mcp` 分发层强写 `audit_logs`，审计写入失败阻断返回。

**Non-Goals:**

- 不实现 `approval_decide` / `commit_create`（属轨道 A3，前置为 `Core::decide` 调用方身份）。
- 不实现多 Worktree DAG 编排（属轨道 B）。
- 不改动左下角设置面板 UI，不改动桌面审批卡 UI。
- 不支持 WSL Linux 侧独立运行 `vela-mcp` 经 Unix Domain Socket 连接（仅覆盖 Windows 侧外部 Agent 连接运行中的 `Vela.exe`）。
- 不跨桌面端重启持久化待审批的 prompt 文本，不自动唤醒休眠任务，不将运行中任务的 `prompt_send` 自动转为 `queue` 或 `steer`。

## Decisions

### D1：本机 IPC 采用 `tokio::net::windows::named_pipe` + `windows-sys` SDDL ACL

- **通道形态**：`Vela.exe` 在持有 `Endpoint` 期间启动本机命名管道服务端，管道名按 `VELA_HOME` 规范路径的 SHA-256 前缀派生：`\\.\pipe\vela-mcp-<16-hex>`，避免多配置目录冲突。
- **安全加固**：
  - 服务端使用 `ServerOptions::new().first_pipe_instance(true).reject_remote_clients(true)`，防止管道抢注（pipe squatting）与 SMB 跨机访问。
  - 通过 `windows-sys` 读取当前进程 Token 的用户 SID，构造 SDDL `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;<USER_SID>)`，调用 `ConvertStringSecurityDescriptorToSecurityDescriptorW` 生成 `SECURITY_ATTRIBUTES` 传给 `create_with_security_attributes_raw`（使用后及时 `LocalFree` 释放），仅允许当前登录用户与本机管理员连接。
  - 客户端（`vela-mcp.exe`）连接时设置 `SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION`，防止模拟提权（impersonation）；管道不存在时返回明确错误「请先启动 Vela 桌面端」，不尝试抢占 `native.lock`。
- **帧格式**：UTF-8 单行 JSON（`\n` 分隔，单帧上限 1 MiB，读写超时 8 秒），与 `crates/vela-core/src/acp.rs` 的行协议风格一致，不引入重型 RPC 框架。

替代方案与不采用原因：
- **SQLite 命令队列表轮询**：需新增表/列，违背零 schema 变更目标，且同步返回策略拒绝与错误信息延迟高、状态难收口。
- **复用 `bridge.rs` loopback TCP**：直接违反 [agent-tool-surface/spec.md](../../specs/agent-tool-surface/spec.md) 禁止网络监听的红线。
- **把 `vela-mcp` 改成纯 stdio→IPC 透传代理**：会破坏 A1「桌面端未运行时仍可只读查 SQLite」的既有能力。

### D2：Named Pipe 服务端挂在 `Vela.exe` 的 `Endpoint` 层，同时覆盖本地与 WSL 核心

`Vela.exe` 启动后持有 `Arc<Endpoint>`（`Endpoint::Local(Arc<Core>)` 或 `Endpoint::Wsl(Remote)`）。在 `bridge.rs` 的 `operations!` 宏中新增 `prompt_from_mcp(task, text) -> PromptDispatchResult`，Named Pipe 服务端直接调用 `Endpoint::prompt_from_mcp`：
- 本地模式直接进入本机 `Arc<Core>`；
- WSL 模式沿既有 `bridge.rs` 转发至 `vela-wsl` 内的 `Core` 执行。

这样 Windows 侧外部 Agent 无需关心桌面端当前连接的是本地核心还是 WSL 核心，且无需引入跨平台 `interprocess` 依赖。

### D3：`vela-mcp serve` 默认保持只读，显式 `--allow-write` 才注册 `prompt_send`

- `vela-mcp serve` 无参数时仍只暴露 A1 的 6 个只读工具（`ToolAnnotations::read_only(true)`）；未传 `--allow-write` 时调用 `prompt_send` 返回标准 MCP 未注册工具错误。
- 传入 `--allow-write` 后注册第 7 个工具 `prompt_send`（`ToolAnnotations::read_only(false).destructive(false).idempotent(false)`），参数为 `{ "task": string, "text": string }`（`additionalProperties: false`）。
- 同步更新 `SKILL.md` 生成内容：明确标注默认 6 个只读工具，并说明如需启用 `prompt_send` 需使用 `vela-mcp.exe serve --allow-write`。

替代方案与不采用原因：
- **默认直接注册 `prompt_send`**：会让已按 A1 配置只读工具面的外部 Agent 在升级二进制后静默获得写入入口，违背最小权限原则。

### D4：策略目标 `mcp:prompt_send:<task_id>` 与异步审批状态机

在 `Core` 新增 `prompt_from_mcp(self: &Arc<Self>, task: &str, text: &str) -> Result<PromptDispatchResult>`，顺序执行：

1. **前置校验（不改状态、不写事件）**：
   - `text.trim()` 非空；
   - `personal::check_budget` 通过；
   - `current = self.task(task)?` 存在且未归档；
   - `current.slot.is_some()`（未唤醒直接报错）；
   - `!self.active()?.contains_key(task)`（运行中或已有挂起审批直接报错）。
2. **策略评估（复用既有 `matching_policy` 与 `session_grants`）**：
   - 构造 `target = format!("mcp:prompt_send:{task}")`；
   - 查询 `operator_policies`（`scope='global' AND ?1 LIKE action_pattern`，`Deny > Ask > Allow`）；
   - 仅在 `policy.is_none()` 时查询 `session_grants`（`session_id='session-'||task AND action_pattern=target`）；
   - 默认兜底规则为 `("MCP_PROMPT_APPROVAL", "Ask", "外部工具请求向任务发送指令，需要人工确认。")`（`allowSessionOption = true`）。
3. **三分支执行**：
   - **`Deny`（L3 全局禁令）**：直接返回 `PromptDispatchResult::Denied { rule, reason }`；**不写 `tasks` 状态变更、不写 `message.delta`**，保持任务原空闲态无副作用。
   - **`Allow` 或命中 `session_grants`**：立即调用 `self.prompt_locked(task, text)`，返回 `PromptDispatchResult::Dispatched { turn }`。
   - **`Ask`（默认或显式 `Ask` 规则）**：
     - 生成 `req_id`，写入 `permission.request` 事件（含 `reqId`、`riskLevel: "L2"`、`ruleName`、`target`、`reason`、`allowSessionOption`、`options`），将任务状态切至 `NEEDS_YOU`；
     - 在 `self.active` 中插入**无运行引擎的待审占位项**（`work: None`，记录回退空闲态 `idle_state = if current.state == "WORKING" { "READY_FOR_REVIEW" } else { current.state }` 与 `pending: Some(Pending { ... })`），避免并发二次派发并让现有 `Core::decide` 与 `Core::stop` 直接识别；
     - 启动后台等待线程监听 `oneshot::Receiver<String>`（超时 5 分钟），**立即异步返回** `PromptDispatchResult::PendingApproval { req_id, rule, reason }`。
4. **审批结果收口（避免滞留 `WORKING`）**：
   - `Core::decide` 仍执行既有 L3 `Deny` 重查与 `session_grants` 物理分表写入；
   - 当待审项为 `work.is_none()`（即 pre-prompt 审批）时：
     - 裁决为 `deny`（人工拒绝或 L3 重查覆盖为 `deny`）：直接恢复 `idle_state`（新建初始态为 `WORKING` 的任务落至 `READY_FOR_REVIEW`）并移除 `active` 占位项，**不切 `WORKING`**；
     - 裁决为 `allow_once` / `allow_session`：移交等待线程移除占位项并调用 `self.prompt(task, &text)`（若此时前置条件已失效，则写入系统提示事件并恢复 `idle_state`）；
   - 若 5 分钟超时未审批：等待线程在 `active` 仍持有同一 `req_id` 时移除占位项、写入 `permission.decision(decision="deny", decidedBy="timeout", reason="审批超时")`、恢复 `idle_state` 并通知 `self.changed()`；
   - 若审批期间 `Vela.exe` 重启：内存中占位项自然消亡，重启恢复路径（`lib.rs:281`）自动将悬挂 `permission.request` 结算为超时 `deny`，不重放旧 prompt。

### D5：写入审计口径（强写 `audit_logs`，与只读区分）

`vela-mcp` 分发层对 `prompt_send` 同样在释放结果前强制提交 `audit_logs`（写入失败则拒绝返回工具结果），`policy_decision` 字段按真实结果记录：
- `dispatched` → `allowed`
- `pending_approval` → `pending_approval`
- `denied` → `denied`（并在 `command_or_target` JSON 中记录 `rule` 与 `reason`，不记录敏感完整 prompt 文本，仅记录字符长度或摘要，避免审计表膨胀）
- 前置校验或通道错误 → `error`

只读工具继续记录 `read_only`，不改变 A1 审计语义。

## Risks / Trade-offs

- **`Core::decide` 对空闲任务预审批的状态转换容易遗漏 `WORKING` 残留** → 缓解：在 `Pending` / `Active` 明确区分 `work.is_none()` 的预审批模式，单测强制断言「人工拒绝 / L3 重查拒绝 / 审批超时」三种路径结束后任务状态回到原空闲态而非 `WORKING`。
- **异步批准后到实际调用 `Core::prompt` 之间存在竞态窗口（如任务被人工抢先发消息、休眠或超出预算）** → 缓解：占位项保留在 `active` 中直到等待线程获取 `workspace_lock` 后原子替换为真实 `Active`，彻底关闭抢先派发窗口；若预算或 slot 已失效则写入可见错误事件并恢复空闲态。
- **Windows Named Pipe SDDL 内存释放与并发连接处理** → 缓解：用 RAII guard 封装 `LocalFree` 释放 `SECURITY_ATTRIBUTES.lpSecurityDescriptor`；Named Pipe 服务端按 `tokio::net::windows::named_pipe` 官方模式，在每次 `connect().await` 后立即创建下一个实例并 `tokio::spawn` 处理当前连接，避免慢客户端阻塞后续调用。
- **外部 MCP 客户端超时与轮询体验** → 缓解：命中 `Ask` 立即返回 `pending_approval` + `reqId`，在工具描述与 `SKILL.md` 明确提示外部 Agent 通过 `approvals_list` / `events_query` 观察后续进展。
- **命名管道在 `Vela.exe` 异常崩溃后残留？** → 缓解：Windows Named Pipe 由内核对象管理器托管，所有句柄关闭（进程退出）后自动回收，不存在 Unix Domain Socket 的陈旧 `.sock` 文件清理问题。

## 复用检索

按 `AGENTS.md §3.6` 与 `openspec/config.yaml` 要求，在确定设计前检索了现有依赖树与 GitHub 成熟开源方案。

**检索关键词：**
`rust local ipc named pipe windows current user acl`、`tokio named_pipe security attributes current user SID ACL`、`rust mcp server local ipc bridge daemon stdio named pipe rmcp`。

**候选项目：**

| 项目 | 链接 | 星数 | 许可证 | 最近推送 | Windows x64 | 结论 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `modelcontextprotocol/rust-sdk` (`rmcp`) | https://github.com/modelcontextprotocol/rust-sdk | 4,224 | Apache-2.0 | 2026-12-14 | 支持 | **已复用**（A1 已锁 `=3.13.0`，A2 直接扩展工具定义） |
| `tokio-rs/tokio` (`net::windows::named_pipe`) | https://github.com/tokio-rs/tokio | 33,987 | MIT | 2026-12-13 | 原生支持 | **采用**：已在 `crates/vela-core/Cargo.toml` 依赖中，仅开启 `net` feature，原生提供 `first_pipe_instance`、`reject_remote_clients` 与 `create_with_security_attributes_raw` |
| `microsoft/windows-rs` (`windows-sys`) | https://github.com/microsoft/windows-rs | 13,043 | Apache-2.0 / MIT | 2026-12-14 | 官方绑定 | **采用**：已在工作区 `Cargo.lock` 中，用 SDDL API 生成当前用户 SID ACL |
| `kotauskas/interprocess` | https://github.com/kotauskas/interprocess | 619 | 0BSD | 2026-11-30 | 支持 | 暂不采用：跨平台封装 UDS + Named Pipe，但 A2 已定界不覆盖 WSL Linux 侧独立 `vela-mcp`，且 `tokio` 原生 Named Pipe 零新依赖；若后续扩展 Linux/WSL 侧再引入 |
| `google/tarpc` | https://github.com/google/tarpc | 3,769 | MIT | 2026-08-12 | 支持 | 不采用：重型异步 proc-macro RPC 框架，A2/A3 仅需 1–3 个内部本机命令，引入过重 |
| `paritytech/jsonrpsee` | https://github.com/paritytech/jsonrpsee | 863 | MIT | 2026-11-18 | 支持 | 不采用：面向 HTTP/WebSocket，违背零网络监听红线 |
| `paritytech/parity-tokio-ipc` | https://github.com/paritytech/parity-tokio-ipc | 79 | Apache-2.0 | 2024-02-01 | 支持 | 不采用：已停更近 3 年，能力已被 `tokio` 原生覆盖 |
| `trailofbits/windows-acl` | https://github.com/TrailOfBits/windows-acl | 20 | MIT | 2023-06-09 | 支持 | 不采用：已停更 3 年半，且基于旧版 `winapi` |

**策略与审批层**：不引入外部策略引擎，直接复用 `crates/vela-core` 既有的 `operator_policies` / `session_grants` 分表与 `permission.request` / `permission.decision` 事件流。

## Migration Plan

无数据库 schema 变更，无历史数据迁移。

部署与升级：
1. 重新构建 `Vela.exe` 与 `vela-mcp.exe`（保持发布包零 Node / WebView2 / Chromium 依赖）。
2. 默认 `vela-mcp.exe serve` 行为与 A1 完全一致（仅 6 个只读工具）；需使用 `prompt_send` 的外部客户端显式改为 `vela-mcp.exe serve --allow-write`。
3. 执行 `vela-mcp.exe skill sync` 更新 `~/.vela/skills/vela/SKILL.md`（沿用既有 `sha256` 覆盖保护，不覆盖用户手改文件）。

回滚：外部客户端去掉 `--allow-write` 参数或回退二进制即可，无状态残留。

## Open Questions

- **已决（Q1）**：本机 IPC 采用 `tokio::net::windows::named_pipe` + `windows-sys` SDDL 当前用户 ACL，保留 A1 只读直连，桌面端未运行时写操作报错。
- **已决（Q2）**：`prompt_send` 走 `operator_policies` + `session_grants`，默认 `Ask` 回 GUI 审批卡，L3 `Deny` 优先硬拒。
- **已决（Q3）**：命中 `Ask` 时异步立即返回 `pending_approval` + `reqId` + `ruleName` + `reason`，人工批准后由 `Core` 自动派发。
- **已决（Q4）**：严格复用 `Core::prompt` 前置条件（未唤醒或运行中直接拒绝）。
- **已决（Q5）**：策略 `target` 格式定为 `mcp:prompt_send:<task_id>`。
- **已决（Q6）**：`vela-mcp serve` 默认保持只读，显式 `--allow-write` 才注册 `prompt_send`。
- **已决（Q7）**：挂起审批仅存内存、零 schema 变更，超时与重启自动结算 `deny`。
- **已决（Q8）**：Named Pipe 挂在 `Vela.exe` 的 `Endpoint` 层，同时覆盖桌面本地与 WSL 桥接核心。
- **已决（Q9）**：以内存 `active` 作为「运行中/已有待审」真相源，允许对新建未运行任务（DB 初始为 `WORKING` 且无 `active`）发起首轮 `prompt_send`；若人工拒绝、L3 重查拒绝或超时，原状态为 `WORKING` 时统一落至 `READY_FOR_REVIEW`，不滞留 `WORKING`。
