# mcp-client Specification

## Purpose
TBD - created by archiving change v0-1-1004-native-multitask. Update Purpose after archive.
## Requirements
### Requirement: 统一 MCP 客户端与预置模板

系统 SHALL 提供统一 MCP Client，内置 Serena 与 Playwright 预置模板，按仓库启用，且工具调用 MUST 纳入同一策略审批与会话授权。

#### Scenario: 未授权的 MCP 工具调用

- **WHEN** 仓库启用 Serena 后发起一次写入类工具调用
- **THEN** 调用进入同一审批队列，拒绝后不产生副作用

