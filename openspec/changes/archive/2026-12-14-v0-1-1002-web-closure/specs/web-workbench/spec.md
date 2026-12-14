## ADDED Requirements

### Requirement: Web 发布入口与渲染性能

系统 SHALL 提供可复用的 `apps/web` 构建产物与本机发布入口；长转录 MUST 使用虚拟滚动与贴底策略，消息按帧合批。

#### Scenario: 五路流式输出保持流畅

- **WHEN** 5 个任务各以约 50 events/s 流式输出并切换 2,000 行 Diff
- **THEN** 实测帧率不低于 55fps，交互响应不因流式输出退化
