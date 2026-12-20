## 已核对的复用方案

检索关键词：`GitHub Orca orchestration dependencies DAG dispatch`、`Agent Orchestrator task team dependencies`、`Rust petgraph toposort Kahn layered queue Windows`。

| 方案 | 固定版本及维护 | 取舍 |
| --- | --- | --- |
| [Orca Orchestration](https://orca.dev/docs/cli/orchestration) / [源码](https://github.com/stablyai/orca/tree/698144fa73ab2094392ee5967dd0c8818ef10808) | MIT；2026-12-18 核对有更新；官方支持 Windows | 参考任务与派发身份分开、先校验后启动。其完整调度和跨环境通信会绕开 Vela 的前置门槛，不能作为此轮依赖。 |
| [Agent Orchestrator](https://github.com/OrchestratorInc/agent-orchestrator/tree/661ab4792fb9f94c84bec2c4a2184e0ec1b9f608) | Apache-2.0；2026-12-17 核对有更新；官方标注桌面 Windows | 参考分工表达。它是完整的执行系统，不能引入为 Vela 的第二个运行状态、审批和恢复来源。 |
| [petgraph](https://github.com/petgraph/petgraph/tree/926546ca7a02c4c9d4cc8608ca9fa708816f5db7) | 许可证源文件为 MIT/Apache-2.0；2026-12-12 核对有更新；跨平台 Rust 图库，无独立运行时，Windows x64 本轮未重新构建 | 可直接复用一般拓扑排序，但本需求是带输入校验、确定性层级、业务错误和明确上限的纯函数；`toposort` 是线性序列，仍需构造层级和整套校验。实际图最大 50 项，使用标准库邻接和入度，保持无新增生产依赖。 |
| Vela 现有状态、Core 与 Radix 对话框 | 现用 Tauri 2 / React / Windows WebView2 | 复用现有 Rust Core 库编译目标与前端弹层，但不接入 Core 工作区锁、SQLite 或进程控制。 |

## 契约

前端仅调用 `vela_preview_task_graph({nodes:[{id,title,role,dependsOn}]})`。Rust 纯函数接受节点列表并返回 `{layers:string[][]}`；无效输入由 Tauri 返回明确的校验错误，不返回部分层级。最多 50 节点、每节点最多 50 个依赖；ID 为 1–64 个 ASCII 字母、数字、点、下划线或连字符，精确区分大小写。标题非空且最长 160 字符，角色最长 64 字符且可空。依赖必须指向现有唯一 ID；拒绝自依赖、重复边、未知节点与环。每层只含先决项均在前面层级的节点，节点在层内按草稿原顺序稳定排列；空草稿返回空层级。

角色为文本，不绑定账号、Agent、模型、执行器或权限。分层表示先后关系，不是并发配额，也不是审批或派发决定。校验流程不读写仓库、SQLite、任务、工作树、ACP 或外部服务。

## 草稿及客户端新鲜度

关闭或撤销计划界面不会启动任务。任何编辑立即使原验证结果无效；晚到的响应不能给新草稿贴上已校验标记。草稿的保存是本机数据，不是运行记录；可以存未校验草稿供继续编辑，复制已校验分层要求与当前节点快照完全一致。界面不暴露“运行队列”按钮，复制只含用户计划内容和逻辑层级，不附带本机环境路径或凭据。

## 明确缺口与生产门槛

1007 轨道 B 要求先补齐独立 Windows Mission Control 中 3–5 个受管 Worktree 的前台实机验收。新增计划预览不改该顺序：不调度、不建工作树、不改任务状态机，不实现持久 DAG 执行图、重启恢复、失败子树重试、WIP、SubAgent 或 AgentsTeams。无头脚本必须使用隔离数据、临时 Git、回环端口以及已有进程回收，不能代替上述前台验收，也不能当作当前环境已执行。

### 已取得的旧基线证据

[Tauri 桌面迁移 PR #25 的 Windows CI 日志](https://github.com/jack-oliver-123/vela/actions/runs/50014872087/job/154173376445) 中，`five_managed_tasks_isolate_approvals_ports_checkpoints_and_stop_audits` 与 `terminals_are_interactive_isolated_and_reaped_with_their_task` 实际执行并通过。它证明旧基线的 Windows 核心用例，并不证明当前集成、更长的重复并发验证或 Mission Control 前台交互。

## 离线调度恢复演练

校验后的团队依赖草稿可显式调用 `vela_preview_scheduler_recovery`。该命令复用现有 Rust 调度模型、依赖校验及 SQLite，不引入另一个图或执行系统。模型固定演练并发上限 2，在原始计划顺序中为第一个就绪步骤建立一次模拟保留；事务提交到新建的临时数据库后关闭并以只读方式重开。只有演练状态和模拟可安排的步骤会返给 UI，不返回令牌或路径。界面明确标记模拟；修改草稿、关闭面板或切换项目会失效旧演练响应。

演练不接收数据库路径、历史日志、对账回执、执行器或环境标识。它不打开应用数据库，不创建任务、Agent 或 Git 工作树，不接受任何会话审批。临时数据库随此调用清除；这里证明的是 SQLite 重开后的模拟待对账状态及依赖阻塞，不是应用崩溃后的真实外部任务恢复。生产派发门槛不变。

## 工作树总览与前台验收

GitHub 检索 `task orchestration`、`scheduler` 和 `AutomationElement FindAll`。核对 [Orca 的任务展示](https://github.com/stablyai/orca/blob/3eea833cede2344f775626b6222ae404e7fb0a8a/src/shared/orchestration/orchestration-task-display.ts) 与 [Microsoft Terminal 的 UIA 测试](https://github.com/microsoft/terminal/blob/78f1c0da18efc3c958f8ad6845db5913bb6751a3/src/host/ft_uia/AccessibilityTests.cs)。前者依赖独立运行时，后者针对控制台，均不引入代码或依赖。复用 Vela 收件箱、当前环境任务快照、端口过滤与已有 Windows UI Automation 脚本。

只通过已有会话操作审批和停止。验收从临时 Core 创建三个工作树并关闭，启动本次构建的桌面程序，以 UIA 核对每行的标题、完整路径与端口并操作会话。关闭程序后重新打开同一数据库，按任务检查请求和决定、停止原因、槽位及端口，再归档并检查工作树确已删除。模拟 Agent 不调用模型。

## 调度日志容量

就绪预览和实际保留同时检查日志余量。每个运行中或待核对的尝试预留一个结果事件，另预留一个共享重启标记。新尝试消耗保留与结果两个事件，显式重试还需要一次重试事件。旧版日志按原规则回放，避免升级后无法读取已满记录。日志空间不足时停止新增工作，仍允许结算既有尝试。
