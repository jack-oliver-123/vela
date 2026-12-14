## Context

v0.1.1001/1002 已把协议、事件、策略与 Worktree 边界冻结在 TypeScript 实现上。`AGENTS.md §3` 的 Job Object 红线无法在浏览器 + Node 形态下满足，因此本版把运行链整体换成 Rust：GPUI 界面 + 进程内核心 + Job Object 启动器。代价是丢弃 Web 线已有的界面资产，收益是拿到进程树回收与原生性能的确定性。

## Goals / Non-Goals

**Goals:**

- 发布包不依赖 Node/浏览器/WebView2，冷启动与内存可控。
- 受管 Worktree 的子进程树可被 Job Object 确定性回收。
- 五态界面在原生壳上可用，中文输入正常。

**Non-Goals:**

- 系统托盘、Toast、全局热键、任务栏角标（v0.1.1004）。
- 外部 ACP 适配器审批覆盖自检（v0.1.1004）。
- 多档 DPI、10 路并发、10,000 行 Diff 与长时内存（后续版本）。

## Decisions

- **GPUI 而非 Tauri。** Tauri 仍要带 WebView2，与"不依赖 Web 运行时"冲突；GPUI 直接出原生窗口。代价：GPUI 宏需要 Rust nightly 构建，但运行产物不依赖 nightly。
- **核心进程内化，不做独立守护进程。** 桌面端与核心同进程可省掉 IPC 与鉴权面；代价是崩溃边界合并，因此用 SQLite WAL 保证事件可恢复。
- **Job Object 启动器独立成 `vela-native.exe`。** 把回收逻辑放在启动器而不是每个子进程，才能覆盖 ACP、验收与 Dev Server 全部派生进程。
- **原生库独立，不迁移 preview.1。** 旧库含历史乱码，迁移会把脏数据带进新形态；代价是用户需要重新注册仓库。
- **Web 能力冻结为历史记录。** 保留两套并行真相会立刻产生文档漂移，但 OpenSpec 要求每份规格至少保留一条需求，无法整份移除，因此把 `web-workbench` 冻结在 v0.1.1001–1002 的行为，并在 Purpose 里标明退出时点。

## Risks / Trade-offs

- [丢弃 Web 界面资产] → 缓解：视觉约束保留在 `DESIGN.md`，由原生界面重做，不保留第二套实现。
- [托盘未接入，关窗即退出] → 缓解：明确记录在 proposal 与 tasks，不在文档中宣称已支持。
- [外部适配器未通过自检时被拒绝启动] → 缓解：这是有意的安全默认，避免重演 1001 的"0 条审批"。
- [`AGENTS.md` 技术栈描述已过期] → 缓解：在 proposal 与发布说明中标注需人类审阅，实施侧不擅自修改治理文件。

## Open Questions

- 旧 preview 数据是否需要一次性只读导出工具（当前结论：不迁移）。
