## ADDED Requirements

### Requirement: 动态请求上下文与摘要隔离

内置内核 SHALL 保持 `System Prompt → 固定工具 Schema → 仓库 AGENTS.md` 字节稳定前缀。动态时间、任务态、记忆、技能目录与候选提示 MUST 只经 `append_dynamic` 追加在最新 `user` 消息尾部。主动压缩的摘要请求 MUST 由前缀、历史和本轮原始 user 组成，MUST NOT 包含临时尾段、当前轮 assistant/tool 对或建议正文。

#### Scenario: 连续轮次前缀一致

- **WHEN** 同一仓库连续发送普通请求并构造压缩摘要
- **THEN** 前三条 system 消息序列化逐字节一致，用户 `message.delta` 保持原文

#### Scenario: 摘要不泄漏临时上下文

- **WHEN** 本轮已注入记忆、技能目录与候选提示，并触发主动压缩
- **THEN** 摘要请求不含这些尾段，也不含当前轮工具结果

### Requirement: 技能失效中断原轮次

系统 SHALL 在撤信、禁用或复核失败时，仅对受影响的当前任务与轮次写入 `kernel.interrupt {kind:"skill_invalidated"}`。中断 MUST 取消待审调用、回到可输入状态，迟到批准 MUST NOT 产生工具结果或激活事件。

#### Scenario: 待审期间撤信

- **WHEN** `skill_read` 等待审批时撤销技能信任
- **THEN** 原轮次中断并只写一次失败工具结果，迟到批准无效，其他任务继续可用
