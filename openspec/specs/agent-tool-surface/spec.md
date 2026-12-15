# agent-tool-surface Specification

## Purpose
TBD - created by archiving change v0-1-1007-agent-tooling. Update Purpose after archive.
## Requirements
### Requirement: 默认关闭的本机 stdio MCP Server

Vela SHALL 提供 `vela-mcp` stdio MCP Server 二进制，默认关闭且仅由外部 Agent 显式配置启用；MUST NOT 监听 TCP、MUST NOT 提供远程 Relay、MUST NOT 复用 `bridge.rs` 的 HMAC loopback 通道。

#### Scenario: 无网络监听

- **WHEN** `vela-mcp` 以 stdio 模式运行
- **THEN** 进程不创建任何监听套接字，所有通信只经 stdin/stdout

#### Scenario: GUI 同时运行

- **WHEN** `Vela.exe` 正在持有 `native.lock`
- **THEN** `vela-mcp` 仍可运行，因为它不调用 `Core::open`，而使用 SQLite 只读连接

### Requirement: 只读工具面

`vela-mcp` SHALL 仅暴露 6 个只读工具：`tasks_list`、`task_get`、`events_query`、`diff_get`、`verify_evidence`、`approvals_list`；返回值 MUST 来自归一化事件（`events.seq`）与真实 Git Worktree，MUST NOT 暴露 ACP 原始报文。未注册工具 MUST 返回标准 MCP 错误。

#### Scenario: 完整只读闭环

- **WHEN** 外部 Agent 依次调用 `tasks_list`、`events_query`、`diff_get`、`verify_evidence`
- **THEN** 全程只读取归一化事件与 Git 数据，无写入副作用

#### Scenario: 写入工具不存在

- **WHEN** 外部 Agent 调用 `prompt_send`
- **THEN** 返回未注册工具错误，不产生任何副作用

#### Scenario: 事件分页

- **WHEN** 调用 `events_query` 并传入 `cursor`
- **THEN** 返回 `seq > cursor` 的事件，条数不超过 500，并返回 `nextCursor`

#### Scenario: 待审项来自事件

- **WHEN** 调用 `approvals_list`
- **THEN** 只返回「有 `permission.request` 且无对应 `permission.decision`」的待审项

### Requirement: 工具调用审计

`vela-mcp` SHALL 对每次 `tools/call` 写 `audit_logs`，记录调用方、工具名、目标与结果；审计写入失败 MUST 导致本次工具调用失败，MUST NOT 静默返回数据。

#### Scenario: 审计写入失败

- **WHEN** 写 `audit_logs` 失败
- **THEN** 工具调用返回错误，不返回查询结果

#### Scenario: 无任务工具调用的审计

- **WHEN** 调用 `tasks_list` 等无任务参数工具
- **THEN** `audit_logs.task_id` 与 `session_id` 写占位值 `mcp-server`

### Requirement: 只读模式元数据

只读工具返回的 `Task.accepting_prompts` 与 `Task.terminal_open` MUST 为 `null`，工具描述 MUST 说明该字段在只读模式不可用。

#### Scenario: 不伪装状态

- **WHEN** 外部 Agent 调用 `tasks_list`
- **THEN** 返回任务中的 `accepting_prompts` 与 `terminal_open` 为 `null`，不是 `false`

