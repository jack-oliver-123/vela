# Vela

面向全栈个人开发者的 Local-first 智能体开发环境（ADE），Windows 11 原生 Rust 桌面端。

## 核心文档

- 版本路线与拆版范围：`ROADMAP.md`
- 工程宪法（供 AI Coding Agent 与协作者）：`AGENTS.md`
- 纸感极简视觉规范：`DESIGN.md`
- 活跃避坑错题本：`LESSONS.md`
- 原生架构与依赖拓扑：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)

## 原生桌面

Vela 由 `apps/native`（GPUI Kit）、`crates/vela-core`（SQLite、Git Worktree、事件流、审批、内置内核与 ACP/MCP）和 `crates/vela-native`（Windows Job Object、凭据管理器与终端 helper）组成。发布包运行**不需要 Node.js、浏览器、Tauri 或 WebView2**。

源码构建需要 Rust nightly MSVC（GPUI 宏需要 nightly）、Visual Studio C++ Build Tools 与 Windows SDK：

```powershell
cargo +nightly build --release --locked -p vela -p vela-native
cargo +nightly build --release --locked -p vela-core --bin vela-mcp
.\target\release\vela.exe
```

数据写入 `%USERPROFILE%\.vela\native.db` 与 `.vela\wt`，可用 `VELA_HOME` 隔离。

## 验证与发布

```powershell
cargo +nightly fmt --all -- --check
cargo +nightly clippy --workspace --all-targets -- -D warnings
cargo +nightly build --release --locked -p vela-native
cargo +nightly test --release --workspace --locked -- --test-threads=1
cargo run --locked -p xtask -- check-docs-links
```

生成 Windows 便携包：

```powershell
cargo +nightly run --locked -p xtask -- build-portable --label 0.1.1008-native-preview.3
.\release\vela-0.1.1008-native-preview.3-win-x64\Vela.exe
```

完整双端包需要先在 WSL2 构建 Linux 核心 `vela-wsl` 并放到 `target/wsl/vela-wsl`；只构建 Windows 包可追加 `--win-only`。发布流程见 [Release workflow](.github/workflows/release.yml)。

## 外部 Agent

内置 `vela-builtin` 使用本地工具和归一化事件流；外部 ACP/MCP Agent 属于可选扩展，可能自行依赖 Node、Python 或其他运行时，但 Vela 自身不打包这些运行时。外部适配器必须通过探针与审批覆盖检查后才能创建任务。
