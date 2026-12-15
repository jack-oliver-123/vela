# agent-kernel Specification

## Purpose
TBD - created by archiving change v0-1-1004-native-multitask. Update Purpose after archive.
## Requirements
### Requirement: 稳定上下文前缀

自研内核 SHALL 以 `System Prompt -> 固定排序工具 Schema -> 仓库 AGENTS.md` 组成 Append-Only 稳定前缀，动态时间与任务状态 MUST 追加在最新 `user` 消息尾部。

#### Scenario: 多轮对话不污染前缀

- **WHEN** 同一会话连续多轮对话
- **THEN** 系统提示与工具 Schema 字节不变，动态上下文只出现在最新用户消息

### Requirement: 受控本地工具

内核 SHALL 提供受控 `read_file`、`glob` 与 `grep`，越界路径 MUST 被拒绝，工具调用产生归一化事件。内核 SHALL 同时提供操作 Vela 自身的 `vela_*` 工具集，两类工具 MUST 在同一 `tools()` 注册表内声明、在同一分发点执行。

#### Scenario: 越界读取被拒

- **WHEN** 工具请求读取工作树之外的路径
- **THEN** 请求被拒绝并给出可见原因

#### Scenario: 两类工具共存于同一注册表

- **WHEN** 模型请求工具清单
- **THEN** 同时返回 4 个文件工具与 6 个 `vela_*` 工具，每个都有 name、description 与 inputSchema

