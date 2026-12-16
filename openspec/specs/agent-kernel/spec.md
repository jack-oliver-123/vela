# agent-kernel Specification

## Purpose
TBD - created by archiving change v0-1-1004-native-multitask. Update Purpose after archive.
## Requirements
### Requirement: 稳定上下文前缀

自研内核 SHALL 以 `System Prompt -> 固定排序工具 Schema -> 仓库 AGENTS.md` 组成 Append-Only 稳定前缀，动态时间与任务状态 MUST 仅在发给模型的请求体中通过 `append_dynamic` 追加在最新 `user` 消息尾部，不得写入稳定前缀或污染持久化用户原文。所有工具及其嵌套枚举列表（含 `mcp_call` 的服务器列表）MUST 采用确定性排序。

#### Scenario: 多轮对话不污染前缀

- **WHEN** 同一仓库与同一工具集下连续多轮构造 `context_prefix`
- **THEN** 两次构造得到的系统提示与工具 Schema 字节逐字节完全相同，动态上下文只出现在发给模型的最新 `user` 消息尾部

#### Scenario: 动态上下文不污染落库用户消息

- **WHEN** `Turn::run` 向模型发送带有动态时间与任务态的请求
- **THEN** 请求体中的最新 `user` 消息尾部包含动态上下文，而 SQLite `events` 表记录的用户 `message.delta` 保持用户原始发言不变

### Requirement: 受控本地工具

内核 SHALL 提供受控 `read_file`、`glob` 与 `grep`，越界路径 MUST 被拒绝，工具调用产生归一化事件。内核 SHALL 同时提供操作 Vela 自身的 `vela_*` 工具集，两类工具 MUST 在同一 `tools()` 注册表内声明、在同一分发点执行。

#### Scenario: 越界读取被拒

- **WHEN** 工具请求读取工作树之外的路径
- **THEN** 请求被拒绝并给出可见原因

#### Scenario: 两类工具共存于同一注册表

- **WHEN** 模型请求工具清单
- **THEN** 同时返回 4 个文件工具与 6 个 `vela_*` 工具，每个都有 name、description 与 inputSchema

### Requirement: 主动上下文压缩与两级交接摘要

自研内核 SHALL 在 `TurnBudget` 达到上下文水位线时主动触发 `/compact`：配置了模型窗口时 MUST 以 usable window（总窗口减去输出预留与安全余量）的 `80%` 作为触发阈值，未配置模型窗口时 MUST 以 `768 KiB` 请求体字节作为兜底触发阈值，且单个 turn MUST 最多自动压缩一次。主动压缩优先尝试生成结构化交接摘要并落盘至 `kernel.compacted` 事件，压缩后的后续对话 MUST 将该摘要作为压缩点之后的首条固定交接消息注入（不得写入 `context_prefix`）；当摘要生成失败或超预算时，内核 MUST 优雅降级为纯游标截断而不中断任务。

#### Scenario: 达到水位线自动触发压缩并保留先前决策

- **WHEN** 长任务上下文达到主动压缩水位线且模型成功返回交接摘要
- **THEN** 内核写入带 `summary` 与 `mode: "summary"` 的 `kernel.compacted` 事件，后续 turn 从该游标之后接续并将摘要作为首条固定交接消息注入，同时 `context_prefix` 逐字节不变

#### Scenario: 摘要失败优雅降级为纯游标截断

- **WHEN** 主动压缩触发后摘要调用失败、超时或触发预算上限
- **THEN** 内核写入 `mode: "truncate"` 的 `kernel.compacted` 事件，任务继续依托每轮重读的 `AGENTS.md` 与游标截断历史推进，不因摘要失败而中止

### Requirement: 语义化内核中断与重启恢复

自研内核在用户停止、取消、模型异常中断或进程崩溃重启恢复时，SHALL 写入 `kernel.interrupt` 归一化事件（包含 `turnId`、`kind` 与可读 `reason`），并 MUST 将任务切换回可接收新指令的状态，同时遵守 `follow_up` 队列 FIFO 与 `dispatching` 交接未确认禁止重发语义。

#### Scenario: 内核异常中断写入语义事件并恢复可接收态

- **WHEN** 自研内核在运行 turn 期间发生模型错误或被用户停止
- **THEN** 系统落库包含具体 `kind` 与 `reason` 的 `kernel.interrupt` 事件，未确认交接的 `follow_up` 不会重发，任务状态退出 `WORKING` 并回到可接收状态

#### Scenario: 崩溃重启后重新打开任务显示明确中断原因

- **WHEN** 任务在 `WORKING` 状态异常终止并在重启后执行 `Core::open_with_probe`
- **THEN** 恢复流程写入 `kind: "crash_reopen"` 的 `kernel.interrupt` 事件并将任务落到 `READY_FOR_REVIEW`，不残留停滞在 `WORKING`

### Requirement: 长任务 Token 曲线与缓存命中观测

自研内核 SHALL 在解析模型用量时同时兼容 `cached_input_tokens` 与 `cache_read_input_tokens`（且 MUST 校验 `cached <= input` 防止双算），并将每轮用量写入 `kernel.usage` 事件；`Core` MUST 提供按 `task_id` 查询连续 turn token 曲线与 `cached_input` 占比的只读接口，并在 `/status` 内置命令中输出当前任务的缓存命中摘要。

#### Scenario: 兼容双字段并防双算

- **WHEN** 模型返回包含 `cache_read_input_tokens` 或 `cached_input_tokens` 的 `usage`
- **THEN** 内核将其统一计入 `cached` 且校验不超过 `input`，拒绝将缓存 token 重复叠加到总输入中

#### Scenario: 查询连续多轮缓存命中曲线

- **WHEN** 连续多轮对话完成后查询该任务的 usage 曲线或执行 `/status`
- **THEN** 返回按 `events.seq` 排序的逐轮 `input`、`cached`、`output` 与缓存命中率，用于验证 KV-Cache 未被打穿

