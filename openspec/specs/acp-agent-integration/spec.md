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

### Requirement: 不支持的 ACP 权限类型自动拒绝并继续

ACP 适配器请求 Vela 无法审批的权限（`execute`/`search`/`delete`/`move`/`fetch`/`think` 等非 `edit`/`read` 类型、未声明类型、批量目标、缺少单一明确文件目标、路径越界或不安全）时，系统 SHALL 回复拒绝 outcome（适配器未提供 `reject_once` 选项时回复 `cancelled`）并继续该轮，MUST NOT 因该请求中断整轮或让适配器悬等审批响应；自动拒绝 SHALL 以系统消息告知用户且同一原因不重复刷屏。仅会话不匹配、审批编号不可用等无法有意义回复的协议错误才可终止该轮。写入审批探针遇到不支持类型时同样回复拒绝并继续等待写入审批。

#### Scenario: 执行命令类权限被拒后继续

- **WHEN** Agent 先请求 `execute` 权限、随后请求写入审批
- **THEN** `execute` 请求收到拒绝且不进入待审列表，用户看到自动拒绝提示，写入审批照常到达，该轮不中断

#### Scenario: 无拒绝选项时回复 cancelled

- **WHEN** 不支持类型的权限请求未提供 `reject_once` 选项
- **THEN** 系统回复 `cancelled` outcome 并继续该轮，不虚构选项编号

### Requirement: ACP 审批等待不计入提示词期限且可取消

ACP 提示词的运行期限 SHALL 只计适配器运行时间：等待人工审批期间期限 MUST 暂停（按等待时长顺延），迟批但未超审批上限时 MUST NOT 因期限耗尽杀掉适配器。单次审批等待 SHALL 以 300 秒为上限，超时 MUST 按拒绝裁决并只记录一次决定、移除待审项，迟到答复 MUST NOT 复活该审批。等待审批或适配器消息期间用户停止/取消时，等待 MUST 被唤醒并结束该轮，MUST NOT 泄漏线程或占用任务槽位，也 MUST NOT 向已取消的适配器回传审批结果。

#### Scenario: 迟批后继续执行

- **WHEN** Agent 请求审批后用户隔了较长时间才允许，且未超过审批上限
- **THEN** 审批结果回传 Agent 后该轮继续，剩余运行期限不因审批等待被扣减

#### Scenario: 放弃审批超时拒绝

- **WHEN** ACP 审批等待达到 300 秒仍未处理
- **THEN** 系统按拒绝裁决、记录超时决定并回传拒绝，任务不悬挂，迟到答复无效

#### Scenario: 审批等待中取消

- **WHEN** 用户在审批未决时停止或取消任务
- **THEN** 审批等待立即结束、适配器被取消、任务槽位释放，不回传审批结果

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

### Requirement: ACP 工具调用编号归一化

`tool.call` / `tool.result` 事件的 `callId` SHALL 由核心归一化后发布：适配器给出的 `toolCallId` 只作核心内部关联键，核心 MUST 为每个调用生成唯一内部编号，不得把适配器编号（无论可用、缺失、为空、非字符串还是复用）原样写入事件——跨轮复用同一适配器编号时，上一轮未收到终态更新而遗留的运行中行不得被下一轮的结果结算。终态更新按到达顺序（FIFO）与同键在途调用对应，其 `callId` MUST 与对应 `tool.call` 的内部编号一致；无对应在途调用的终态更新 MUST 使用不匹配任何在途行的新编号。非终态更新先于调用到达时，只有近期（30 秒内）且带可用编号的首次出现才可作为该调用的计时起点，陈旧或无编号的出现 MUST NOT 被后续调用继承为起点。前端结算工具行时 MUST NOT 以空 `callId` 匹配，且只能结算仍在运行的行（同编号多行时按到达顺序）。

#### Scenario: 适配器不给 toolCallId

- **WHEN** ACP 适配器连续发出两个无 `toolCallId` 的工具调用及其终态更新
- **THEN** 两个 `tool.call` 事件各有唯一非空 `callId`，两个 `tool.result` 分别对应先开的行，不串扰

#### Scenario: 适配器并发复用 toolCallId

- **WHEN** 前一工具调用未结束时适配器又以同一 `toolCallId` 发出第二个调用
- **THEN** 两个 `tool.call` 各使用核心生成的唯一编号，终态更新按到达顺序分别结算两行

#### Scenario: 跨轮复用 toolCallId 且上一轮遗留运行中行

- **WHEN** 上一轮工具调用未收到终态更新、下一轮适配器以同一 `toolCallId` 发出新调用并完成
- **THEN** 新调用的 `callId` 与遗留行不同，其结果只结算新行，遗留行不被误结算
