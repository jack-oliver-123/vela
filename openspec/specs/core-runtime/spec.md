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
