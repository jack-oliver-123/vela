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
