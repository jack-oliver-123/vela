# task-hooks Specification

## Purpose
TBD - created by archiving change v0-1-1005-wsl-quality. Update Purpose after archive.
## Requirements
### Requirement: 确定性事件钩子

系统 SHALL 支持 `.vela/hooks/PreTaskExec` 与 `.vela/hooks/PostTaskExec`，只接受单行命令；执行前 MUST 通过仓库配置信任与策略审批。

#### Scenario: 未信任仓库的钩子不执行

- **WHEN** 仓库未通过配置信任而声明了钩子
- **THEN** 钩子不执行，界面显示信任原因

#### Scenario: 钩子被拒绝

- **WHEN** 用户在审批中拒绝执行钩子
- **THEN** 任务按拒绝处理，钩子命令不运行

