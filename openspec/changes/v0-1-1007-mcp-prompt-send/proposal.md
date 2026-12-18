## Why

`v0.1.1007` 轨道 A1（`v0-1-1007-agent-tooling`，已归档）交付了本机只读 stdio MCP Server（`vela-mcp.exe`），使外部 AI 能读取任务、事件、Diff、验收证据与待审项，但尚无法向已唤醒的 Vela 任务派发新指令。轨道 A2 在保留 A1 只读直连与零网络监听前提下，补齐受既有审批策略约束的 `prompt_send` 派发能力。

本 change 仅覆盖 `docs/roadmap/v0.1.1007.md` 中的**轨道 A2（派发工具 `prompt_send`）**。轨道 A3（`approval_decide` / `commit_create`）与轨道 B（多 Worktree DAG 编排）不在本 change 范围内。

## What Changes

- **显式开启的写工具 `prompt_send`**：`vela-mcp serve` 默认仍只暴露 A1 的 6 个只读工具；仅在显式传入 `--allow-write` 时注册 `prompt_send`。未开启时调用 `prompt_send` 仍返回未注册工具错误，不静默扩大已配置客户端的权限面。
- **本机 Windows Named Pipe 写入通道**：保留 A1 的 SQLite 只读直连（桌面端未运行时仍可只读）；`prompt_send` 经本机 Windows Named Pipe（`tokio::net::windows::named_pipe` + `windows-sys` 当前用户 SID ACL，拒绝远程客户端、首实例独占）转发至运行中的 `Vela.exe` `Endpoint` 层，同时覆盖桌面本地核心与 WSL 桥接核心；桌面端未运行时返回明确错误，不尝试抢占 `native.lock`，也不监听 TCP。
- **走既有策略矩阵与审批队列**：`prompt_send` 以 `mcp:prompt_send:<task_id>` 为目标走 `operator_policies` + `session_grants` 物理分表：
  - 命中 L3 全局 `Deny` 时立即硬拒，返回命中规则名与原因，任务状态不变、无消息写入。
  - 命中 `Allow` 或当前任务会话的 `session_grants` 时直接派发。
  - 默认档位为 `Ask`：写入 `permission.request`、切至 `NEEDS_YOU` 进入既有桌面审批卡（无需改动桌面 UI），并**异步立即返回** `pending_approval`、`reqId`、`ruleName` 与 `reason`；人工批准后由 `Core` 自动派发，拒绝或超时则恢复为非 `WORKING` 空闲态（新建初始态为 `WORKING` 的未运行任务落至 `READY_FOR_REVIEW`），不滞留 `WORKING`。
- **严格复用 `Core::prompt` 前置条件**：目标任务未唤醒（无 slot）或正在运行/已有待审项（内存 `active` 存在）时直接返回明确错误，不自动唤醒、不自动降级为 `queue` 或 `steer`；新建但尚未运行的任务（DB 初始为 `WORKING` 且内存无 `active`）允许由 `prompt_send` 发起首轮派发。
- **内存挂起、零 schema 变更**：挂起审批的待发 prompt 仅存内存；超时或桌面端重启按既有机制自动结算为 `deny`，不跨重启重放旧指令，不新增数据库表或列。
- **写入审计与 Skill 同步**：`vela-mcp` 分发层对每次 `prompt_send` 强写 `audit_logs`（按真实裁决记录状态，审计写入失败则拒绝返回结果）；同步更新 `~/.vela/skills/vela/SKILL.md` 说明默认只读与 `--allow-write` 启用 `prompt_send` 的用法。

## Capabilities

### New Capabilities

无。本 change 扩展既有对外工具面与内置 Skill 分发能力，不引入新独立能力域。

### Modified Capabilities

- `agent-tool-surface`: 新增 `--allow-write` 显式开关下的 `prompt_send` 写入工具、本机 Windows Named Pipe 转发通道（零网络监听）、`mcp:prompt_send:<task_id>` 策略与异步审批返回语义，以及写入调用的审计口径。
- `skill-distribution`: 内置 `SKILL.md` 同步反映只读默认与 `--allow-write` 开启 `prompt_send` 的调用说明。

## Impact

- `crates/vela-core/Cargo.toml`: 为已有 `tokio` 依赖启用 `net` feature，并按需引入 Windows ACL 所需的 `windows-sys` 绑定（零新增第三方 IPC 框架）。
- `crates/vela-core/src/bin/vela-mcp.rs` 与 `crates/vela-core/src/mcp_server.rs`: 增加 `--allow-write` 参数、`prompt_send` 工具定义与分发、Named Pipe 客户端、审计状态与 `SKILL.md` 生成内容。
- `crates/vela-core/src/lib.rs` 与 `crates/vela-core/src/bridge.rs`: 新增受策略约束的 MCP 派发入口、空闲任务待审挂起与批准/拒绝/超时状态收口，以及 `Endpoint` 转发支持。
- `apps/desktop/src/main.rs`: 启动/关闭 `Endpoint` 绑定的本机 Named Pipe 服务端（桌面审批卡本身复用既有 `permission.request` + `Core::decide`，零 UI 组件改动）。

## 未覆盖 / 未核验

**本 change 明确不做的事：**

- 不包含 `approval_decide` 与 `commit_create`（属 `v0.1.1007` 轨道 A3，需先补 `Core::decide` 调用方身份，防止外部 Agent 自审批）。
- 不包含多 Worktree DAG 编排（属 `v0.1.1007` 轨道 B，前置为 `v0.1.1004` 3–5 并发实机验收）。
- 不包含左下角设置面板 UI 改造（独立 UI change）。
- 不支持 WSL Linux 侧独立运行 `vela-mcp` 经 Unix Domain Socket 连接（本次仅覆盖 Windows 侧外部 Agent 连接运行中的 `Vela.exe`，桌面端本身连本地核心或 WSL 桥接核心均可工作）。
- 不支持跨重启持久化待审批的 `prompt_send` 文本，不自动唤醒休眠任务，不自动将运行中任务的 `prompt_send` 转为 `queue` 或 `steer`。

**当前未核验项（规划阶段，尚未实现）：**

- 自动化测试（L3 `Deny` 透传、默认 `Ask` 异步返回与人工批准/拒绝/超时、会话临时放行不改全局策略、未唤醒/运行中拒绝、Named Pipe ACL 限制、审计写入失败阻断）尚未编写与运行。
- 本机实测（真实外部 MCP 客户端 + 运行中 `Vela.exe` 完成 `prompt_send` → 桌面审批卡批准/拒绝 → `events_query` 闭环）尚未执行。
