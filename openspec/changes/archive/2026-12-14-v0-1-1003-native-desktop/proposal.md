## Why

Web 形态受浏览器与 Node 运行时限制：无法绑定 Job Object 回收进程树，也无法做托盘、Toast 与全局热键。`AGENTS.md §3` 要求 Windows 受管 Worktree 必须由 Job Object 回收进程树，因此主线切换到全栈 Rust 原生桌面。

## What Changes

- **BREAKING**：桌面运行链改为 `apps/native`（GPUI Kit）+ `crates/vela-core`（Rust 进程内核心），运行包不再包含 Node.js、浏览器、Tauri 或 WebView2。
- 新增 Rust 核心：SQLite（WAL）、归一化事件、仓库信任、受管 Worktree、脏树保护与检查点。
- 新增原生五态界面：首页、对话、Agents 总览、专注 Diff、Verify。
- 新增 `vela-native.exe` Job Object 启动器：`kill-on-close`，清理前验证进程、端口与工作树均已释放。
- 新增凭据存储：Windows Credential Manager 写读删。
- 新增 `vela-native.exe doctor`：Windows 版本、凭据、Job Object 与只读诊断。
- **冻结**：浏览器工作台能力（`web-workbench`）不再演进，其规格冻结在 v0.1.1001–1002 的行为；`apps/web` 不再是运行依赖。OpenSpec 不允许删除全部需求的规格，因此保留该能力为历史记录，而不以 delta 移除。

## Capabilities

### New Capabilities

- `native-desktop-shell`: GPUI 原生窗口、五态界面与中文输入
- `core-runtime`: Rust 进程内核心的事件、信任、Worktree 与检查点
- `job-object-reclaim`: Job Object 绑定与进程树回收，清理前验证释放
- `environment-doctor`: 原生环境诊断入口

### Modified Capabilities

（无。本版新增能力；`web-workbench` 冻结为历史记录，见 What Changes。）

## Impact

- 新增：`apps/native`（GPUI）、`crates/vela-core`（Rust 核心）、`vela-native.exe`（启动器与 doctor）。
- 移除运行依赖：Node.js、浏览器、Tauri、WebView2。
- 数据：原生库独立于 preview.1，不自动迁移旧库；`.vela.yaml` 变更后必须重新信任。
- 未覆盖：系统托盘、Toast、全局热键、任务栏角标；外部 ACP 适配器审批覆盖自检；多档 DPI 与 10 路并发。
- 治理提示：`AGENTS.md` 仍写 Tauri 2 + Vue 锁定栈，与本次全栈 Rust 方案冲突，需人类审阅后更新，本版未擅自修改该文件。
