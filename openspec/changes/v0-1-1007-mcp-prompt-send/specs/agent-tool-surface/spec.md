## MODIFIED Requirements

### Requirement: 只读工具面

`vela-mcp` 在默认模式（未传 `--allow-write`）下 SHALL 仅暴露 6 个只读工具：`tasks_list`、`task_get`、`events_query`、`diff_get`、`verify_evidence`、`approvals_list`；仅在显式传入 `--allow-write` 时 SHALL 额外注册 `prompt_send`。所有只读返回值 MUST 来自归一化事件（`events.seq`）与真实 Git Worktree，MUST NOT 暴露 ACP 原始报文。未注册工具 MUST 返回标准 MCP 错误。

#### Scenario: 完整只读闭环

- **WHEN** 外部 Agent 依次调用 `tasks_list`、`events_query`、`diff_get`、`verify_evidence`
- **THEN** 全程只读取归一化事件与 Git 数据，无写入副作用

#### Scenario: 默认只读模式下写入工具不存在

- **WHEN** `vela-mcp serve` 未传入 `--allow-write` 且外部 Agent 调用 `prompt_send`
- **THEN** 返回未注册工具错误，不产生任何副作用

#### Scenario: 显式开启写入模式后注册 prompt_send

- **WHEN** `vela-mcp serve --allow-write` 运行并收到 `tools/list`
- **THEN** 返回包含 6 个只读工具与 `prompt_send` 的 7 个工具，且不注册 `approval_decide` 或 `commit_create`

#### Scenario: 事件分页

- **WHEN** 调用 `events_query` 并传入 `cursor`
- **THEN** 返回 `seq > cursor` 的事件，条数不超过 500，并返回 `nextCursor`

#### Scenario: 待审项来自事件

- **WHEN** 调用 `approvals_list`
- **THEN** 只返回「有 `permission.request` 且无对应 `permission.decision`」的待审项

### Requirement: 工具调用审计

`vela-mcp` SHALL 对每次 `tools/call` 写 `audit_logs`，记录调用方、工具名、目标与真实裁决结果（只读工具记录 `read_only`，`prompt_send` 按结果记录 `allowed`、`pending_approval`、`denied` 或 `error`）；审计写入失败 MUST 导致本次工具调用失败，MUST NOT 静默返回数据。

#### Scenario: 审计写入失败

- **WHEN** 写 `audit_logs` 失败
- **THEN** 工具调用返回错误，不返回查询或派发结果

#### Scenario: 无任务工具调用的审计

- **WHEN** 调用 `tasks_list` 等无任务参数工具
- **THEN** `audit_logs.task_id` 与 `session_id` 写占位值 `mcp-server`

#### Scenario: prompt_send 拒绝调用的审计留痕

- **WHEN** `prompt_send` 被 L3 全局禁令拒绝
- **THEN** `audit_logs` 记录 `policy_decision = 'denied'` 以及命中规则名与原因，且不落盘完整敏感 prompt 文本

## ADDED Requirements

### Requirement: 本机命名管道写入通道

`prompt_send` MUST 经由本机 Windows Named Pipe 转发至运行中 `Vela.exe` 的 `Endpoint` 层（同时覆盖桌面本地核心与 WSL 桥接核心）；管道服务端 MUST 启用首实例独占、拒绝远程客户端与限制为当前用户 SID 的 SDDL ACL，MUST NOT 监听任何 TCP 端口，且 `vela-mcp` MUST NOT 尝试抢占 `native.lock`。

#### Scenario: 桌面端未运行时拒绝写入但保留只读

- **WHEN** `Vela.exe` 未运行且外部 Agent 调用 `prompt_send`
- **THEN** `vela-mcp` 返回「请先启动 Vela 桌面端」错误且不创建 `Core` 实例，同时 6 个只读工具仍可正常查询

#### Scenario: 零网络监听与本机隔离

- **WHEN** `Vela.exe` 启动 Named Pipe 服务端并接收 `vela-mcp` 的 `prompt_send` 请求
- **THEN** 不创建任何 TCP 监听套接字，远程客户端与非当前用户连接被拒绝

### Requirement: 受策略与审批约束的 prompt_send 派发

在 `--allow-write` 模式下，`prompt_send` SHALL 先校验 `Core::prompt` 前置条件（消息非空、预算未超、任务已唤醒且当前未运行），再以 `mcp:prompt_send:<task_id>` 为目标走 `operator_policies` 与 `session_grants` 物理分表裁决：命中 L3 全局 `Deny` 时 MUST 立即硬拒并透传命中规则名与原因且不修改任务状态或写入消息；命中 `Allow` 或当前任务会话 `session_grants` 时 MUST 立即派发；默认档位为 `Ask`，MUST 写入 `permission.request`、将任务切至 `NEEDS_YOU` 并异步立即返回 `pending_approval`、`reqId`、`ruleName` 与 `reason`。挂起的待审批请求 MUST 仅存内存（零 schema 变更），在人工拒绝、L3 重查拒绝、超时或重启时 MUST 结算为 `deny` 且不得滞留在 `WORKING`。

#### Scenario: L3 全局禁令硬拒绝且无副作用

- **WHEN** `operator_policies` 存在匹配 `mcp:prompt_send:<task_id>` 的 L3 `Deny` 规则且外部 Agent 调用 `prompt_send`
- **THEN** 返回 `denied` 状态、命中规则名与原因，任务状态保持不变且不写入 `message.delta`

#### Scenario: 默认 Ask 异步返回待审批

- **WHEN** 无显式策略或会话放行时外部 Agent 对已唤醒空闲任务调用 `prompt_send`
- **THEN** 任务写入 `permission.request` 并切至 `NEEDS_YOU`，`prompt_send` 立即返回 `pending_approval`、`reqId`、`ruleName` 与 `reason`

#### Scenario: 人工批准后自动派发且会话放行不改全局策略

- **WHEN** 用户在桌面审批卡上对 `prompt_send` 待审项选择「会话允许」
- **THEN** `Core` 自动完成本次派发并写入 `session_grants`，`operator_policies` 内容保持不变，同会话后续 `prompt_send` 直接派发

#### Scenario: 人工拒绝或审批超时恢复非 WORKING 空闲态

- **WHEN** 用户在桌面审批卡上拒绝 `prompt_send` 或审批等待超时
- **THEN** 不派发消息，任务状态恢复为审批前的非 `WORKING` 空闲态（若审批前为新建未运行的 `WORKING` 初始态，则统一落至 `READY_FOR_REVIEW`），不停留在 `WORKING`

#### Scenario: 未唤醒或运行中任务拒绝派发

- **WHEN** 目标任务未唤醒（无 slot）或内存中已有活跃执行/待审项（`active` 存在）时外部 Agent 调用 `prompt_send`
- **THEN** 返回明确错误，不自动唤醒任务、不写入 `permission.request`，也不自动转为 `queue` 或 `steer`

#### Scenario: 新建未运行任务允许首轮派发

- **WHEN** 目标任务刚创建（已分配 slot、DB 初始态为 `WORKING` 且内存无 `active` 项）时外部 Agent 调用 `prompt_send`
- **THEN** 允许进入正常策略与审批流程，不因初始态为 `WORKING` 而误拒
