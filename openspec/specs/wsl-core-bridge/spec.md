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

### Requirement: Bridge 读超时按操作预算分级

WSL bridge 客户端的读超时 SHALL 按操作分级，且 MUST 覆盖该操作自身的内部期限：ACP 引擎探针（initialize/auth/session-new 各 10 秒 + 写入探针 90 秒）与 MCP 探针（initialize 120 秒 + tools/list 30 秒）的 bridge 预算 MUST 大于其内部期限总和并留有余量，普通操作保持既有预算。合法慢探针 MUST NOT 被 bridge 先判死。

#### Scenario: 慢探针在预算内完成

- **WHEN** WSL 下的 ACP/MCP 探针耗时超过普通操作预算、但未超过自身内部期限
- **THEN** 探针正常返回结果，bridge 通道保持连接

#### Scenario: 超时后通道状态明确

- **WHEN** bridge 调用超过其分级预算仍未收到回复
- **THEN** 调用报错说明连接已断开、操作结果未知，endpoint 处于断开状态，系统不自动重发该操作，用户重新连接后确认状态
