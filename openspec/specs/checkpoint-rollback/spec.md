# checkpoint-rollback Specification

## Purpose
TBD - created by archiving change v0-1-1002-web-closure. Update Purpose after archive.
## Requirements
### Requirement: 按轮次回滚到 Checkpoint

系统 SHALL 为每轮保留隐藏 Git Checkpoint，允许回滚到任意历史轮次，且回滚 MUST 保护暂存区。

#### Scenario: 回滚恢复工作区字节

- **WHEN** 用户回滚到第 N 轮
- **THEN** 工作区文件恢复到该轮状态，`git ls-files --stage` 与回滚前一致

#### Scenario: 多轮回滚不损坏索引

- **WHEN** 连续执行四轮回滚
- **THEN** 每次 `git write-tree` 结果符合预期，索引不被破坏

