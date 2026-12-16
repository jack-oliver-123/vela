## ADDED Requirements

### Requirement: 流式分片合批与边界强制刷盘

自研内核在流式输出 `message.delta` 时，SHALL 在写入 SQLite 前按时间与字节双阈值（默认 `50ms` 或 `1024 bytes`）合批连续文本分片，并 MUST 在发起工具调用、turn 结束及发生中断/取消前同步强制刷盘，确保不修改 `events` 表结构且高频小分片场景无 `SQLITE_BUSY`、断线重连按 `events.seq` 补齐无重复无丢失。

#### Scenario: 500 个高频小分片合批写入无锁冲突

- **WHEN** 单轮流式输出连续产生 500 个小文本 chunk
- **THEN** 内核按阈值合批写入 `message.delta` 且零 `SQLITE_BUSY` 错误，按 `events.seq` 重放拼接后的完整文本与原始 500 个分片完全一致

#### Scenario: 边界强制刷盘不丢失尾部文本

- **WHEN** 缓冲区仍有未达阈值的文本分片时遇到 `tool_call`、turn 结束或 `interrupt`
- **THEN** 内核立即将缓冲文本刷盘为 `message.delta`，随后再写入工具调用或终止事件，顺序与内容严格完整

### Requirement: 内核中断与压缩事件前端最小消费

`apps/native` 的事件投影 SHALL 直接消费 `kernel.interrupt` 与 `kernel.compacted` 归一化事件，并 MUST 沿用既有无边框系统文本样式展示中断原因与压缩结果，不得新增视觉控件或产生同一次中断的双重重复提示。

#### Scenario: 重开已中断任务展示明确中断原因

- **WHEN** `apps/native` 通过 `events.seq` 投影包含 `kernel.interrupt` 或 `kernel.compacted` 的任务转录
- **THEN** 界面以既有无边框系统文本样式单次展示明确的中断原因或压缩提示，不新增额外面板或控件
