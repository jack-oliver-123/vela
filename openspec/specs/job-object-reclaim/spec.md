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


### Requirement: Linux supervisor 终止清理

Linux/WSL 子进程 SHALL 经 supervisor 以独立进程组与 child subreaper 启动。supervisor 收到 SIGTERM、SIGINT、SIGHUP 或 SIGQUIT 时 SHALL 先清理被管进程的全部后代再退出，退出码为 128 加信号号，不得被信号直接杀死而残留进程树。直接子进程 SHALL 设置父进程死亡信号（`PR_SET_PDEATHSIG` 为 SIGKILL），supervisor 被强杀时直接子进程随之被内核终止。清理 SHALL 按 `/proc` 父子关系枚举后代（包括已用 `setsid` 离开进程组的后代），不依赖 `CONFIG_PROC_CHILDREN`；无可用 `/proc` 时 SHALL 退回直接子进程枚举。清理等待 SHALL 有界：后代在期限内未退出（如 D 状态）SHALL 明确报错，不得无界 `waitpid`，且仍有已知后代存活时 MUST NOT 报告清理成功。

#### Scenario: SIGINT/SIGHUP 到达 supervisor

- **WHEN** supervisor 收到 SIGINT 或 SIGHUP，被管进程仍有后台后代运行
- **THEN** 后代被清理，supervisor 以 128 加信号号退出

#### Scenario: supervisor 被强杀

- **WHEN** supervisor 收到 SIGKILL
- **THEN** 直接子进程被父进程死亡信号终止，不再无监管运行

#### Scenario: 后代离开进程组

- **WHEN** 后代用 `setsid` 离开被管进程组后 supervisor 收到 SIGTERM
- **THEN** 该后代仍按父子关系被枚举并清理

#### Scenario: 后代无法退出

- **WHEN** 后代处于 D 状态，SIGKILL 在清理期限内未生效
- **THEN** supervisor 在期限后明确报错退出，不永久阻塞
