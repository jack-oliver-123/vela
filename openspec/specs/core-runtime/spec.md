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

