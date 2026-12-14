## Why

Vela 需要一个可实测的最小闭环，证明「本地守护进程 + 外部 ACP Agent + 真实 Git Worktree」这条技术路线能跑通。在 Windows 本机浏览器里跑完一次真实开发，才能验证后续所有版本依赖的协议边界、审批边界与事件真相源是否成立。

## What Changes

- 新增 `velad` 本地守护进程：Fastify + SQLite（WAL）+ 锁文件防双开，仅监听 `127.0.0.1`，提供 REST 与 WebSocket。
- 新增单仓注册、显式信任门禁与受管 Worktree 创建：落盘到 `%USERPROFILE%\.vela\wt\<short-id>`，停止后回收本任务启动的进程并校验端口、句柄与 Git 状态。
- 新增外部 ACP Agent 接入：ACP v1 `initialize`、`session/new`、`session/prompt`、审批回调与取消，转录全链路 UTF-8。
- 新增 Policy Evaluator：`Ask` 与 `Deny` 均透传命中规则名与原因，L3 硬拒绝；`operator_policies` 与 `session_grants` 物理分表，审批响应只写会话授权。
- 新增归一化事件流：事件按单调 `events.seq` 持久化，WS 携带 `after_seq` 时先重放未确认事件。
- 新增真实 Git Diff 与本地提交：覆盖相对 `base_ref` 的已提交、已暂存、未暂存与未追踪文件。
- 新增 `apps/web` 工作台：Vue 3 + `shadcn-vue` 单侧栏、无边框内联工具折叠、暖奶油审批卡与基础 Diff。

## Capabilities

### New Capabilities

- `daemon-runtime`: 本地单实例守护进程的监听、鉴权、启停与诊断入口
- `repository-workspace`: 仓库注册、信任门禁、受管 Worktree 的创建与安全清理
- `acp-agent-integration`: 外部 ACP Agent 的会话生命周期、审批回调与编码约定
- `approval-policy`: 策略裁决、规则名与原因透传、全局禁令与会话授权分表
- `event-stream`: 归一化事件、单调序号与最小重放
- `git-diff-commit`: 以真实 Worktree 为真相源的 Diff 与本地提交
- `web-workbench`: 浏览器工作台的布局、审批卡与 Diff 视图

### Modified Capabilities

（无。本版是首个能力基线。）

## Impact

- 新增包：`packages/velad`（守护进程与 CLI）、`packages/protocol`（共享 DTO）、`packages/worktree-win`（Worktree 与 Diff）、`apps/web`（前端）。
- 依赖：Fastify、SQLite（WAL）、`@agentclientprotocol/sdk`、Vue 3、`shadcn-vue`、Tailwind CSS。
- 运行产物：`%USERPROFILE%\.vela` 下的 `vela.db`、`velad.lock.json`、`velad.log`。
- 未覆盖：Windows Job Object 进程树回收（v0.1.1003）、完整刷新与断线续传（v0.1.1002）、桌面外壳（v0.1.1003）、外部 Agent 默认写入审批覆盖（未核验）。
