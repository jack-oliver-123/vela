# wsl-core-bridge Specification

## Purpose
WSL2 内运行原生核心的边界：运行根与路径拒绝规则、一次性授权连接、环境切换状态一致，以及 Bridge 读超时分级。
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

WSL bridge 客户端的读超时 SHALL 按操作分级，且 MUST 覆盖该操作自身的内部期限：ACP 引擎探针（initialize/auth/session-new 各 10 秒 + 写入探针 90 秒）与 MCP 探针（initialize 120 秒 + tools/list 30 秒）的 bridge 预算 MUST 大于其内部期限总和并留有余量，环境体检（doctor）需哈希当前环境全部已注册 ACP/MCP profile 文件，SHALL 使用探针级预算而非普通操作预算。普通操作保持既有预算。合法慢探针 MUST NOT 被 bridge 先判死。

#### Scenario: 慢探针在预算内完成

- **WHEN** WSL 下的 ACP/MCP 探针耗时超过普通操作预算、但未超过自身内部期限
- **THEN** 探针正常返回结果，bridge 通道保持连接

#### Scenario: 超时后通道状态明确

- **WHEN** bridge 调用超过其分级预算仍未收到回复
- **THEN** 调用报错说明连接已断开、操作结果未知，endpoint 处于断开状态，系统不自动重发该操作，用户重新连接后确认状态

### Requirement: Bridge 并发调度与停止/审批优先

WSL bridge 的请求 SHALL 携带请求编号、回复 SHALL 按编号匹配等待方，回复 MAY 乱序到达；客户端写锁 MUST 只在写帧期间持有，不得在等待回复期间阻塞其他调用。服务端普通操作 SHALL 在有界工作池与有界队列中并发执行，队列溢出 MUST 返回明确的繁忙错误，不得无界创建线程或静默排队；stop/decide（含自研内核文本审批）SHALL 绕过普通工作池，长操作（探针、归档、提交等）执行期间仍可取消与审批。协议修订号 MUST 参与握手校验，旧串行协议对端 MUST 在握手阶段以版本不一致失败，不得会话中途错位。单次调用超过其分级预算时仍按既有语义断开并报错不重发。

#### Scenario: 长操作期间停止与审批不排队

- **WHEN** WSL 核心正在执行长操作且普通工作池与队列已饱和
- **THEN** stop/decide 仍被立即调度并返回，下一条普通操作收到明确的繁忙错误

#### Scenario: 并发调用回复乱序匹配

- **WHEN** 两个调用并发发出且后发调用先完成
- **THEN** 每个等待方按请求编号收到自己的回复，先发调用不阻塞后发调用的发送与返回

### Requirement: 连接 WSL 的 doctor/install 有界超时

连接 WSL 的前置步骤（核心安装 install 与核心自检 doctor）SHALL 有硬性期限：doctor 60 秒、install 120 秒（容忍 WSL 首次冷启动，install 另含经 drvfs 拷贝核心二进制的时间）。超过期限仍未结束时，系统 MUST 终止该子进程并返回明确的超时错误（指出发行版、步骤与期限），MUST NOT 无界等待；错误返回后设置页 busy 状态 MUST 恢复、按钮重新可用，不得要求重启应用。doctor/install 的捕获输出 SHALL 有界，超限终止并报错。握手自身的 8 秒预算不替代本期限。

#### Scenario: 发行版卡住时 doctor 超时恢复

- **WHEN** 用户连接一个无响应的 WSL 发行版，doctor 超过 60 秒未返回
- **THEN** 子进程被终止，界面收到指出发行版与超时的错误，设置页按钮恢复可用，可重试或改选其他发行版

#### Scenario: 冷启动在期限内完成

- **WHEN** WSL 首次冷启动使 doctor/install 耗时数十秒但未超过各自期限
- **THEN** 安装与检查正常完成并继续连接，不被提前判死
