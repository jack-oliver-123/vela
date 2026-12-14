# interactive-terminal Specification

## Purpose
TBD - created by archiving change v0-1-1004-native-multitask. Update Purpose after archive.
## Requirements
### Requirement: 专注态交互终端

专注态 SHALL 提供可交互终端抽屉，与只读 Shell 输出分离；终端子进程 MUST 仍由 Job Object 托管。

#### Scenario: 终端进程随任务回收

- **WHEN** 在终端抽屉中启动一个长命令后停止任务
- **THEN** 终端子进程随任务一起被回收，端口释放

