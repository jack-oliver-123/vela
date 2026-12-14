## Context

首个可实测版本，需要在不引入桌面壳的前提下验证「本地守护进程 + 外部 ACP Agent + 真实 Git Worktree」的完整链路。约束来自 `AGENTS.md`：仅监听 loopback、受管 Worktree 落短路径、审批分表、前端只消费归一化事件、子进程 UTF-8。本版是浏览器形态，因此进程树回收只做尽力而为，原生 Job Object 归 v0.1.1003。

## Goals / Non-Goals

**Goals:**

- 一条从注册仓库到本地提交的可重复实测路径。
- 冻结后续版本不能漂移的契约：REST/WS DTO、归一化事件、Policy Evaluator 边界、Worktree 落盘规则。
- 审批与事件流在真实 Agent 上可用，而不是只在 Mock 上成立。

**Non-Goals:**

- Windows Job Object 进程树回收（v0.1.1003）。
- 完整刷新、断线续传与 daemon 重启恢复（v0.1.1002，本版只做 `after_seq` 最小重放）。
- Tauri 桌面壳、WSL 混合环境、自研 Agent 内核。
- 外部 Agent 的默认写入审批覆盖（本版未核验，见 Risks）。

## Decisions

- **进程模型：单一 `velad` 进程 + 浏览器前端。** 选它而非 Electron/Tauri，是因为桌面壳排在 1003，本版要先把核心契约钉死；代价是浏览器授权与刷新恢复要额外设计，因此引入一次性引导码。
- **事件真相源用 SQLite 的 `events.seq`，而不是前端内存。** 前端只消费归一化事件，才能在 1002 做精确续传而不改前端架构。
- **Worktree 落 `%USERPROFILE%\.vela\wt\<short-id>`。** 短路径是为规避 Windows 长路径与 `EBUSY`；同时把数据与仓库解耦，避免 `.vela` 被提交。
- **审批分两张表：`operator_policies` 与 `session_grants`。** 物理分表是为了让「审批响应只影响当前会话」成为结构性约束，而不是靠代码自觉。
- **`Ask`/`Deny` 一律带规则名与原因。** 这是反静默的硬约束：宁可多一条事件，也不允许会话假死。
- **Diff 与提交直接读真实 Git。** 不信任 ACP Client 的文件回调，因为外部 Agent 未必上报。
- **接口命名先保留 `AcpAgent` / `AgentCallbacks`。** 统一成 `AgentAdapter` 需要能力协商，放 1002/1004，避免本版边做边改接口。

## Risks / Trade-offs

- [外部 Agent 默认写入审批未覆盖] → 本版只在项目级 `Write` 规则下验证过审批；未设置该规则时复现了写入成功且 Vela 收到 0 条审批请求。缓解：把该缺口写入 proposal 与后续版本，不宣称已具备。
- [无 Job Object，删除 Worktree 可能 `EBUSY`] → 缓解：停止前先尽力回收进程并校验端口与句柄；正式发布门槛留给 1003 的原生验收。
- [daemon 重启后需手动刷新页面] → 缓解：本版只保证 `after_seq` 最小重放，完整恢复归 1002。
- [浏览器 Token 泄露面] → 缓解：一次性引导码 + Token 只存内存，不进 URL 与浏览器存储。

## Open Questions

- 外部 Agent 默认写入审批覆盖的通用判定方式（能力探测 vs 显式声明）留待 1002/1004 决定。
- `AgentAdapter` 具名接口的收敛时点。
