# git-diff-commit Specification

## Purpose
以真实 Git Worktree 为真相源的 Diff 与本地提交边界。该能力覆盖已提交、已暂存、未暂存与未追踪四类改动，不依赖 ACP Client 侧的文件回调。
## Requirements
### Requirement: 相对 base_ref 的四类 Diff

系统 SHALL 展示相对 `base_ref` 的已提交、已暂存、未暂存与未追踪文件 Diff。

#### Scenario: 未追踪文件出现在 Diff 中

- **WHEN** Worktree 中存在新增且未 `git add` 的文件
- **THEN** 该文件出现在未追踪分组，内容可查看

#### Scenario: 已暂存与未暂存分开呈现

- **WHEN** 某文件先修改再 `git add`，随后又修改一次
- **THEN** 已暂存与未暂存两份改动分别可见

### Requirement: 本地提交落在 Worktree 分支

系统 SHALL 支持在任务内完成一次本地提交，提交 MUST 落在该 Worktree 的分支上，不触碰主工作树。

#### Scenario: 提交后主工作树不变

- **WHEN** 用户在任务内完成本地提交
- **THEN** 提交出现在该 Worktree 的分支上，主工作树的 HEAD 与工作区不变

### Requirement: 以真实 Git Worktree 为真相源

Diff 与提交 SHALL 以真实 Git Worktree 为唯一真相源，不依赖 ACP Client 侧的文件回调。

#### Scenario: Agent 绕过回调直接改文件

- **WHEN** Agent 写入文件但未通过 ACP 文件回调上报
- **THEN** Diff 仍能显示该改动

