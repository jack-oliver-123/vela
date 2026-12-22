# core-runtime Specification

## Purpose
TBD - created by archiving change v0-1-1003-native-desktop. Update Purpose after archive.
## Requirements
### Requirement: 进程内核心与事件

`crates/vela-core` SHALL 以进程内 Rust 实现 SQLite（WAL）、归一化事件、仓库信任、受管 Worktree 与检查点，桌面端只消费归一化事件。

#### Scenario: 本地对话产生归一化事件

- **WHEN** 在原生界面发送一条消息
- **THEN** 核心产生归一化事件，界面按序渲染，不解析引擎原始报文

### Requirement: 脏树与路径保护

核心 SHALL 在清理 Worktree 前拒绝脏树，并保护仓库外路径不被写入。

#### Scenario: 脏树拒删

- **WHEN** 受管 Worktree 存在未提交改动且用户请求清理
- **THEN** 清理被拒绝并说明原因，改动保留

#### Scenario: 路径越界被拒

- **WHEN** 写入目标位于工作树之外
- **THEN** 核心拒绝该写入并给出可见原因

### Requirement: 重启恢复区分中断与已结算停点

启动恢复 SHALL 只把真正被进程中断的任务（`WORKING`/`VERIFYING`，或有未裁决审批请求的 `NEEDS_YOU`）翻为 `READY_FOR_REVIEW` 并发中断消息；验收/审查失败等已结算、无待审审批的 `NEEDS_YOU` 停点 MUST 保持原状态，不得发中断消息，使依赖 `NEEDS_YOU` 的 evidence repair 入口在重启后仍可用。两类任务的排队追问与 steering 遗留都 SHALL 在恢复时结算（未派出标记未发送、交接未确认标记无法确认送达），MUST NOT 自动重发；未裁决审批 SHALL 以拒绝结算。

#### Scenario: 验收失败停点重启后保留

- **WHEN** 任务因验收失败停在 `NEEDS_YOU` 且无待审审批，进程重启
- **THEN** 任务仍为 `NEEDS_YOU`，不出现中断消息，repair 入口仍可用

#### Scenario: 等待批准重启后按中断恢复

- **WHEN** 任务停在 `NEEDS_YOU` 等待批准且审批未裁决，进程重启
- **THEN** 审批以拒绝结算，任务翻为 `READY_FOR_REVIEW` 并显示中断原因

### Requirement: 停止不被工作区锁饿死，子进程有界

核心 SHALL 保证停止任务不被持有 `workspace_lock` 的长操作无限期饿死：锁争用超过短暂等待时，SHALL 先取消引擎与 MCP 进程，再取锁完成状态结算。核心调用的 git/gh 子进程 SHALL 有执行期限与输出上限（网络子命令期限更长），超时或 stdout 超限 SHALL 终止子进程并明确报错，stderr SHALL 截断排空而非无界缓冲。停止/取消路径等待子进程退出 SHALL 有界：终止后宽限内未退出 SHALL 强杀，再宽限后放弃等待，不得无界 `wait`，且进程回收期间 MUST NOT 继续持有 `workspace_lock`。

#### Scenario: 长 push 持有锁时停止仍生效

- **WHEN** 某工作区操作持有 `workspace_lock` 执行长 git/gh 操作，用户停止正在运行的任务
- **THEN** 引擎与 MCP 进程被立即取消，状态结算在锁释放后完成，停止不被无限期阻塞

#### Scenario: git 挂死或输出无界

- **WHEN** git/gh 子进程超过期限未结束，或 stdout 超过上限
- **THEN** 子进程被终止，调用方收到明确的超时/超限错误，内存不被无界输出撑爆

#### Scenario: MCP 忽略终止信号

- **WHEN** 停止任务时 MCP 进程忽略终止信号
- **THEN** 宽限后强杀并有界等待，停止流程与 `workspace_lock` 不被无限期占用

### Requirement: 子进程环境默认清除加白名单

核心拉起的第三方子进程（ACP 适配器、MCP 服务器、模型命令、验收/钩子脚本、git/gh、终端 shell 与 doctor 登录态检查）SHALL NOT 继承桌面/核心进程的全部环境变量：启动前 SHALL 清除继承环境，只透传白名单内的操作系统基础变量（PATH、SystemRoot、HOME/USERPROFILE、APPDATA、TEMP、locale、代理与工具链家目录等路径类变量）。API key、token 等凭据变量与 `GIT_SSH_COMMAND`、`GIT_ASKPASS`、`GIT_CONFIG_*` 等执行面变量 MUST NOT 进入子进程。调用方为子进程显式设置的环境变量（任务环境、ACP/MCP 配置、Vela 自设的 GIT_* 值）SHALL 照常生效；工具落盘保存的登录态（git 凭据管理器、gh/glab 配置目录）不受影响，仅经环境变量传递的 token 不再流动。

#### Scenario: 桌面环境含凭据时拉起适配器

- **WHEN** 桌面进程环境含 API key/token 且核心拉起 ACP/MCP/验收/终端子进程
- **THEN** 子进程环境不含这些凭据，只含白名单变量与调用方显式设置的值

#### Scenario: 继承环境含 Git 执行面变量

- **WHEN** 桌面进程环境含 `GIT_SSH_COMMAND` 或 `GIT_CONFIG_COUNT` 等变量且核心运行 git
- **THEN** git 子进程不带这些变量，仓库与环境都不能借此指定 git 执行的命令
