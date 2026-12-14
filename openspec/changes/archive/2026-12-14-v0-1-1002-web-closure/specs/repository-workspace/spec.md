## ADDED Requirements

### Requirement: 多仓与双执行模式

系统 SHALL 支持注册多个仓库、`Worktree` 与 `Local` 双执行模式，并能发现与纳管外部 Worktree。

#### Scenario: 纳管外部 Worktree

- **WHEN** 用户把一个已有 Worktree 交给 Vela 纳管
- **THEN** 该 Worktree 出现在任务列表中，绑定关系可解除

### Requirement: 配置合并与 Junction 共享

系统 SHALL 合并 `.vela.yaml` 与 `.vela.local.yaml`，`sharedDirectories` 优先使用 Directory Junction 并在失败时降级为拷贝，且 MUST 拒绝共享 `target/`、`build/` 等编译产物目录。

#### Scenario: 共享 node_modules 用 Junction

- **WHEN** 仓库把 `node_modules` 配为共享目录
- **THEN** Worktree 内以 Junction 指向源目录，Dev Server 与类型检查可用

#### Scenario: 拒绝共享编译产物目录

- **WHEN** 配置把 `target/` 或 `build/` 列为共享目录
- **THEN** 配置被拒绝并说明原因

### Requirement: 端口槽位分配

系统 SHALL 为并发任务分配互不冲突的端口槽位，并在任务释放时归还。

#### Scenario: 十个并发任务零冲突

- **WHEN** 同时创建 10 个任务
- **THEN** 每个任务获得互异端口，释放后可被复用
