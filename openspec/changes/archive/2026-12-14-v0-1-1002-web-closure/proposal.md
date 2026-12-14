## Why

v0.1.1001 只证明最小闭环能跑通。真实开发会经历刷新、断网、daemon 重启、多任务并行与二次修改，这些路径不补齐就无法判断事件流与审批边界是否真的成立。

## What Changes

- 补齐任务状态机：五态任务与九类归一化事件，刷新、断网与 daemon/ACP 重启后按 `after_seq` 精确补齐。
- 补齐策略矩阵：四级 Policy Evaluator、审批三选项与超时恢复，保留反静默与分表约束，增加审计与日志轮转。
- 补齐 ACP 恢复：`session/load` 与 `session/resume` 显式重传系统提示、MCP 服务器与附加目录；外部适配器写入审批覆盖自检。
- 补齐工作区能力：多仓注册、`Worktree` / `Local` 双模式、`.vela.yaml` 双轨合并、Directory Junction 优先与拷贝降级、端口槽位分配。
- 新增审查工作台：Diff 文件树与大文件按需加载、行级批注暂存并打包为单条提示词、`Open in IDE`、只读 `Shell` 面板。
- 新增 Checkpoint 回滚：按历史轮次回滚且保护暂存区。
- 新增 Verify：`fast` / `full` 两档、按变更路径 `when` 过滤、流式日志回显。
- 新增 Web 发布入口与浏览器性能保障（消息合批、长转录虚拟滚动）。
- 记录：Web 线在 v0.1.1003 由 GPUI 原生壳取代，`web-workbench` 能力随之退出。

## Capabilities

### New Capabilities

- `review-workbench`: Diff 文件树、行级批注打包回传、只读 Shell 与 IDE 跳转
- `verification`: `fast` / `full` 验收档位与 `when` 路径过滤
- `checkpoint-rollback`: 按轮次的隐藏 Git Checkpoint 回滚

### Modified Capabilities

- `event-stream`: 新增五态任务、断线续传与重启恢复、孤儿对账
- `approval-policy`: 新增四级策略矩阵、审批三选项、超时恢复与审计日志
- `acp-agent-integration`: 新增 `session/load` 与 `session/resume` 完整重传、写入审批覆盖自检
- `repository-workspace`: 新增多仓、双执行模式、配置合并、Junction 共享与端口槽位
- `web-workbench`: 新增 Web 发布入口与浏览器渲染性能约束

## Impact

- 改动：`packages/velad`（策略、事件、端口槽位）、`packages/worktree-win`（Junction、Checkpoint、批注）、`apps/web`（工作台、虚拟滚动、发布入口）、`packages/protocol`（九类事件与五态）。
- 数据：SQLite 新增策略矩阵、审计与 Checkpoint 相关记录；WAL checkpoint 改到后台执行。
- 未发布：本版只完成本地候选包验收，未对外发布；Herdr Core 只读观察 PoC 未开展。
- 不涉及：Windows Job Object 与原生 20 轮压测（v0.1.1003）。
