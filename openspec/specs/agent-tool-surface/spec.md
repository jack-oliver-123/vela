# agent-tool-surface Specification

## Purpose
Vela 对外暴露的本机工具面：默认关闭的 stdio MCP Server、只读工具与只读模式元数据、工具调用审计，以及 prompt_send 的审计先行、幂等去重与管道服务端身份校验。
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


### Requirement: prompt_send 审计先行与幂等去重

启用 `--allow-write` 时，`prompt_send` SHALL 在派发或建立待审之前先写入 `intent` 审计行，执行后收口更新同一行至最终决定；intent 写入失败 MUST NOT 派发。收口失败时 intent 行 MUST 保留，调用方 MUST 被告知结果未知。`prompt_send` SHALL 接受可选 `idempotencyKey`（不传时服务端生成并在结果中返回）；管道服务端 SHALL 对同键同内容去重并回放首次结果，同键不同内容 MUST 拒绝复用。请求写出后客户端超时 MUST 报告结果未知而非失败，并提示以同一幂等键重试确认。

#### Scenario: intent 审计失败不派发

- **WHEN** `prompt_send` 的 intent 审计写入失败
- **THEN** 返回审计错误，指令未派发、未建立待审

#### Scenario: 超时后同键重试不重复派发

- **WHEN** 客户端等待响应超时后以同一 `idempotencyKey` 和相同内容重试
- **THEN** 返回首次结果，不重复派发同一指令

#### Scenario: 幂等键复用到不同内容

- **WHEN** 同一 `idempotencyKey` 被用于不同的任务或指令内容
- **THEN** 拒绝该调用，不派发

### Requirement: prompt_send 管道服务端身份校验

桌面端命名管道名 SHALL 包含每次启动随机生成的成分，并经 VELA_HOME 内仅当前用户可读的文件传递给 `vela-mcp`；MUST NOT 只按 home 路径可预测派生，随机成分缺失或无效时客户端 MUST NOT 回退到可预测管道名。`vela-mcp` 连接后、写出指令前 SHALL 校验管道服务端进程属于当前用户，无法确认或不属于当前用户时 MUST 拒绝发送且不写出指令内容。同一 VELA_HOME 同时只允许一个桌面端管道服务端。

#### Scenario: 预占管道截获被拒绝

- **WHEN** 其他用户的本地进程预占了按 home 路径可预测的管道名
- **THEN** `vela-mcp` 不连接该管道、不发送指令内容

#### Scenario: 服务端身份不符

- **WHEN** 已连接管道的服务端进程不属于当前用户或身份无法确认
- **THEN** `prompt_send` 返回错误，指令未写出、未派发

### Requirement: prompt_send 管道监听自愈与健康状态

桌面端命名管道监听 SHALL 在连接失败或创建下一监听实例失败时记录连续失败次数与最近错误，并以有界退避自动重建监听，MUST NOT 静默退出监听循环；已连接客户端 MUST NOT 因下一实例创建失败被丢弃。监听中断且尚未恢复期间，桌面端 SHALL 经设置页的 MCP 通道错误暴露该健康状态，恢复后自动清除。随机成分文件存在但管道不存在时，`prompt_send` 客户端 MUST 说明桌面端未运行或写入通道监听已失效，MUST NOT 只报告「请先启动桌面端」。

#### Scenario: 监听失败后自动重建

- **WHEN** 管道连接失败或创建下一监听实例失败
- **THEN** 服务端记录失败并退避重建监听，不退出；恢复后健康状态清除，后续 `prompt_send` 可正常连接

#### Scenario: 监听中断期间状态可见

- **WHEN** 监听连续失败尚未恢复
- **THEN** 桌面端设置页显示 MCP 写入通道监听中断与最近错误，而不是无任何提示

#### Scenario: 管道不存在时报错不误导

- **WHEN** 随机成分文件存在但命名管道不存在
- **THEN** `prompt_send` 报告桌面端未运行或写入通道监听已失效，并提示查看设置页通道状态
