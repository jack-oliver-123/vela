## 1. 工程契约与规划

- [x] 1.1 更新 `AGENTS.md`、`DESIGN.md`、`ROADMAP.md`、`openspec/config.yaml` 与 `README.md`，将桌面主线改为 Tauri 2 + React，保留 Node 仅构建期依赖与核心安全红线。
- [x] 1.2 更新 `docs/ARCHITECTURE.md`，说明 `apps/desktop`、`apps/web`、`crates/vela-core`、`crates/vela-native` 的边界与数据流。
- [x] 1.3 运行 `openspec validate tauri-react-desktop-shell --strict` 与文档断链检查。

## 2. 前端工程（apps/web）

- [x] 2.1 建立 Vite + React + TypeScript + Tailwind CSS v4 工程，配置 `typecheck`、`build` 与 `vitest`。
- [x] 2.2 按 shadcn/ui 源码方式加入 Button、Input、Textarea、Badge、Dialog、Tabs、ScrollArea、Tooltip 等基础组件与主题变量。
- [x] 2.3 定义核心类型与 Tauri `invoke` 封装，覆盖仓库、任务、引擎、MCP、事件、审批、Diff、提交、检查点、Verify、证据、终端、记忆、策略与环境切换。
- [x] 2.4 实现 `events.seq` 增量同步与转录投影，覆盖 `message.delta`、工具调用、审批、排队/插话、压缩/中断、Verify 与提交事件，并补单元测试。
- [x] 2.5 实现单侧栏、首页/仓库接入与信任提示、任务列表与新建会话。
- [x] 2.6 实现会话转录、审批卡、输入框与运行中插话/排队/停止。
- [x] 2.7 实现审查面板（Diff、提交预览与提交、检查点）、验收/证据面板与终端面板。
- [x] 2.8 实现设置面板（引擎、MCP、审批策略、记忆）与今日摘要。
- [x] 2.9 运行 `pnpm --dir apps/web typecheck`、`pnpm --dir apps/web test`、`pnpm --dir apps/web build`。

## 3. 桌面壳（apps/desktop）

- [x] 3.1 新增 Tauri 2 Rust 工程与 `tauri.conf.json`、capabilities、图标资源，加入 Cargo workspace 默认成员。
- [x] 3.2 实现可切换 `Endpoint` 的 `AppState` 与 Tauri 命令层，覆盖前端所需核心操作。
- [x] 3.3 在 `crates/vela-core/src/bridge.rs` 补齐策略与只读操作转发；终端命令在本地 Windows 核心上可用，WSL 返回明确错误。
- [x] 3.4 实现核心 revision 监听并向 WebView 发送 `vela://changed`，保留 MCP Named Pipe 写入通道。
- [x] 3.5 实现托盘、关闭隐藏、托盘恢复/退出与单实例；保留 `--doctor-json` 等无界面 CLI 入口。
- [x] 3.6 实现 WSL 发行版枚举、连接、切回本地与缺失核心安装命令。
- [x] 3.7 运行 `cargo +nightly check -p vela-desktop` 与 `cargo +nightly clippy -p vela-desktop --all-targets -- -D warnings`。

## 4. 构建、打包与 CI

- [x] 4.1 更新 `Cargo.toml` 默认成员、`.github/workflows/ci.yml` 与 `.github/workflows/release.yml`，在 Windows 上先构建前端再编译 Tauri 桌面，Linux 继续跑核心测试。
- [x] 4.2 更新 `tools/xtask/src/main.rs` 的 `build-portable` 与 `smoke-native-preview`，打包 `Vela.exe`、附属程序与必要的 WebView2 loader，并更新发布说明文本。
- [x] 4.3 构建前端与 `vela-desktop` Release 产物，运行 `Vela.exe --doctor-json` 冒烟。
- [x] 4.4 运行 `cargo +nightly fmt --all -- --check`、`cargo +nightly clippy --workspace --all-targets -- -D warnings` 与核心/桌面测试。

## 5. 验收记录

- [x] 5.1 在 `docs/release/` 或变更说明中区分「自动化通过」「本机实测通过」「未验证」，列明真实窗口、DPI、托盘与 WSL 真机未验证项。

## 验证记录

### 自动化通过

