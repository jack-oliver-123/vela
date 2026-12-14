# job-object-reclaim Specification

## Purpose
TBD - created by archiving change v0-1-1003-native-desktop. Update Purpose after archive.
## Requirements
### Requirement: Job Object 绑定与进程树回收

Windows 子进程 MUST 经 `vela-native.exe` 以 Job Object 启动并设置 `kill-on-close`；清理前 SHALL 验证进程、端口与工作树均已释放。

#### Scenario: 强杀后立即删除工作树

- **WHEN** 强杀运行 Maven 或 Vite 的任务进程树后立刻删除目录
- **THEN** 整棵进程树退出、端口释放，删除成功

#### Scenario: 二十轮建删

- **WHEN** 连续执行 20 轮创建与删除受管 Worktree
- **THEN** `EBUSY` 出现次数为 0

