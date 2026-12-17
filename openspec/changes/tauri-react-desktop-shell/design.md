## Context

Vela 当前默认桌面是 `apps/native` 的 GPUI Kit 界面，核心是 `crates/vela-core` 的进程内 Rust 库，Windows 进程与终端由 `crates/vela-native` 提供 Job Object / ConPTY 能力。GPUI 版本已经覆盖多任务、审批、Diff、Verify、终端、WSL 与设置，但界面代码约 9,400 行且大量交互需要手写状态与布局，复杂视觉迭代成本高。

用户已明确选择 Tauri 2 + React + TypeScript + Tailwind CSS + shadcn/ui + Motion 作为新的桌面界面架构，并授权同步修改仓库工程契约。约束是：Rust 核心继续作为唯一事实来源，安全关键逻辑不下沉到 WebView，Node 只能作为构建工具，不能成为桌面运行依赖。

## Goals / Non-Goals

**Goals:**

- 用 `apps/desktop`（Tauri 2）替换默认桌面壳，用 `apps/web`（React + TypeScript）替换 GPUI 界面。
- 保持 `vela-core` 的数据模型、事件流、审批策略、工作树、Diff、Verify、终端与 WSL 行为不变。
- 保留现有无界面诊断入口与发布包中的 `vela-native.exe`、`vela-mcp.exe`、`vela-wsl`。
- 让前端覆盖首页、会话、审批、Diff/提交、Verify/证据、终端、设置与环境切换主流程。
- 更新工程契约、设计规范、CI、便携打包与文档。

**Non-Goals:**

- 不重写“项目 / 工作区 / 会话 / 工作树”数据模型。
- 不实现自动更新、代码签名与安装器分发；本轮先交付可构建、可运行的 Tauri 桌面与便携包。
- 不删除 `apps/native`；先保留为非默认成员作行为对照，待验收后再单独清理。
- 不承诺 Linux WebKitGTK 与 macOS WKWebView 的界面验收。

## Decisions

### 1. Rust 核心留在 Tauri 进程内，WebView 只做展示与输入

Tauri 外壳直接持有 `Arc<vela_core::bridge::Endpoint>`，通过 `#[tauri::command]` 暴露仓库、任务、引擎、MCP、事件、审批、Diff、提交、检查点、Verify、证据、记忆、策略与环境切换命令。前端不引入 `tauri-plugin-shell` 或 `tauri-plugin-fs`，不直接读写文件系统。

替代方案是恢复旧的本地 HTTP/WS 守护进程；它适合浏览器客户端，但会引入端口、Token 与额外进程生命周期。本轮目标是桌面，使用 Tauri IPC 更直接，后续若需要 Web 远程访问再抽出本地服务。

### 2. React 优先于 Vue

用户列出的 shadcn/ui 与 Framer Motion（现名 Motion）都是 React 优先生态。选择 React 18/19 + TypeScript + Vite + Tailwind CSS v4，按 shadcn/ui 的“源码进仓库”方式放置 Button、Input、Textarea、Badge、Dialog、Tabs、ScrollArea、Tooltip 等组件，底层使用 Radix UI 原语；动效使用 `motion` 包。

替代方案 Vue 3 + shadcn-vue + motion-v 可行，但需要同时换掉两个核心 UI 生态，团队熟悉度与示例覆盖不如 React。

### 3. 事件同步沿用归一化事件游标

后端在 `Core::revision()` 变化时通过 Tauri 事件 `vela://changed` 通知前端；前端同时保留低频 `revision` 轮询兜底。每个任务维护 `events.seq` 游标，按增量调用 `events(task, cursor)`，并在 TypeScript 中移植现有 `Transcript` 投影：`message.delta`、`tool.call/result`、`permission.request/decision`、`verify.result`、`kernel.compacted` 等。审批卡由事件投影产生，不新增独立状态源。

替代方案是后端推送完整投影；这会重复核心已有的事件持久化与重放语义，也会让前端难以断线恢复。

### 4. 默认构建切换，GPUI 暂留非默认

`Cargo.toml` 的默认成员改为 `apps/desktop`、`crates/vela-core`、`crates/vela-native`；`apps/native` 暂留工作区但不再进入默认构建。CI 的桌面构建改为前端构建 + `vela-desktop`，核心测试继续运行。这样可以在不丢失 GPUI 行为对照的前提下完成切换，也避免同时维护两套默认界面。

### 5. 桌面系统集成与打包

Tauri 2 启用内置 `tray-icon`，使用 `tauri-plugin-single-instance` 保证单实例；关闭窗口隐藏到托盘，托盘菜单提供打开与退出。窗口内快捷键由 React 处理，托盘恢复后保持核心进程不变。前端产物由 Vite 构建到 `apps/web/dist`，Tauri `frontendDist` 指向该目录；Rust 发布构建用 `cargo build --release -p vela-desktop`，`xtask build-portable` 负责复制可执行文件与附属程序。

WebView2 使用 Windows 系统运行时，不随包复制 Node。若 Tauri 构建产物生成 `WebView2Loader.dll`，便携包一并复制。

### 6. WSL 与本地核心共用命令层

`AppState` 持有可切换的 `Arc<Endpoint>`；本地启动时使用 `Endpoint::Local(Core::open(...))`，连接 WSL 时使用 `bridge::connect(distro)` 并切换 MCP 管道目标。命令统一走 `Endpoint`，缺失的只读/策略操作在 `bridge.rs` 的 `operations!` 宏中补齐；终端命令在 Windows 且本地核心时可用，WSL 环境返回明确错误。

