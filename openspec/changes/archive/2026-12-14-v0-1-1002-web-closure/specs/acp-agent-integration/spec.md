## ADDED Requirements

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
