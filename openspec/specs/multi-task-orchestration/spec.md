# multi-task-orchestration Specification

## Purpose
TBD - created by archiving change v0-1-1004-native-multitask. Update Purpose after archive.
## Requirements
### Requirement: 并发受管任务

系统 SHALL 支持 3–5 个受管 Worktree 并发运行，每任务 MUST 拥有独立 Job Object、端口槽位、事件游标、审批队列与检查点。

#### Scenario: 多任务互不干扰

- **WHEN** 三个任务同时运行并各自产生审批
- **THEN** 审批归属正确，事件游标互不串号，端口无冲突

### Requirement: 休眠与唤醒

系统 SHALL 支持任务休眠与唤醒；休眠 MUST 保留分支与历史，唤醒前 SHALL 校验 Worktree、端口与配置信任状态。

#### Scenario: 唤醒前校验失败

- **WHEN** 休眠任务的 Worktree 已被外部删除
- **THEN** 唤醒被拒绝并显示原因，不进入运行态

