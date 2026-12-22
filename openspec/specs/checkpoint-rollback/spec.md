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


### Requirement: Checkpoint 不留存受保护文件内容

创建 Checkpoint 时，系统 MUST NOT 把受保护文件（凭据类，如 `.env*`、`*.pem`、`*.key`、`credentials.json`、`.ssh` 等，与内核文件工具同一名单）的当前内容写入 Checkpoint 对象：未跟踪的受保护文件 MUST 从快照中排除，已跟踪的受保护文件 MUST 只保留其 HEAD 版本（已在仓库历史中）。回滚时系统 MUST 保留工作区当前的受保护文件原样：不得用 Checkpoint 中的副本覆盖，也不得因快照中缺失而删除，更不得复活已被删除的受保护文件；普通文件仍按快照回滚。

#### Scenario: 未跟踪凭据不进 Checkpoint

- **WHEN** 工作区存在未跟踪的 `.env` 并创建 Checkpoint
- **THEN** Checkpoint 树中不包含 `.env`，删除该文件后无法从 Checkpoint 恢复其内容

#### Scenario: 回滚保留当前受保护文件

- **WHEN** 创建 Checkpoint 后修改 `.env` 并回滚
- **THEN** 普通文件恢复到 Checkpoint 状态，`.env` 保持回滚前的当前内容
