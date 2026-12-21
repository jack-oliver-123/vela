# acp-agent-integration Specification

## Purpose
外部 ACP Agent 的接入边界：会话生命周期、审批回调、配置入口与编码约定。该能力同时定义自研内核与外部适配器共用同一审批与事件通道的前提条件。
## Requirements
### Requirement: ACP v1 会话生命周期

系统 SHALL 通过 ACP v1 完成 `initialize`、`session/new`、`session/prompt`，并把流式转录与工具事件归一化为内部事件。

#### Scenario: 真实 Agent 完成一次提示词

- **WHEN** 已配置真实外部 ACP Agent 时发送一条提示词
- **THEN** 收到流式转录与工具事件，并在界面上按序呈现

#### Scenario: 取消进行中的会话

- **WHEN** 用户取消正在运行的提示词
- **THEN** Agent 会话被取消，任务回到可继续状态，不遗留悬挂请求

### Requirement: 排队追问送达确认

排队追问 SHALL 区分排队、本地交接与实际传输三种状态：进入本地交接通道 MUST NOT 被记录为已发送用户消息；只有提示词实际写入适配器（ACP 为 `session/prompt` 写出）后才可记为已发送。适配器在传输前启动或初始化失败、用户停止或进程重启导致传输是否发生无法确定时，系统 SHALL 标记为无法确认送达且 MUST NOT 自动重发；尚未交接的排队追问则标记为未发送。

#### Scenario: 适配器初始化失败时追问不假报送达

- **WHEN** 追问已交接给本地通道，但适配器随后启动或初始化失败
- **THEN** 对话中不出现该追问的已发送用户消息，界面显示无法确认送达且不自动重发，其余排队追问显示未发送

#### Scenario: 成功传输后追问记为已发送

- **WHEN** 排队追问的 `session/prompt` 成功写入适配器
- **THEN** 该追问作为已发送用户消息出现且只出现一次，排队/交接中状态随之消失

### Requirement: 审批回调透传到 Agent

系统 SHALL 把 Policy Evaluator 的裁决结果作为 ACP 审批响应回传给 Agent，允许时继续执行、拒绝时停止该次调用。

#### Scenario: 允许一次写入

- **WHEN** Agent 请求写入且裁决为待审批，用户选择允许
- **THEN** 该次写入执行，Diff 中可见改动

#### Scenario: 拒绝写入

- **WHEN** Agent 请求写入且用户选择拒绝
- **THEN** 目标文件保持原样，Agent 收到拒绝结果

### Requirement: 外部 Agent 通过环境变量配置

系统 SHALL 通过 `VELA_AGENT_COMMAND`、`VELA_AGENT_ARGS`、`VELA_AGENT_ENV` 配置外部 ACP Agent；未配置时使用 Mock，且 Mock 不得作为真实 ACP 验收依据。

#### Scenario: 未配置时回退 Mock

- **WHEN** 三个环境变量均未设置时启动
- **THEN** 使用内置 Mock Agent，并在界面上标明当前为 Mock

### Requirement: 全链路 UTF-8

提示词、转录、工具输出与命令输出 SHALL 全程使用 UTF-8，不得依赖系统默认编码。

#### Scenario: 中文路径与中文输出

- **WHEN** 在中文路径仓库中让 Agent 输出中文并执行命令
- **THEN** 转录与命令输出中的中文无乱码

### Requirement: 会话恢复重传完整上下文

调用 `session/load` 或 `session/resume` 时，系统 SHALL 与 `session/new` 一样显式重传 `systemPrompt`、`mcpServers` 与 `additionalDirectories`。

#### Scenario: 恢复后仍遵守仓库规范

- **WHEN** 外部 Agent 会话按 `session/load` 恢复
- **THEN** Agent 仍能看到仓库 `AGENTS.md` 约束与附加目录中的文件

#### Scenario: ACP v2 resume

- **WHEN** 适配器协商为 ACP v2 并调用 `session/resume`
- **THEN** 上下文按同一规则重传，不依赖适配器自行保留

### Requirement: 写入审批覆盖自检

系统 SHALL 在创建任务前确认外部适配器能把写入请求交给 Vela 审批；无法确认时 MUST 拒绝启动并显示原因，不得静默降级到 Mock。

#### Scenario: 未通过自检的适配器被拒绝

- **WHEN** 某外部适配器未通过写入审批覆盖自检
- **THEN** 任务创建被拒绝，界面显示适配器名与原因，任务数不变

### Requirement: 引擎切换与恢复边界

同一任务 SHALL 可在自研内核与外部 ACP 引擎之间切换；原生会话恢复与历史回退 MUST 分开记录，回退时不得重复拼入当前请求。

#### Scenario: 恢复失败显式报错

- **WHEN** 外部引擎原生会话无法恢复
- **THEN** 界面明确报错并只恢复可见对话，不宣称已恢复引擎内部状态


### Requirement: ACP 输入与事件载荷上限

ACP 适配器的 stdout SHALL 按行设字节上限（4 MiB），超限或非 UTF-8 输出 MUST 断开连接并显式报错，不得无界缓冲；读取线程与消费方之间的消息队列 MUST 有界，适配器灌入速度超过消费速度（如等待审批期间）时形成管道背压而非内存增长。适配器提供的 `rawInput`/`rawOutput` 落入 `tool.call`/`tool.result` 事件前 MUST 按序列化长度截断（1000 字符，与内核预览口径一致）并以 `argsPreviewTruncated`/`previewTruncated` 标记，恰好达到上限不算截断。

#### Scenario: 适配器输出超大行

- **WHEN** ACP 适配器持续输出超过 4 MiB 的单行而不换行
- **THEN** 客户端断开并报告输出超限，当前轮次以该错误中断，内存占用保持有界

#### Scenario: 工具原始载荷超大

- **WHEN** 适配器上报的 `rawInput` 或 `rawOutput` 序列化后超过 1000 字符
- **THEN** 事件中只保存截断后的预览并标记截断，事件库不保存完整载荷
