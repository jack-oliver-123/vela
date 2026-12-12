# @vela/native

1003 主线的 GPUI Kit 原生桌面。运行不依赖 Node.js、WebView2、Tauri 或浏览器。

```powershell
pnpm build:native
.\target\release\vela.exe
```

- 界面：`src/ui.rs`，对应 [五张 UI 定稿](../../docs/design/mockups/README.md)。
- 核心：`../../crates/vela-core`，包含 SQLite、Git Worktree、审批、Diff、Verify 与 Job Object 启动。
- 模拟 Agent：同一 `Vela.exe --mock-agent` 子进程，明确标记模拟模式。
- 数据：`%USERPROFILE%\.vela\native.db` 与 `.vela\wt`；`VELA_HOME` 可隔离。

托盘、Toast、全局热键与外部 ACP 适配器尚未接入。构建 GPUI 宏需要 Rust nightly；发布产物运行不需要 nightly。
