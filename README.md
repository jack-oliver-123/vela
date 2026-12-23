# Vela

面向全栈个人开发者的 Local-first 智能体开发环境（ADE），Windows 11 桌面端（Tauri 2 + React 界面 + Rust 核心）。

## 核心文档

- 版本路线与拆版范围：`ROADMAP.md`
- 工程宪法（供 AI Coding Agent 与协作者）：`AGENTS.md`
- 纸感极简视觉规范：`DESIGN.md`
- 活跃避坑错题本：`LESSONS.md`
- 原生架构与依赖拓扑：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)

## 桌面端

Vela 由 `apps/desktop`（Tauri 2 外壳）、`apps/web`（React + TypeScript + Tailwind CSS + shadcn/ui + Motion）、`crates/vela-core`（SQLite、Git Worktree、事件流、审批、内置内核与 ACP/MCP）和 `crates/vela-native`（Windows Job Object、凭据管理器与终端 helper）组成。桌面运行使用 Windows 系统 WebView2，**不需要 Node.js 运行时**；Node/pnpm 仅用于构建前端。

源码构建需要 Rust MSVC（统一使用 nightly）、Node.js + pnpm、Visual Studio C++ Build Tools 与 Windows SDK：

```powershell
pnpm --dir apps/web install
pnpm --dir apps/web build
cargo +nightly build --release --locked -p vela-desktop -p vela-native
cargo +nightly build --release --locked -p vela-core --bin vela-mcp
.\target\release\vela-desktop.exe
```

数据写入 `%USERPROFILE%\.vela\native.db` 与 `.vela\wt`，可用 `VELA_HOME` 隔离。

## 验证与发布

```powershell
cargo +nightly fmt --all -- --check
cargo +nightly clippy --locked --workspace --all-targets -- -D warnings
pnpm --dir apps/web typecheck
pnpm --dir apps/web test
pnpm --dir apps/web build
cargo +nightly build --release --locked -p vela-native
cargo +nightly test --release --locked -p vela-desktop -p vela-core -p vela-native -- --test-threads=1
cargo run --locked -p xtask -- check-docs-links
```

生成 Windows 便携包：

```powershell
cargo +nightly run --locked -p xtask -- build-portable --label 0.1.1010-native-preview.1
.\release\vela-0.1.1010-native-preview.1-win-x64\Vela.exe
```

`build-portable` 会先运行 `pnpm --dir apps/web build` 重新构建前端（需已安装 pnpm 与前端依赖），构建失败即中止，不会静默嵌入陈旧的 `apps/web/dist`。完整双端包需要先在 WSL2 构建 Linux 核心 `vela-wsl` 并放到 `target/wsl/vela-wsl`；只构建 Windows 包可追加 `--win-only`。发布流程见 [Release workflow](.github/workflows/release.yml)。

## 外部 Agent

内置 `vela-builtin` 使用本地工具和归一化事件流；外部 ACP/MCP Agent 属于可选扩展，可能自行依赖 Node、Python 或其他运行时，但 Vela 自身不打包这些运行时。外部适配器必须通过探针与审批覆盖检查后才能创建任务。

### 便携包发布指针

需要同时读取目录、ZIP 与校验文件时，先读一次
`release/vela-<label>-win-x64.current.json`，再在其 `directory` 指向的
release 子目录读取三个同代产物。发布仅替换这一份指针，旧代不自动删除；
现有平铺路径保留给旧脚本，不能当成跨三路径原子快照。指针切换不等同断电持久性保证。

## 协议

本项目采用 [Apache License 2.0](LICENSE) 开源协议，允许商用、修改与再分发。分发时需保留许可证与修改声明，并遵守其中的专利与商标条款。
