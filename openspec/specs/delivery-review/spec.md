# delivery-review Specification

## Purpose
TBD - created by archiving change v0-1-1005-wsl-quality. Update Purpose after archive.
## Requirements
### Requirement: 任务外只读预审

只读预审 SHALL 在任务之外运行且不提供工具，只产出导读与风险摘要。

#### Scenario: 预审无工具权限

- **WHEN** 触发只读预审
- **THEN** 预审进程不持有任何写入或执行工具

### Requirement: 临时集成区冲突检查

系统 SHALL 在合并前于临时集成区执行构建与类型检查，Git 无冲突但接口或构建失败时 MUST 报告，原任务树保持不变。

#### Scenario: Git 干净但构建失败

- **WHEN** 合并无 Git 冲突但临时集成区构建失败
- **THEN** 报告失败项，原任务 Worktree 不被修改，临时区被回收

### Requirement: 远程交付与失败保留

Push 与创建草稿 PR/MR SHALL 在审批后执行；失败时 MUST 保留本地分支并提供可重试入口。

#### Scenario: 推送失败可重试

- **WHEN** 推送到远端失败
- **THEN** 本地分支保留，界面提供重试入口并显示失败原因