- `pnpm --dir apps/web typecheck`
- `pnpm --dir apps/web test`（6 项转录投影与 Diff 解析单测）
- `pnpm --dir apps/web build`
- `cargo +nightly fmt --all -- --check`
- `cargo +nightly clippy --workspace --all-targets -- -D warnings`
- `cargo +nightly test --release --locked -p vela-desktop -p vela-core -p vela-native -- --test-threads=1`（核心 87 项通过、3 项 ignored；MCP stdio 1 项通过；helper 1 项通过）
- `cargo run --locked -p xtask -- check-docs-links`（267 条相对链接通过）
- `openspec validate tauri-react-desktop-shell --strict`
- `cargo +nightly run --locked -p xtask -- build-portable --win-only --label 0.1.1008-tauri-preview.1`（生成 7.9 MB 便携包）

### 本机实测通过

- `Vela.exe --doctor-json` 输出诊断 JSON，且不初始化隔离的 `VELA_HOME`。
- Windows 11 窗口通过 Tauri 2 加载 React 生产产物，首页、单侧栏与仓库接入表单正常显示。
- 接入临时 Git 仓库、展示信任提示并完成信任。
- 创建受管任务（生成 `vela/task-f906a722` 工作树），发送“你好，测试一下”，界面显示用户消息与内置内核回复。
- 打开设置弹窗并读取引擎列表。
- 关闭窗口后进程保持存活，窗口隐藏到托盘；再次启动同一程序触发单实例恢复原窗口。

### 未验证

- 真实托盘图标点击恢复、托盘菜单退出与托盘提示尚未在本次自动化中逐项点击验证（单实例恢复与关闭隐藏已实测）。
- Windows 11 125% / 150% / 200% DPI 下的逐屏视觉、字体与动效手感未做人工验收。
- WSL 发行版枚举、连接、切回本地与缺失核心安装命令已实现，但未在 Tauri 界面中做真实 WSL 业务闭环；核心 WSL 测试沿用既有覆盖。
- 终端面板的真实 ConPTY 交互未在本次 Tauri 窗口内实测。
- 自动更新、代码签名、Linux WebKitGTK 与 macOS WKWebView 不在本轮范围。

## Preview.3 候选版复验

以下为本轮增量检查。上文的 Windows 记录来自迁移时的构建，不能代替本轮复验。

### Linux 自动化已通过

- 前端类型检查、Vitest 10 项与生产构建。另用 jsdom 和模拟的 Tauri 接口对生产构建检查了审批按钮、任务切换、终端内容隔离和设置中的 WSL 连接错误。模拟宽度为 1280、1024、840，未检查实际渲染与 DPI。
- `cargo test --locked -p vela-core -- --test-threads=1` 通过 9 项单元测试、5 项集成测试。真实 ACP 登录测试按原有标记跳过。测试目录、辅助程序和 Git 放在原生 tmpfs，保留原有文件系统检查。
- `mcp_prompt_denial_and_session_grant_use_normalized_events` 直接调用核心写入入口，以本地 ACP 适配器回复。通过 MCP 的 `approvals_list` 和 `events_query` 核对请求、拒绝、会话授权、再次派发、回复及游标，并核对全局策略未改变。
- Rust stable 的 `x86_64-pc-windows-gnu` 目标对 vela-desktop、vela-native、vela-core 执行了全目标类型检查和 Clippy。未运行 Windows 测试二进制。
- Linux 核心 Clippy、工作区格式检查和 release 构建通过。将 `target/wsl/vela-wsl` 复制到 tmpfs 后运行 `doctor`，返回版本 0.1.1008、Git 2.47.3、目录可写、Bash 可用、`wsl2: false`。

### GitHub Actions 跨平台复验

