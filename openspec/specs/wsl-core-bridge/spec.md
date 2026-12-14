# wsl-core-bridge Specification

## Purpose
TBD - created by archiving change v0-1-1005-wsl-quality. Update Purpose after archive.
## Requirements
### Requirement: WSL 原生核心与运行根

系统 SHALL 能在 WSL2 发行版的 Linux 原生文件系统中运行核心，仓库、Worktree、子进程、文件读写与 Diff MUST 全部在 WSL 内执行；`/mnt/c`、UNC 与符号链接绕行 MUST 被拒绝。

#### Scenario: 拒绝 Windows 挂载路径

- **WHEN** 用户以 `/mnt/c/...` 或 `\\wsl$` 路径注册仓库
- **THEN** 注册被拒绝并说明原因

#### Scenario: 断线明确报错

- **WHEN** 连接 WSL 核心的会话中断
- **THEN** 界面明确报错，不自动重发中断的操作

### Requirement: 一次性授权连接

Windows 客户端 SHALL 通过带一次性授权的 loopback 或命名管道连接 Linux 核心，令牌 MUST 只保存在内存，禁止写入参数、URL、日志或持久存储。

#### Scenario: 令牌不落盘

- **WHEN** 检查连接过程产生的参数、URL、日志与持久文件
- **THEN** 均不含令牌

### Requirement: 环境切换保持状态一致

环境切换器 SHALL 显示 Windows / WSL 与发行版；切换后任务列表、执行环境、端口与审批状态 MUST 保持一致。

#### Scenario: 往返切换不串任务

- **WHEN** 从 Windows 切到 Ubuntu 再切回 Windows
- **THEN** 两边的任务与审批互不串扰，各自状态与切换前一致