## 复用检索

检索关键词：`Tauri 2 React template`、`tauri tray single instance plugin`、`shadcn ui React components`、`Framer Motion React`、`ADE project workspace session worktree`、`agent desktop environment workspace model`。

候选项目与取舍：

- [tauri-apps/tauri](https://github.com/tauri-apps/tauri)（Apache-2.0 OR MIT）：Tauri 2 桌面壳，Windows 使用 WebView2、Rust 后端与最小权限 IPC，维护活跃，固定到 2.x。采用。
- [tauri-apps/create-tauri-app](https://github.com/tauri-apps/create-tauri-app)（MIT OR Apache-2.0）：官方脚手架，可复用 React + Vite 模板结构；因需要接入现有 `vela-core` 与自定义命令层，仅参考结构，不直接生成覆盖仓库。采用其约定。
- [tauri-apps/plugins-workspace](https://github.com/tauri-apps/plugins-workspace)（MIT OR Apache-2.0）：`single-instance` 等官方插件，维护活跃。采用单实例插件；自动更新与全局快捷键暂不引入。
- [shadcn-ui/ui](https://github.com/shadcn-ui/ui)（MIT）：React 组件源码分发模式，底层 Radix UI（MIT），适合把组件放进仓库按 Vela 设计令牌定制。采用。
- [motiondivision/motion](https://github.com/motiondivision/motion)（MIT，原 Framer Motion）：React 动效库，支持弹簧与可打断过渡。采用。
- [tailwindlabs/tailwindcss](https://github.com/tailwindlabs/tailwindcss)（MIT）：原子化样式与 CSS 变量主题，和 Vite 集成成熟。采用。
- [facebook/react](https://github.com/facebook/react)（MIT）：界面框架，shadcn/ui 与 Motion 的主生态。采用。
- [stablyai/orca](https://github.com/stablyai/orca)（AGPL-3.0）：ADE 参考，项目成员支持 git 仓库与普通文件夹，会话挂在 workspace 下；许可证与体量不适合直接复用代码，仅参考模型。不采用代码。
- [openai/codex](https://github.com/openai/codex)（Apache-2.0）：项目是 0..N 个根目录，线程有 cwd 与可选 project_id，工作树按需创建；仅参考分层。不直接复用其桌面代码。
- [sst/opencode](https://github.com/sst/opencode)（MIT）：项目 VCS 可选、会话带 location；作为分层对照。不引入其运行时。
- [zed-industries/zed](https://github.com/zed-industries/zed)（GPL-3.0）：GPUI 来源与 worktree 设计参考；GPUI 界面已被本变更替代，不新增 GPUI 代码。
- Electron（MIT）：需要自带 Chromium 与 Node 运行时，包体与内存更重，且与“Node 不是运行依赖”的约束冲突。不采用。

自研部分仅限 Vela 自己的命令桥接、状态投影与界面组件组合；通用窗口、托盘、单实例、组件原语与动效库均复用成熟项目。

## Risks / Trade-offs

- **WebView2 内存与启动开销** → 在发布前重新记录空载内存与启动时间，作为发布说明的验证项；不以 GPUI 的历史数据代替。
- **WebView2 运行时缺失或版本过旧** → 在 README 与发布说明写明 Windows 11 系统要求；后续再评估 WebView2 bootstrapper，不在本轮静默下载。
- **IPC 传输大 Diff / 长转录造成卡顿** → 事件按 `events.seq` 增量拉取；Diff 在右侧面板按需加载；前端避免每次全量重渲染，后续可加虚拟列表。
- **高频终端输出** → 终端面板只在打开时按较短间隔读取 `terminal_snapshot`，关闭即停止；不把终端字节流写入事件表。
- **两套界面短期并存漂移** → `apps/native` 不进入默认构建；本变更验收后单独提交删除，避免长期双维护。
- **Tauri 权限面扩大** → 只使用 `core:default` 与窗口基础权限，不启用 shell/fs 插件；所有业务操作走自定义命令，保持核心侧校验。
- **Windows CI 构建 Tauri 依赖耗时增加** → 缓存 Cargo 与 pnpm；先构建前端产物再编译 Rust；Linux 继续只跑核心测试。
- **GPUI 的 6 个真机用例与无头测试不能直接覆盖 React** → 保留核心测试；前端新增投影单测与构建检查，真机视觉/DPI 明确标为未验证。

## Migration Plan

1. 更新工程契约、设计规范、路线图与 OpenSpec 配置，明确 Tauri 2 + React 为桌面主线，Node 仅构建期依赖。
2. 新增 `apps/web`，先完成类型、Tauri 调用封装、事件投影与核心界面骨架；跑通 `typecheck` 与 `build`。
3. 新增 `apps/desktop`，接入 `vela-core`、命令层、事件通知、托盘、单实例与诊断 CLI；保留核心测试。
4. 更新 CI、`xtask` 便携打包与发布文档；构建前端与桌面 Release 产物并运行 `--doctor-json`。
5. 本机运行冒烟与核心回归；记录真实窗口/DPI/托盘未验证项。回滚方式是保留 `apps/native` 并恢复默认成员与 CI 的 `-p vela` 构建。

## Open Questions

- 自动更新与代码签名在哪个版本引入，使用 Tauri updater 还是外部发布流程？
- `apps/native` 在 React 界面完成哪些页面验收后删除？
- 项目 / 工作区 / 会话 / 工作树的数据模型重做是否作为 1009 前置或独立版本推进？