[临时分支提交 4b83497 的全部五项检查通过](https://github.com/jack-oliver-123/vela/actions/runs/50246971060)。以下证据仅适用于该提交。验收期间主线合入 PR #26，合并后的验收结果以临时分支最新一次 CI 为准。

- [Windows Server 2025](https://github.com/jack-oliver-123/vela/actions/runs/50246971060/job/154974123755) 的核心库常规测试通过 88 项，另通过 MCP stdio 写入开关、原生 helper、真实 Playwright MCP 测试。覆盖 ConPTY 中文交互、终端隔离和停止回收。Serena 实测跳过。
- [真实 WSL2](https://github.com/jack-oliver-123/vela/actions/runs/50246971060/job/154974123774) 导入 Ubuntu 后验证注册、信任、受管任务、审批、停止、归档和断线重连。首轮曾在握手时提前断开。修复后保留监听直到握手成功，认证前断连可在原超时范围内重连，接受的连接显式设置为阻塞模式。Windows 与 Linux 的断连回归及错误密钥、重放检查均通过。
- [Linux 核心](https://github.com/jack-oliver-123/vela/actions/runs/50246971060/job/154972837058) 通过 10 项单元测试和 5 项集成测试，真实账号 ACP 测试跳过。
- 临时分支专用 CI 完成 10.4 MB ZIP 打包、SHA256 校验、解压、文件清单检查、原生冒烟与 Vela.exe 诊断。未上传或发布 ZIP，验收用 CI 步骤仅存在于临时分支。

### 合入主线 2da8d83 后的验收

[42a66ce 的 6 项 CI 检查](https://github.com/jack-oliver-123/vela/actions/runs/50255935816) 全部通过。以下数据适用于合并后的应用代码。

- 前端 88 项单测通过。[Chromium 无头验收](https://github.com/jack-oliver-123/vela/actions/runs/50255935816/job/155002492116) 通过 32 个场景。仓库配置仅在首页读取。覆盖审批按钮键盘操作、终端输入法、按环境隔离的草稿和审查区布局。桌面 IPC 使用测试接口，规划和恢复演练调用实际 Rust 程序。
- Linux 测试 43 项通过，3 项跳过。[Windows Server 2025](https://github.com/jack-oliver-123/vela/actions/runs/50255935816/job/155003874818) 核心库常规测试 103 项通过，3 项默认跳过。另行运行的真实 Playwright MCP 与 [WSL2 桥接](https://github.com/jack-oliver-123/vela/actions/runs/50255935816/job/155003874842) 均通过。真实账号 ACP 与 Serena 未验收。
- 临时分支在 Windows 上生成并校验 10.6 MB 的 Preview.3 ZIP，通过摘要、解压和包内诊断检查。ZIP 未上传或发布。
- [9064823 的独立五工作树验收](https://github.com/jack-oliver-123/vela/actions/runs/50257709213) 通过。相对 42a66ce 仅改了隔离测试脚本，清理 Git 环境变量时移除键，避免空路径。验证五个工作树、槽位、端口各自独立，停止一个任务后其余四个继续响应，休眠和唤醒后可归档、复用槽位并释放目录与端口。

### Windows 11 x64 复验清单

使用独立测试账号或已退出其他 Vela 实例的测试环境。按 [README](../../../README.md) 构建前端和 Windows release 程序，运行 Windows 测试。将同一提交构建的 Linux 核心放在 `target/wsl/vela-wsl`。在仓库根目录执行以下 PowerShell 命令，每一步成功后再继续。

```powershell
$label = '0.1.1008-native-preview.3'
$folder = ".\release\vela-$label-win-x64"
cargo +nightly run --locked -p xtask -- build-portable --label $label
cargo +nightly run --locked -p xtask -- smoke-native-preview $folder
$env:VELA_HOME = Join-Path $env:USERPROFILE ('.vela-test-' + [guid]::NewGuid().ToString('N').Substring(0,8))
& "$folder\Vela.exe" --doctor-json
Start-Process "$folder\Vela.exe"
```

- [ ] **便携包**。核对 ZIP、SHA256、诊断输出及冒烟结果。记录提交、Windows 版本、WebView2 版本与产物摘要。
- [ ] **MCP**。信任临时 Git 仓库，添加包内 Vela.exe 作为 ACP 测试引擎，参数为 `--acp-fixture`。通过探针后创建受管任务并等待空闲。让外部 MCP 客户端以相同的 VELA_HOME 启动 `vela-mcp.exe serve --allow-write`。用 `tasks_list` 取任务 ID。调用 `prompt_send`，参数为 `{"task":"任务 ID","text":"第一次"}`。核对 `approvals_list` 的 reqId，在桌面聚焦「拒绝」按回车，确认恢复空闲且无回复。第二次发送时选择「本次会话允许」，第三次发送应免弹窗。用 `events_query` 按 nextCursor 续读，核对两次回复及无重复派发。保存脱敏事件和截图后再核销 MCP 变更第 6.1 项。
- [ ] **ConPTY**。在两个本地任务分别执行 `echo A-中文` 和 `echo B-only`，切换任务确认快照、输入与输出隔离。核对输入法选词、关闭重开及停止任务后的进程回收。
- [ ] **WSL2**。在隔离发行版测试缺少核心的错误提示、安装连接、接入 Linux 原生目录下的仓库、运行任务与切回本地，确认任务和审批不串环境。
- [ ] **托盘**。核对悬停提示、关闭隐藏、左键恢复、菜单恢复和菜单退出。退出后核对进程与托盘图标消失。
- [ ] **缩放**。在 125%、150%、200% 下逐屏检查首页、长会话、审批、审查、终端和设置。覆盖最小窗口、跨屏切换、字体裁切、焦点和减弱动态，保存截图和结论。
- [ ] **归档**。实机问题修复并复测后更新候选说明，核对两个变更的验收记录，运行 OpenSpec 严格校验再归档。
