## ADDED Requirements

### Requirement: 四级策略矩阵与三选项审批

Policy Evaluator SHALL 支持四级档位与规则矩阵，审批卡 MUST 提供三选项（允许一次、会话允许、拒绝）并在超时后回到安全默认。

#### Scenario: 会话允许只影响当前会话

- **WHEN** 用户在审批卡选择会话允许
- **THEN** 仅当前会话获得该类授权，全局策略条目数不变

#### Scenario: 审批超时

- **WHEN** 审批卡在超时时间内未被处理
- **THEN** 该次调用按拒绝处理，界面显示超时原因

### Requirement: 审计与日志轮转

系统 SHALL 记录行为审计，并对系统、ACP、Git 与验收日志做轮转，保留可追溯的决策链。

#### Scenario: 拒绝留痕

- **WHEN** 某次工具调用被拒绝
- **THEN** 审计记录包含规则名、原因与时间，日志文件按策略轮转
