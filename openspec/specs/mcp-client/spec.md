# mcp-client Specification

## Purpose
TBD - created by archiving change v0-1-1004-native-multitask. Update Purpose after archive.
## Requirements
### Requirement: 统一 MCP 客户端与预置模板

系统 SHALL 提供统一 MCP Client，内置 Serena 与 Playwright 预置模板，按仓库启用，且工具调用 MUST 纳入同一策略审批与会话授权。

#### Scenario: 未授权的 MCP 工具调用

- **WHEN** 仓库启用 Serena 后发起一次写入类工具调用
- **THEN** 调用进入同一审批队列，拒绝后不产生副作用


### Requirement: MCP 输入上限

MCP 服务器的 stdout SHALL 按行设字节上限（4 MiB），超限或非 UTF-8 输出 MUST 断开连接并显式报错，不得无界缓冲；读取线程与消费方之间的消息队列 MUST 有界，服务器灌入速度超过消费速度时形成管道背压而非内存增长。

#### Scenario: 服务器输出超大行

- **WHEN** MCP 服务器持续输出超过 4 MiB 的单行而不换行
- **THEN** 客户端断开并报告输出超限，内存占用保持有界，当前请求以该错误结束
