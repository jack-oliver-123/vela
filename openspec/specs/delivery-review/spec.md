# delivery-review Specification

## Purpose
TBD - created by archiving change v0-1-1005-wsl-quality. Update Purpose after archive.
## Requirements
### Requirement: 任务外只读预审

只读预审 SHALL 在任务之外运行且不提供工具，只产出导读与风险摘要。

#### Scenario: 预审无工具权限

- **WHEN** 触发只读预审
- **THEN** 预审进程不持有任何写入或执行工具

### Requirement: 临时集成区冲突检查

系统 SHALL 在合并前于临时集成区执行构建与类型检查，Git 无冲突但接口或构建失败时 MUST 报告，原任务树保持不变。

#### Scenario: Git 干净但构建失败

- **WHEN** 合并无 Git 冲突但临时集成区构建失败
- **THEN** 报告失败项，原任务 Worktree 不被修改，临时区被回收

### Requirement: 远程交付与失败保留

Push 与创建草稿 PR/MR SHALL 在审批后执行；失败时 MUST 保留本地分支并提供可重试入口。

#### Scenario: 推送失败可重试

- **WHEN** 推送到远端失败
- **THEN** 本地分支保留，界面提供重试入口并显示失败原因


### Requirement: 预审 Diff 受保护文件拦截与审批清单

只读预审发送 Diff 给模型前，系统 SHALL 检查待审查变更的文件清单；任一文件路径段命中受保护名单（凭据类文件，如 `.env*`、`*.pem`、`*.key`、`credentials.json`、`.ssh` 等，与内核文件工具同一名单）时 MUST 拒绝预审并列出命中的文件，不得发送其内容。审批请求 SHALL 列出将发送的文件清单并绑定该 Diff 的 SHA-256，会话授权只对同一 Diff 生效。

#### Scenario: 未跟踪的凭据文件拦截预审

- **WHEN** 待审查变更包含未被 gitignore 的 `credentials.json`
- **THEN** 预审被拒绝并提示该文件，内容不发送给模型

#### Scenario: 受保护文件改名后仍拦截

- **WHEN** 已跟踪的 `server.pem` 在任务分支上被改名为普通文件名
- **THEN** 预审仍被拒绝，审批清单同时显示改名前后路径

#### Scenario: 审批卡列出文件清单

- **WHEN** 待审查变更不含受保护文件并触发预审
- **THEN** 审批请求列出文件清单（超过 50 个时截断并注明总数）与 Diff 的 SHA-256
