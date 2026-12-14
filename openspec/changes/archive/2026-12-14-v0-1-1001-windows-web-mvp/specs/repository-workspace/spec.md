## ADDED Requirements

### Requirement: 单仓注册与基线选择

系统 SHALL 支持注册一个本地 Git 仓库并选择 `base_ref`，作为受管 Worktree 与 Diff 的比较基线。

#### Scenario: 注册并选择基线

- **WHEN** 用户注册一个本地 Git 仓库并选择一个分支作为 `base_ref`
- **THEN** 仓库进入已注册状态，后续 Worktree 与 Diff 均以该基线为准

### Requirement: 受管 Worktree 落盘与安全清理

受管 Worktree SHALL 创建在 `%USERPROFILE%\.vela\wt\<short-id>` 短路径下；停止任务时 MUST 回收本任务启动的进程并校验端口、句柄与 Git 状态后再清理。

#### Scenario: 创建受管 Worktree

- **WHEN** 用户在某仓库上创建任务
- **THEN** 在 `%USERPROFILE%\.vela\wt\<short-id>` 生成独立 Worktree，并记录其分支

#### Scenario: 有未提交改动时拒绝清理

- **WHEN** 停止任务且 Worktree 存在未提交改动或未合并分支
- **THEN** 清理被拒绝并说明原因，改动不被丢弃

### Requirement: 未信任仓库配置冻结

仓库获得显式信任前，系统 SHALL 冻结 `.vela.yaml` 中的可执行命令、`.vela/hooks/` 与第三方 `SKILL.md`，不得执行。

#### Scenario: 未信任仓库不执行配置命令

- **WHEN** 未信任仓库的 `.vela.yaml` 声明了启动或验收命令
- **THEN** 系统不执行这些命令，并显示仓库尚未信任

### Requirement: 信任状态与配置哈希校验

系统 SHALL 在执行配置声明的命令前校验信任状态与配置哈希；执行相关配置发生变更时 MUST 要求重新确认。

#### Scenario: 配置变更后要求重新确认

- **WHEN** 已信任仓库的 `.vela.yaml` 可执行段发生变更
- **THEN** 下一次执行前要求重新确认，未确认时拒绝执行
