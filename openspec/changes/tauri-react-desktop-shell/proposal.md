## Why

Vela 的桌面界面目前完全由 `apps/native` 的 GPUI 手写实现，复杂布局、动效、表单与组件复用成本高，界面迭代速度已经成为产品打磨的主要瓶颈。用户已确认将桌面外壳切换为 Tauri 2 + React + TypeScript + Tailwind CSS + shadcn/ui + Motion，同时保留 `crates/vela-core` 作为唯一事实来源，避免把审批、路径校验、Job Object、WSL 桥接等安全关键逻辑下沉到 WebView。

本变更先恢复桌面可交付性：让 Tauri 壳可以承载现有核心能力，React 界面覆盖主工作流，并更新仓库工程契约、构建与发布链路；核心数据模型（仓库、任务、工作树）与审批语义不在本变更中重写。

## What Changes

- 新增 `apps/desktop`：Tauri 2 Rust 外壳，负责窗口、托盘、单实例、关闭隐藏、核心命令桥接、事件通知与现有 CLI 辅助入口（`--doctor-json`、`--mock-agent`、`--acp-fixture`、`--mcp-fixture`、`--model-fixture`、`--wsl-doctor`、`--probe-engine`）。
- 新增 `apps/web`：React + TypeScript + Vite + Tailwind CSS + shadcn/ui 风格组件 + Motion 的桌面界面，通过 Tauri IPC 消费 `vela-core` 归一化状态与事件，不解析 ACP 原始报文。
- 保留 `crates/vela-core` 的 SQLite、工作树、审批、Diff、Verify、终端、记忆与 WSL 桥接逻辑；仅在 `bridge::Endpoint` 补齐界面需要的只读/策略/终端转发能力，不改变数据库 schema 与审批规则。
- 默认桌面构建从 `apps/native`（GPUI）切换到 `apps/desktop`；`apps/native` 暂留作行为对照，不再作为默认构建成员，待界面验收完成后再单独清理。
- 更新 `AGENTS.md`、`DESIGN.md`、`ROADMAP.md`、`openspec/config.yaml`、`README.md` 的技术栈与红线描述：允许 Tauri 2 使用系统 WebView2，但仍禁止把 Node 作为运行时依赖。
- 更新 CI、便携包脚本与发布说明，使 Windows 构建先构建前端再编译 Tauri 桌面，并继续保留核心与 `vela-native` 回归测试。

## Capabilities

### New Capabilities

无。本变更替换 `native-desktop-shell` 的承载技术，不新增独立能力域。

### Modified Capabilities

- `native-desktop-shell`：桌面外壳从 GPUI 原生窗口改为 Tauri 2 + WebView2，要求 React 界面继续覆盖首页、会话、审批、Diff、Verify、终端与设置主流程，并保留单侧栏、归一化事件与安全边界。

## Impact

- 代码：新增 `apps/desktop`、`apps/web`；调整 `Cargo.toml` 工作区默认成员、`crates/vela-core/src/bridge.rs`、`.github/workflows/ci.yml`、`.github/workflows/release.yml`、`tools/xtask/src/main.rs`。
- 依赖：Rust 侧新增 Tauri 2、单实例/托盘相关依赖；前端新增 React、Vite、Tailwind CSS、Radix/shadcn 组件、Motion、lucide-react。Node/pnpm 仅用于构建前端，不作为桌面运行依赖。
- 运行：Windows 桌面依赖系统 WebView2；`vela-native.exe`、`vela-mcp.exe`、`vela-wsl` 继续由发布包提供。
- 文档：`AGENTS.md`、`DESIGN.md`、`ROADMAP.md`、`openspec/config.yaml`、`README.md`、`docs/ARCHITECTURE.md`。

## 未覆盖 / 未核验

- 不实现自动更新与代码签名；Tauri updater 与签名配置留待发布版本单独处理。
- 不重做“项目 / 工作区 / 会话 / 工作树”数据模型；本变更仍沿用现有 `repositories`、`tasks`、`sessions` 结构。
- 不承诺 GPUI 与 React 界面逐像素一致；以主流程可用与设计规范一致为验收目标。
- 真实 Windows 11 桌面、125%/150% DPI、托盘、关闭隐藏与 WebView2 渲染尚未在本机完成人工验收前，只能记为“自动化通过 / 未验证”。
- Linux WebKitGTK 与 macOS WKWebView 不在本轮验收范围；CI 以 Windows 为主，Linux 继续跑核心测试。
