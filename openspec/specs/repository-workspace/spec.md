# repository-workspace Specification

## Purpose
仓库注册、信任门禁与受管 Worktree 的创建、隔离与安全清理。该能力覆盖多仓注册、双执行模式、配置合并、共享目录与端口槽位分配。
## Requirements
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

#### Scenario: 有被 Git 忽略的本地文件时拒绝归档

- **WHEN** 归档受管 Worktree 且其中存在被 Git 忽略、未备份的本地文件（`git status` 不显示）
- **THEN** 归档被拒绝并列出被忽略的路径，任务与文件均保留；移走或备份后可正常归档，真正干净的 Worktree 不受影响

### Requirement: 未信任仓库配置冻结

仓库获得显式信任前，系统 SHALL 冻结 `.vela.yaml` 中的可执行命令、`.vela/hooks/` 与第三方 `SKILL.md`，不得执行。

#### Scenario: 未信任仓库不执行配置命令

- **WHEN** 未信任仓库的 `.vela.yaml` 声明了启动或验收命令
- **THEN** 系统不执行这些命令，并显示仓库尚未信任

### Requirement: 仓库本地 Git 配置不执行命令

系统运行 Git 时 SHALL 中和仓库本地（local/worktree 作用域）Git 配置中的可执行项，包括 filter/merge/diff driver、credential helper、`core.sshCommand`、`core.gitProxy`、pager/editor、GPG program 与 submodule update 命令，使归档、审查、集成与推送等操作在用户审批前不执行仓库配置声明的命令。具名 driver MUST 按本地配置逐个枚举中和（`-c` 不支持通配）。用户全局 Git 配置属于其自身受信配置，不受此中和影响。本地配置包含 `include.path`/`includeIf.*.path` 时，因被包含配置无法用 `-c` 撤销，系统 MUST 拒绝运行 Git 并提示移除该 include 或把自身配置移到全局配置；读取与修改配置本身的命令不受此拒绝影响。

#### Scenario: 本地 filter 配置不在状态检查时执行

- **WHEN** 仓库本地配置声明了 filter clean/smudge 命令且 `.gitattributes` 引用该 filter，用户触发状态检查、暂存或归档
- **THEN** 系统不执行该命令，文件按未过滤内容处理

#### Scenario: 本地 include 被拒绝

- **WHEN** 仓库本地配置包含 `include.path`
- **THEN** 系统拒绝运行 Git 并说明原因，用户移除 include 后可恢复

### Requirement: 信任状态与配置哈希校验

系统 SHALL 在执行配置声明的命令前校验信任状态与配置哈希；执行相关配置发生变更时 MUST 要求重新确认。

#### Scenario: 配置变更后要求重新确认

- **WHEN** 已信任仓库的 `.vela.yaml` 可执行段发生变更
- **THEN** 下一次执行前要求重新确认，未确认时拒绝执行

### Requirement: 配置预览可原地重新读取

项目首页 SHALL 提供当前项目的“重新读取配置”入口。读取 `.vela.yaml` 失败后，用户修正配置可原地重读并查看预览；预览后配置发生变化时，可重读查看新预览并用新摘要手动确认。重新读取 MUST NOT 自动信任配置或执行其中钩子，后端摘要校验保持不变。

#### Scenario: 读取失败后修正并原地恢复

- **WHEN** 项目首页首次读取 `.vela.yaml` 失败，用户在外部修正配置后点击“重新读取配置”
- **THEN** 页面显示新配置预览与信任入口，用户手动确认后才信任

#### Scenario: 摘要变化后重新确认

- **WHEN** 预览后配置被改动，用户用旧摘要确认被后端拒绝
- **THEN** 页面重新读取并显示新预览，不自动信任，用户查看后用新摘要手动确认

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

#### Scenario: 拒绝复制或共享受保护路径

- **WHEN** 配置把受保护文件/目录（如 `credentials.json`、`.aws`、`.vela/`）列入 `copyFiles` 或 `sharedDirectories`
- **THEN** 配置被拒绝并说明原因；`copyFiles` 末段为 `.env*` 的本地环境文件是唯一豁免，复制后仍受模型工具与 Diff 的受保护名单约束

### Requirement: 配置读取有界且字段严格

系统读取 `.vela.yaml` 与 `.vela.local.yaml` 时 SHALL 对每个文件施加大小上限（256 KiB，只读普通文件、读取本身封顶），并 SHALL 对 YAML 别名展开后的节点数、标量总字节与嵌套深度施加上限，使未信任仓库的配置在信任预览阶段也不能耗尽资源。配置字段 SHALL 严格校验：顶层与嵌套结构中的未知字段、同一映射内的重复键、顶层非映射 MUST 明确报错，不得静默忽略；`version` 缺失时按版本 1 兼容，存在时只接受整数 `1`，且每个文件单独校验、不得被另一文件的覆盖掩盖。

#### Scenario: 超大配置在预览阶段被拒绝

- **WHEN** 未信任仓库的 `.vela.yaml` 超过 256 KiB，或锚点别名展开后超过节点/标量上限
- **THEN** 配置读取明确报错并说明上限，不无界读入或展开

#### Scenario: 未知字段与不支持的版本明确报错

- **WHEN** 配置把 `verify` 误写为 `verfy`，或声明 `version: 999`
- **THEN** 配置读取明确报错指出问题字段或版本，用户修正前不能按错误配置完成信任

#### Scenario: 缺失 version 的旧配置继续可用

- **WHEN** 旧配置没有 `version` 字段且其余字段合法
- **THEN** 配置按版本 1 正常读取与合并

### Requirement: 端口槽位分配

系统 SHALL 为并发任务分配互不冲突的端口槽位，并在任务释放时归还。

#### Scenario: 十个并发任务零冲突

- **WHEN** 同时创建 10 个任务
- **THEN** 每个任务获得互异端口，释放后可被复用

### Requirement: 归档对账幂等

归档时若 Git 已移除目录而数据库写入中断，重启后对账 SHALL 依据证据判定，不得再次删除目录。目录已消失但对账不符（分支移动、端口占用、Git 仍登记或证据不符）时，系统 SHALL 停止自动重试并保留资源记录，不得每次启动重复同一失败；用户看过不符原因后再次手动归档，SHALL 可强制收尾，仅清除资源记录，不删除分支。目录仍存在时 MUST NOT 强制清除记录。

#### Scenario: 中断的归档不重复删除

- **WHEN** 归档过程中进程中断，目录已删除但数据库仍记录为存在
- **THEN** 重启对账把记录修正为已归档，不重复执行删除

#### Scenario: 目录已消失但对账不符时有逃生口

- **WHEN** 归档中断后目录已消失，但分支已移动使重启对账不符
- **THEN** 系统落归档中止记录并保留槽位，后续启动不再重复重试；用户再次手动归档后仅清除资源记录完成收尾，分支保留

#### Scenario: 目录仍存在时不强制收尾

- **WHEN** 归档中断后工作树目录仍存在或被重建
- **THEN** 系统保留资源记录与目录内容，手动归档不得强制清除

