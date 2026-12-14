## ADDED Requirements

### Requirement: ACP v1 会话生命周期

系统 SHALL 通过 ACP v1 完成 `initialize`、`session/new`、`session/prompt`，并把流式转录与工具事件归一化为内部事件。

#### Scenario: 真实 Agent 完成一次提示词

- **WHEN** 已配置真实外部 ACP Agent 时发送一条提示词
- **THEN** 收到流式转录与工具事件，并在界面上按序呈现

#### Scenario: 取消进行中的会话

- **WHEN** 用户取消正在运行的提示词
- **THEN** Agent 会话被取消，任务回到可继续状态，不遗留悬挂请求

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
