# builtin-kernel-tools Specification

## Purpose
TBD - created by archiving change v0-1-1007-builtin-kernel-tools. Update Purpose after archive.
## Requirements
### Requirement: 内置内核的 Vela 自身查询工具

内置自研内核（`vela-builtin`）SHALL 提供 `vela_tasks`、`vela_task`、`vela_events`、`vela_diff`、`vela_approvals` 五个只读工具，返回值 MUST 来自归一化事件（`events.seq`）与真实 Git Worktree，MUST NOT 暴露 ACP 原始报文。

#### Scenario: 查询任务列表

- **WHEN** 模型调用 `vela_tasks`
- **THEN** 返回全部受管任务摘要，默认不含绝对路径；传 `includePaths: true` 时才包含路径

#### Scenario: 分页查询事件

- **WHEN** 模型调用 `vela_events` 并传入 `cursor`
- **THEN** 返回 `seq > cursor` 的事件，条数不超过 `limit`（默认 200、上限 500），并返回 `nextCursor`

#### Scenario: Diff 超限截断

- **WHEN** `vela_diff` 的输出超过 256 KiB
- **THEN** 返回前 256 KiB 并标记 `truncated: true`，不静默截断

#### Scenario: 待审审批来自事件推导

- **WHEN** 模型调用 `vela_approvals`
- **THEN** 只返回「有 `permission.request` 且无对应 `permission.decision`」的待审项，不返回已决或超时项

### Requirement: 内置内核的建任务工具

内置自研内核 SHALL 提供 `vela_create` 工具，直调 `Core::create_with_engine`，MUST NOT 限制单 turn 建任务数量，MUST NOT 自动派发指令。

#### Scenario: 引擎未探针时失败

- **WHEN** 模型调用 `vela_create` 且目标引擎状态不是 `verified`
- **THEN** 工具返回包含引擎状态与原因的明确错误，不创建 Worktree

#### Scenario: 连续创建不受数量限制

- **WHEN** 模型在同一 turn 内多次调用 `vela_create`
- **THEN** 每次调用独立执行，不因数量被拒绝；槽位或端口耗尽时返回 `allocate` 的明确错误，不静默失败

### Requirement: 不开放的高危动作

内置内核 MUST NOT 提供修改安全边界的工具，包括 `trust`、`set_policy`、`add_engine`、`add_mcp`、`register`，也 MUST NOT 提供终端交互工具与 `archive` / `sleep` / `wake`。

#### Scenario: 高危工具不存在

- **WHEN** 模型尝试调用 `vela_trust` 或 `vela_set_policy`
- **THEN** 返回未知工具错误，不执行任何副作用

### Requirement: 工具调用事件留痕

每次内置工具调用 SHALL 写 `tool.call` 与 `tool.result` 归一化事件，MUST NOT 新增事件类型。

#### Scenario: 工具调用可追溯

- **WHEN** 模型调用任一 `vela_*` 工具
- **THEN** 事件流中出现对应的 `tool.call` 与 `tool.result`，后者含状态与耗时

